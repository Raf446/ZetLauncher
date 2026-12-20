//! Lightweight playtime tracker: polls only while a game session is active.

use crate::launcher::LaunchOutcome;
use rusqlite::params;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tauri::{AppHandle, Emitter, Manager};

const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// How long to wait for a store-launched game process to appear before giving up.
const STARTUP_GRACE: Duration = Duration::from_secs(90);

#[derive(Serialize, Clone)]
pub struct RunningGame {
    pub id: String,
    pub title: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionEnded {
    pub id: String,
    pub title: String,
    pub minutes: i64,
    pub local_playtime_min: i64,
    pub last_played_iso: String,
}

struct Session {
    id: String,
    title: String,
    pid: Option<u32>,
    exe_path: Option<PathBuf>,
    watch_dir: Option<PathBuf>,
    token: u64,
}

#[derive(Default)]
pub struct TrackerState {
    inner: Mutex<(Option<Session>, u64)>,
}

impl TrackerState {
    pub fn running(&self) -> Option<RunningGame> {
        let guard = self.inner.lock().ok()?;
        guard
            .0
            .as_ref()
            .map(|s| RunningGame { id: s.id.clone(), title: s.title.clone() })
    }

    fn is_current(&self, token: u64) -> bool {
        self.inner
            .lock()
            .map(|g| g.0.as_ref().is_some_and(|s| s.token == token))
            .unwrap_or(false)
    }

    fn clear(&self, token: u64) {
        if let Ok(mut g) = self.inner.lock() {
            if g.0.as_ref().is_some_and(|s| s.token == token) {
                g.0 = None;
            }
        }
    }
}

fn path_eq(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

fn path_within(child: &Path, dir: &Path) -> bool {
    let c = child.to_string_lossy().to_lowercase().replace('/', "\\");
    let mut d = dir.to_string_lossy().to_lowercase().replace('/', "\\");
    if !d.ends_with('\\') {
        d.push('\\');
    }
    c.starts_with(&d)
}

fn matching_pids(sys: &System, s: &SessionSnapshot) -> Vec<Pid> {
    let own = std::process::id();
    sys.processes()
        .iter()
        .filter(|(pid, p)| {
            if pid.as_u32() == own {
                return false;
            }
            if s.pid == Some(pid.as_u32()) {
                return true;
            }
            match p.exe() {
                Some(exe) => {
                    s.exe_path.as_deref().is_some_and(|e| path_eq(exe, e))
                        || s.watch_dir.as_deref().is_some_and(|d| path_within(exe, d))
                }
                None => false,
            }
        })
        .map(|(pid, _)| *pid)
        .collect()
}

#[derive(Clone)]
struct SessionSnapshot {
    pid: Option<u32>,
    exe_path: Option<PathBuf>,
    watch_dir: Option<PathBuf>,
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn start(app: &AppHandle, id: String, title: String, outcome: LaunchOutcome) {
    let state = app.state::<TrackerState>();
    let token = {
        let mut g = match state.inner.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        g.1 += 1;
        let token = g.1;
        g.0 = Some(Session {
            id: id.clone(),
            title: title.clone(),
            pid: outcome.pid,
            exe_path: outcome.exe_path.clone(),
            watch_dir: outcome.watch_dir.clone(),
            token,
        });
        token
    };

    let _ = app.emit("game-running-changed", Some(RunningGame { id: id.clone(), title: title.clone() }));

    let snap = SessionSnapshot {
        pid: outcome.pid,
        exe_path: outcome.exe_path,
        watch_dir: outcome.watch_dir,
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(mut sys) = System::new() else {
            finish_session(&app, token, &id, &title, None);
            return;
        };
        let launched_at = Instant::now();
        let mut first_seen: Option<Instant> = None;

        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            if !app.state::<TrackerState>().is_current(token) {
                return; // stopped or superseded
            }
            sys.refresh_processes(ProcessesToUpdate::All, true);
            let alive = !matching_pids(&sys, &snap).is_empty();
            if alive {
                first_seen.get_or_insert_with(Instant::now);
                continue;
            }
            if first_seen.is_none() && launched_at.elapsed() < STARTUP_GRACE {
                continue;
            }
            break;
        }

        finish_session(&app, token, &id, &title, first_seen.map(|t| t.elapsed()));
    });
}

fn finish_session(
    app: &AppHandle,
    token: u64,
    id: &str,
    title: &str,
    elapsed: Option<Duration>,
) {
    let state = app.state::<TrackerState>();
    if !state.is_current(token) {
        return;
    }
    state.clear(token);

    let minutes = elapsed.map(|d| ((d.as_secs_f64() / 60.0).round()) as i64).unwrap_or(0);
    if elapsed.is_some() {
        if let Some(iso) = crate::unix_epoch_to_iso8601(now_epoch()) {
            if let Ok(conn) = crate::open_library_db(app) {
                let res = conn.execute(
                    "UPDATE games
                     SET local_playtime_min = local_playtime_min + ?1,
                         total_sessions = COALESCE(total_sessions, 0) + 1,
                         last_played_iso = ?2
                     WHERE id = ?3",
                    params![minutes, iso, id],
                );
                if res.is_ok() {
                    let local: i64 = conn
                        .query_row(
                            "SELECT local_playtime_min FROM games WHERE id = ?1",
                            params![id],
                            |r| r.get(0),
                        )
                        .unwrap_or(minutes);
                    let _ = conn.execute(
                        "UPDATE games SET playtime_hours = CAST(local_playtime_min + CASE WHEN platform = 'steam' AND steam_playtime_min > 0
                            THEN steam_playtime_min ELSE amd_playtime_min END AS REAL) / 60.0 WHERE id = ?1",
                        params![id],
                    );
                    let _ = app.emit(
                        "game-session-ended",
                        SessionEnded {
                            id: id.to_string(),
                            title: title.to_string(),
                            minutes,
                            local_playtime_min: local,
                            last_played_iso: iso,
                        },
                    );
                }
            }
        }
    }
    let _ = app.emit("game-running-changed", Option::<RunningGame>::None);
}

/// Terminates processes belonging to the active session; the poll loop then finalizes it.
pub fn stop(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<TrackerState>();
    let snap = {
        let g = state.inner.lock().map_err(|_| "Tracker lock poisoned".to_string())?;
        let s = g.0.as_ref().ok_or("No game is running.")?;
        SessionSnapshot {
            pid: s.pid,
            exe_path: s.exe_path.clone(),
            watch_dir: s.watch_dir.clone(),
        }
    };
    let mut sys = System::new().map_err(|e| format!("Process list unavailable: {e}"))?;
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let pids = matching_pids(&sys, &snap);
    if pids.is_empty() {
        return Err("Game process not found.".to_string());
    }
    for pid in pids {
        if let Some(p) = sys.process(pid) {
            p.kill();
        }
    }
    Ok(())
}
