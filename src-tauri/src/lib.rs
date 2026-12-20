pub mod covers;
pub mod launcher;
pub mod scanners;
pub mod sync;
pub mod tracker;

use rusqlite::{params, Connection};
use scanners::{
    amd::scan_amd_gmdb,
    default_palette_and_motif,
    epic::scan_epic,
    exe_basename, matches_blacklist, normalize_exe_path, normalize_game_title,
    steam::scan_steam,
    DEFAULT_BLACKLIST_EXES,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::Manager;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomCssPayload {
    pub config_dir: String,
    pub custom_css_path: String,
    pub exists: bool,
    pub css: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct StoredGameEntry {
    pub id: String,
    pub title: String,
    pub platform: String,
    pub source_label: String,
    pub playtime_hours: f64,
    pub avg_fps: Option<f64>,
    pub last_played_iso: Option<String>,
    pub installed: bool,
    pub favorite: bool,
    pub hidden: bool,
    pub blacklisted: bool,
    pub executable: String,
    pub launch_args: String,
    pub install_dir: String,
    pub cover_palette: [String; 3],
    pub cover_motif: String,
    pub custom_cover_url: Option<String>,
    #[serde(default)]
    pub hero_path: Option<String>,
    #[serde(default)]
    pub hero_paths: Vec<String>,
    pub merged_platforms: Option<Vec<String>>,
    #[serde(default)]
    pub steam_playtime_min: i64,
    #[serde(default)]
    pub amd_playtime_min: i64,
    #[serde(default)]
    pub local_playtime_min: i64,
    #[serde(default)]
    pub amd_avg_fps: Option<f64>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncSettings {
    pub steam_api_key: String,
    pub steam_id_64: String,
    pub amd_gmdb_path: String,
    #[serde(default)]
    pub steamgriddb_api_key: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub steam_ok: bool,
    pub steam_count: usize,
    pub steam_playtime_updated: usize,
    pub epic_ok: bool,
    pub epic_count: usize,
    pub amd_ok: bool,
    pub amd_matched: usize,
    pub amd_inserted: usize,
    pub amd_blacklisted: usize,
    pub amd_status_label: String,
    pub warnings: Vec<String>,
    pub synced_at_hm: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncResponse {
    pub games: Vec<StoredGameEntry>,
    pub report: SyncReport,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSyncPayload {
    pub summary: sync::ImportSyncSummary,
    pub games: Vec<StoredGameEntry>,
}

#[derive(Default)]
struct ExitBackupGuard(std::sync::atomic::AtomicBool);

pub(crate) fn canonical_db_platform(raw: &str) -> &'static str {
    match raw.trim() {
        "epic" | "EPC" => "epic",
        "non_steam" | "EXT" | "non-steam" => "non_steam",
        _ => "steam",
    }
}

// Synced playtime source: Steam wins whenever it reports time; AMD is only the fallback.
pub(crate) fn base_playtime_minutes(platform: &str, steam_min: i64, amd_min: i64) -> i64 {
    if canonical_db_platform(platform) == "steam" && steam_min > 0 {
        steam_min
    } else {
        amd_min.max(0)
    }
}

// Displayed playtime = synced base (Steam, else AMD) + minutes tracked locally by ZetLauncher.
pub(crate) fn effective_playtime_minutes(
    platform: &str,
    steam_min: i64,
    amd_min: i64,
    local_min: i64,
) -> i64 {
    base_playtime_minutes(platform, steam_min, amd_min) + local_min.max(0)
}

pub(crate) fn unix_epoch_to_iso8601(ts: i64) -> Option<String> {
    if ts <= 0 {
        return None;
    }
    let days = ts.div_euclid(86_400);
    let secs_of_day = ts.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (UTC).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    Some(format!(
        "{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

fn current_hm_utc_or_local() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let hm_sec = secs % 86_400;
    let hh = (hm_sec / 3600) % 24;
    let mm = (hm_sec % 3600) / 60;
    format!("{hh:02}:{mm:02} UTC")
}

fn resolve_custom_css_path(app: &tauri::AppHandle) -> Result<(PathBuf, PathBuf), String> {
    let config_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Failed to resolve app config directory: {e}"))?;
    let css_path = config_dir.join("custom.css");
    Ok((config_dir, css_path))
}

fn ensure_column_exists(
    conn: &Connection,
    table: &str,
    col: &str,
    col_def: &str,
) -> Result<(), String> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&pragma)
        .map_err(|e| format!("Failed inspecting schema for {table}: {e}"))?;
    let existing: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| format!("Failed reading columns for {table}: {e}"))?
        .filter_map(Result::ok)
        .collect();

    if !existing.iter().any(|c| c.eq_ignore_ascii_case(col)) {
        let sql = format!("ALTER TABLE {table} ADD COLUMN {col} {col_def}");
        conn.execute(&sql, [])
            .map_err(|e| format!("Failed adding column {table}.{col}: {e}"))?;
    }
    Ok(())
}

pub(crate) fn open_library_db(app: &tauri::AppHandle) -> Result<Connection, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    fs::create_dir_all(&data_dir)
        .map_err(|e| format!("Failed creating data directory {}: {e}", data_dir.display()))?;
    let db_path = data_dir.join("zetlauncher.db");
    let conn = Connection::open(&db_path)
        .map_err(|e| format!("Failed opening SQLite database {}: {e}", db_path.display()))?;
    init_schema(&conn)?;
    Ok(conn)
}

pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS games (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            platform TEXT NOT NULL,
            source_label TEXT NOT NULL,
            playtime_hours REAL NOT NULL DEFAULT 0,
            avg_fps REAL,
            last_played_iso TEXT,
            installed INTEGER NOT NULL DEFAULT 1,
            favorite INTEGER NOT NULL DEFAULT 0,
            hidden INTEGER NOT NULL DEFAULT 0,
            blacklisted INTEGER NOT NULL DEFAULT 0,
            executable TEXT NOT NULL,
            launch_args TEXT NOT NULL DEFAULT '',
            install_dir TEXT NOT NULL DEFAULT '',
            cover_palette_json TEXT NOT NULL,
            cover_motif TEXT NOT NULL,
            custom_cover_url TEXT,
            hero_path TEXT,
            merged_platforms_json TEXT,
            steam_app_id TEXT,
            steam_playtime_min INTEGER NOT NULL DEFAULT 0,
            amd_playtime_min INTEGER NOT NULL DEFAULT 0,
            local_playtime_min INTEGER NOT NULL DEFAULT 0,
            amd_avg_fps REAL,
            total_sessions INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS blacklist (
            pattern TEXT PRIMARY KEY,
            reason TEXT NOT NULL DEFAULT 'default'
        );",
    )
    .map_err(|e| format!("Failed initializing SQLite schema: {e}"))?;

    // Non-destructive column migrations for databases created in Step 1.
    ensure_column_exists(&conn, "games", "steam_app_id", "TEXT")?;
    ensure_column_exists(
        &conn,
        "games",
        "steam_playtime_min",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column_exists(
        &conn,
        "games",
        "amd_playtime_min",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column_exists(
        &conn,
        "games",
        "local_playtime_min",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column_exists(&conn, "games", "amd_avg_fps", "REAL")?;
    ensure_column_exists(&conn, "games", "hero_path", "TEXT")?;
    ensure_column_exists(
        &conn,
        "games",
        "total_sessions",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    // Normalize legacy Step 1 platform codes to 'steam' | 'epic' | 'non_steam'.
    conn.execute_batch(
        "UPDATE games SET platform = 'steam' WHERE platform = 'STM';
         UPDATE games SET platform = 'epic' WHERE platform = 'EPC';
         UPDATE games SET platform = 'non_steam' WHERE platform = 'EXT';",
    )
    .map_err(|e| format!("Failed normalizing platform values: {e}"))?;

    for default_exe in DEFAULT_BLACKLIST_EXES {
        conn.execute(
            "INSERT OR IGNORE INTO blacklist (pattern, reason) VALUES (?1, 'default')",
            params![default_exe],
        )
        .map_err(|e| format!("Failed seeding blacklist entry {default_exe}: {e}"))?;
    }

    Ok(())
}

fn read_sync_settings_from_conn(conn: &Connection) -> SyncSettings {
    let mut map: HashMap<String, String> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT key, value FROM settings") {
        if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            for pair in rows.flatten() {
                map.insert(pair.0, pair.1);
            }
        }
    }
    SyncSettings {
        steam_api_key: map.remove("steam_api_key").unwrap_or_default(),
        steam_id_64: map.remove("steam_id_64").unwrap_or_default(),
        amd_gmdb_path: map.remove("amd_gmdb_path").unwrap_or_default(), steamgriddb_api_key: map.remove("steamgriddb_api_key").unwrap_or_default(),
    }
}

fn load_blacklist_patterns(conn: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT pattern FROM blacklist") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            out.extend(rows.flatten());
        }
    }
    out
}

fn apply_steam_outcome(
    conn: &Connection,
    outcome: &scanners::steam::SteamScanOutcome,
) -> Result<usize, String> {
    let blacklist = load_blacklist_patterns(conn);
    let mut seed = 0usize;

    for m in &outcome.manifests {
        let id = format!("stm-{}", m.app_id);
        let (palette, motif) = default_palette_and_motif("steam", seed);
        seed += 1;
        let palette_json = serde_json::to_string(&palette)
            .unwrap_or_else(|_| "[\"#161b20\",\"#24303c\",\"#6c8ea8\"]".to_string());
        let exe = format!("steam://rungameid/{}", m.app_id);
        let is_bl = m.is_redist || matches_blacklist(&exe, &m.title, &blacklist);

        conn.execute(
            "INSERT INTO games (
                id, title, platform, source_label, playtime_hours, installed, blacklisted,
                executable, launch_args, install_dir, cover_palette_json, cover_motif, steam_app_id
            ) VALUES (?1, ?2, 'steam', ?3, 0, 1, ?4, ?5, '', ?6, ?7, ?8, ?9)
            ON CONFLICT(id) DO UPDATE SET
                platform = 'steam',
                installed = 1,
                steam_app_id = excluded.steam_app_id,
                install_dir = CASE WHEN games.install_dir = '' THEN excluded.install_dir ELSE games.install_dir END",
            params![
                id,
                m.title,
                format!("Steam · AppID {}", m.app_id),
                i32::from(is_bl),
                exe,
                m.install_dir,
                palette_json,
                motif,
                m.app_id,
            ],
        )
        .map_err(|e| format!("Failed upserting Steam game {}: {e}", m.app_id))?;
    }

    // Merge localconfig.vdf playtime and optional Steam Web API playtime per AppID.
    let mut combined_playtime: HashMap<String, (i64, Option<String>, Option<String>)> =
        HashMap::new();

    for (app_id, telem) in &outcome.local_playtime_by_app {
        let iso = telem.last_played_epoch.and_then(unix_epoch_to_iso8601);
        combined_playtime.insert(app_id.clone(), (telem.playtime_min, iso, None));
    }

    for web in &outcome.web_owned_games {
        let entry = combined_playtime
            .entry(web.app_id.clone())
            .or_insert((0, None, None));
        if web.playtime_min > entry.0 {
            entry.0 = web.playtime_min;
        }
        if entry.2.is_none() {
            entry.2 = web.name.clone();
        }
    }

    let mut updated_playtime_rows = 0usize;
    for (app_id, (mins, last_iso, maybe_name)) in &combined_playtime {
        let row_id = format!("stm-{app_id}");

        // If Steam Web API returned a named owned game not currently installed, insert as uninstalled unless blacklisted.
        if let Some(name) = maybe_name.as_ref().filter(|n| !n.trim().is_empty()) {
            let exe = format!("steam://rungameid/{app_id}");
            if !matches_blacklist(&exe, name, &blacklist)
                && !name.contains("Steamworks Common Redistributables")
            {
                let (palette, motif) = default_palette_and_motif("steam", seed);
                seed += 1;
                let palette_json = serde_json::to_string(&palette)
                    .unwrap_or_else(|_| "[\"#161b20\",\"#24303c\",\"#6c8ea8\"]".to_string());
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO games (
                        id, title, platform, source_label, playtime_hours, installed, blacklisted,
                        executable, launch_args, install_dir, cover_palette_json, cover_motif,
                        steam_app_id, steam_playtime_min
                    ) VALUES (?1, ?2, 'steam', ?3, ?4, 0, 0, ?5, '', '', ?6, ?7, ?8, ?9)",
                    params![
                        row_id,
                        name,
                        format!("Steam · AppID {app_id}"),
                        (*mins as f64) / 60.0,
                        exe,
                        palette_json,
                        motif,
                        app_id,
                        *mins,
                    ],
                );
            }
        }

        let affected = conn
            .execute(
                "UPDATE games
                 SET steam_playtime_min = MAX(steam_playtime_min, ?1),
                     playtime_hours = CAST(MAX(MAX(steam_playtime_min, ?1), local_playtime_min) AS REAL) / 60.0,
                     last_played_iso = COALESCE(?2, last_played_iso)
                 WHERE id = ?3 OR steam_app_id = ?4",
                params![*mins, last_iso, row_id, app_id],
            )
            .map_err(|e| format!("Failed updating Steam playtime for {app_id}: {e}"))?;

        if affected > 0 {
            updated_playtime_rows += affected;
        }
    }

    Ok(updated_playtime_rows)
}

fn apply_epic_outcome(
    conn: &Connection,
    outcome: &scanners::epic::EpicScanOutcome,
) -> Result<(), String> {
    let blacklist = load_blacklist_patterns(conn);
    for (idx, m) in outcome.manifests.iter().enumerate() {
        let id = format!("epc-{}", m.app_name);
        let (palette, motif) = default_palette_and_motif("epic", idx);
        let palette_json = serde_json::to_string(&palette)
            .unwrap_or_else(|_| "[\"#1b1a18\",\"#2d2b26\",\"#b8b8b2\"]".to_string());
        let is_bl = matches_blacklist(&m.executable, &m.title, &blacklist);

        conn.execute(
            "INSERT INTO games (
                id, title, platform, source_label, playtime_hours, installed, blacklisted,
                executable, launch_args, install_dir, cover_palette_json, cover_motif
            ) VALUES (?1, ?2, 'epic', 'Epic Games Launcher', 0, 1, ?3, ?4, '', ?5, ?6, ?7)
            ON CONFLICT(id) DO UPDATE SET
                platform = 'epic',
                installed = 1,
                install_dir = CASE WHEN games.install_dir = '' THEN excluded.install_dir ELSE games.install_dir END,
                playtime_hours = CAST(MAX(games.amd_playtime_min, games.local_playtime_min) AS REAL) / 60.0",
            params![
                id,
                m.title,
                i32::from(is_bl),
                m.executable,
                m.install_dir,
                palette_json,
                motif,
            ],
        )
        .map_err(|e| format!("Failed upserting Epic game {}: {e}", m.app_name))?;
    }
    Ok(())
}

struct ExistingDbRow {
    id: String,
    title: String,
    platform: String,
    blacklisted: bool,
    executable: String,
    install_dir: String,
    steam_app_id: Option<String>,
}

fn load_existing_rows_for_matching(conn: &Connection) -> Result<Vec<ExistingDbRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, title, platform, blacklisted, executable, install_dir, steam_app_id FROM games",
        )
        .map_err(|e| format!("Failed querying rows for AMD matching: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ExistingDbRow {
                id: r.get(0)?,
                title: r.get(1)?,
                platform: r.get(2)?,
                blacklisted: r.get::<_, i32>(3)? != 0,
                executable: r.get(4)?,
                install_dir: r.get(5)?,
                steam_app_id: r.get(6)?,
            })
        })
        .map_err(|e| format!("Failed reading rows for AMD matching: {e}"))?;

    let mut list = Vec::new();
    for r in rows {
        list.push(r.map_err(|e| format!("Row decode error: {e}"))?);
    }
    Ok(list)
}

/// Finds the existing row an AMD entry belongs to. Steam/Epic rows win over non_steam rows.
fn find_amd_match(
    existing: &[ExistingDbRow],
    rec: &scanners::amd::AmdGameRecord,
    exe: &str,
) -> Option<usize> {
    let rec_exe = normalize_exe_path(exe);
    let rec_title = normalize_game_title(&rec.title);
    let rank = |row: &ExistingDbRow| -> u8 {
        match canonical_db_platform(&row.platform) {
            "steam" | "epic" => 0,
            _ => 1,
        }
    };

    let by_app_id = rec.steam_app_id.as_ref().and_then(|app_id| {
        existing.iter().position(|row| {
            canonical_db_platform(&row.platform) == "steam"
                && (row.steam_app_id.as_deref() == Some(app_id.as_str())
                    || row.id == format!("stm-{app_id}"))
        })
    });
    if by_app_id.is_some() {
        return by_app_id;
    }

    let exe_hit = |row: &ExistingDbRow| -> bool {
        if rec_exe.is_empty() {
            return false;
        }
        let row_exe = normalize_exe_path(&row.executable);
        let row_dir = normalize_exe_path(&row.install_dir);
        (!row_exe.is_empty() && row_exe == rec_exe)
            || (!row_dir.is_empty() && rec_exe.starts_with(&format!("{row_dir}\\")))
    };
    let title_hit = |row: &ExistingDbRow| -> bool {
        !rec_title.is_empty() && normalize_game_title(&row.title) == rec_title
    };

    for tier in 0..=1u8 {
        if let Some(i) = existing.iter().position(|r| rank(r) == tier && exe_hit(r)) {
            return Some(i);
        }
    }
    for tier in 0..=1u8 {
        if let Some(i) = existing.iter().position(|r| rank(r) == tier && title_hit(r)) {
            return Some(i);
        }
    }
    None
}

/// AMD telemetry accumulated for one library row (several gmdb entries may map to the same game).
#[derive(Default)]
struct AmdAgg {
    minutes: i64,
    fps_weighted: f64,
    fps_weight: f64,
}

impl AmdAgg {
    fn add(&mut self, rec: &scanners::amd::AmdGameRecord) {
        let mins = rec.playtime_min.max(0);
        self.minutes += mins;
        if let Some(fps) = rec.avg_fps {
            let w = mins.max(1) as f64;
            self.fps_weighted += fps * w;
            self.fps_weight += w;
        }
    }

    fn avg_fps(&self) -> Option<f64> {
        (self.fps_weight > 0.0).then(|| self.fps_weighted / self.fps_weight)
    }
}

fn apply_amd_outcome(
    conn: &Connection,
    outcome: &scanners::amd::AmdScanOutcome,
) -> Result<(usize, usize, usize), String> {
    let blacklist = load_blacklist_patterns(conn);
    let mut existing = load_existing_rows_for_matching(conn)?;
    let mut matched_count = 0usize;
    let mut inserted_count = 0usize;
    let mut blacklisted_count = 0usize;
    let mut groups: HashMap<String, AmdAgg> = HashMap::new();

    for (idx, rec) in outcome.records.iter().enumerate() {
        let exe = scanners::amd::clean_exe_path(&rec.exe_path);
        if matches_blacklist(&exe, &rec.title, &blacklist) {
            blacklisted_count += 1;
            continue;
        }

        if let Some(pos) = find_amd_match(&existing, rec, &exe) {
            let target = &existing[pos];
            if target.blacklisted {
                blacklisted_count += 1;
                continue;
            }
            groups.entry(target.id.clone()).or_default().add(rec);
            matched_count += 1;
            continue;
        }

        // Raw steamappid entries that match no installed Steam game are noise.
        if rec.title.trim().to_ascii_lowercase().starts_with("steamappid") {
            continue;
        }

        // Unmatched entries become non_steam rows only when the executable exists on disk.
        let exe_path = Path::new(&exe);
        if exe.is_empty() || !exe_path.exists() {
            continue;
        }

        let rec_norm_title = normalize_game_title(&rec.title);
        let slug_source = if !rec_norm_title.is_empty() {
            rec_norm_title
        } else {
            exe_basename(&exe).replace(".exe", "")
        };
        if slug_source.is_empty() {
            continue;
        }

        let new_id = format!("amd-{slug_source}");
        let install_dir = exe_path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let (palette, motif) = default_palette_and_motif("non_steam", idx);
        let palette_json = serde_json::to_string(&palette)
            .unwrap_or_else(|_| "[\"#1d1615\",\"#322320\",\"#b86b5e\"]".to_string());

        conn.execute(
            "INSERT OR IGNORE INTO games (
                id, title, platform, source_label, playtime_hours, installed, blacklisted,
                executable, launch_args, install_dir, cover_palette_json, cover_motif
            ) VALUES (?1, ?2, 'non_steam', 'AMD Adrenalin', 0, 1, 0, ?3, '', ?4, ?5, ?6)",
            params![new_id, rec.title, exe, install_dir, palette_json, motif],
        )
        .map_err(|e| format!("Failed inserting AMD non_steam entry {}: {e}", rec.title))?;

        groups.entry(new_id.clone()).or_default().add(rec);
        existing.push(ExistingDbRow {
            id: new_id,
            title: rec.title.clone(),
            platform: "non_steam".to_string(),
            blacklisted: false,
            executable: exe,
            install_dir,
            steam_app_id: None,
        });
        inserted_count += 1;
    }

    // AMD columns are rewritten from the full snapshot each sync (idempotent, no double counting).
    for (id, agg) in &groups {
        conn.execute(
            "UPDATE games
             SET amd_playtime_min = ?1,
                 amd_avg_fps = COALESCE(?2, amd_avg_fps)
             WHERE id = ?3",
            params![agg.minutes, agg.avg_fps(), id],
        )
        .map_err(|e| format!("Failed updating AMD telemetry for {id}: {e}"))?;
    }

    Ok((matched_count, inserted_count, blacklisted_count))
}


/// Removes stale auto-imported AMD rows whose executable vanished (unless user-customized)
/// and flags rows that now match the blacklist. Returns the number of rows removed.
fn cleanup_stale_amd_rows(conn: &Connection) -> Result<usize, String> {
    let blacklist = load_blacklist_patterns(conn);
    let mut stmt = conn
        .prepare(
            "SELECT id, title, executable, blacklisted FROM games
             WHERE platform = 'non_steam' AND id LIKE 'amd-%'
               AND favorite = 0 AND custom_cover_url IS NULL
               AND launch_args = '' AND local_playtime_min = 0",
        )
        .map_err(|e| format!("Failed preparing AMD cleanup query: {e}"))?;
    let rows: Vec<(String, String, String, bool)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i32>(3)? != 0))
        })
        .map_err(|e| format!("Failed reading AMD cleanup rows: {e}"))?
        .filter_map(Result::ok)
        .collect();

    let mut removed = 0usize;
    for (id, title, executable, is_bl) in rows {
        let exe = scanners::amd::clean_exe_path(&executable);
        if exe.is_empty() || !Path::new(&exe).exists() {
            conn.execute("DELETE FROM games WHERE id = ?1", params![id])
                .map_err(|e| format!("Failed removing stale AMD row {id}: {e}"))?;
            removed += 1;
        } else if !is_bl && matches_blacklist(&exe, &title, &blacklist) {
            conn.execute("UPDATE games SET blacklisted = 1 WHERE id = ?1", params![id])
                .map_err(|e| format!("Failed blacklisting AMD row {id}: {e}"))?;
        }
    }
    Ok(removed)
}

fn app_covers_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("covers"))
}

fn query_all_games(
    conn: &Connection,
    covers_dir: Option<&Path>,
) -> Result<Vec<StoredGameEntry>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT
                id, title, platform, source_label, playtime_hours, avg_fps, last_played_iso,
                installed, favorite, hidden, blacklisted, executable, launch_args, install_dir,
                cover_palette_json, cover_motif, custom_cover_url, merged_platforms_json,
                steam_playtime_min, amd_playtime_min, local_playtime_min, amd_avg_fps, hero_path
             FROM games",
        )
        .map_err(|e| format!("Failed preparing SQLite query: {e}"))?;

    let rows = stmt
        .query_map([], |row| {
            let platform_raw: String = row.get(2)?;
            let platform = canonical_db_platform(&platform_raw).to_string();
            let raw_hours: f64 = row.get(4)?;
            let raw_fps: Option<f64> = row.get(5)?;
            let palette_str: String = row.get(14)?;
            let palette: [String; 3] = serde_json::from_str(&palette_str)
                .unwrap_or_else(|_| ["#161b20".into(), "#24303c".into(), "#6c8ea8".into()]);
            let raw_custom_cover: Option<String> = row.get(16)?;
            let custom_cover_url = raw_custom_cover
                .filter(|c| covers::is_valid_existing_custom_cover(c));
            let merged_str: Option<String> = row.get(17)?;
            let merged: Option<Vec<String>> =
                merged_str.and_then(|s| serde_json::from_str(&s).ok());
            let steam_min: i64 = row.get(18)?;
            let amd_min: i64 = row.get(19)?;
            let local_min: i64 = row.get(20)?;
            let amd_fps: Option<f64> = row.get(21)?;
            let raw_hero_path: Option<String> = row.get(22)?;
            let id: String = row.get(0)?;
            let mut hero_paths: Vec<String> = covers_dir
                .map(|dir| {
                    covers::find_cached_heroes(dir, &id)
                        .into_iter()
                        .map(|p| p.to_string_lossy().to_string())
                        .collect()
                })
                .unwrap_or_default();
            if let Some(db_hero) = raw_hero_path
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty() && Path::new(p).is_file())
            {
                if !hero_paths.contains(&db_hero) {
                    hero_paths.insert(0, db_hero);
                }
            }
            let hero_path = hero_paths.first().cloned();

            let eff_min = effective_playtime_minutes(&platform, steam_min, amd_min, local_min);
            let playtime_hours = if eff_min > 0 || (steam_min == 0 && amd_min == 0 && local_min == 0 && raw_hours <= 0.0) {
                (eff_min as f64) / 60.0
            } else {
                raw_hours
            };

            Ok(StoredGameEntry {
                id,
                title: row.get(1)?,
                platform,
                source_label: row.get(3)?,
                playtime_hours,
                avg_fps: amd_fps.or(raw_fps),
                last_played_iso: row.get(6)?,
                installed: row.get::<_, i32>(7)? != 0,
                favorite: row.get::<_, i32>(8)? != 0,
                hidden: row.get::<_, i32>(9)? != 0,
                blacklisted: row.get::<_, i32>(10)? != 0,
                executable: row.get(11)?,
                launch_args: row.get(12)?,
                install_dir: row.get(13)?,
                cover_palette: palette,
                cover_motif: row.get(15)?,
                custom_cover_url,
                hero_path,
                hero_paths,
                merged_platforms: merged,
                steam_playtime_min: steam_min,
                amd_playtime_min: amd_min,
                local_playtime_min: local_min,
                amd_avg_fps: amd_fps,
            })
        })
        .map_err(|e| format!("Failed querying games from SQLite: {e}"))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| format!("Failed reading game row: {e}"))?);
    }
    out.sort_by(|a, b| {
        b.playtime_hours
            .partial_cmp(&a.playtime_hours)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    Ok(out)
}

fn compute_platform_counts(games: &[StoredGameEntry]) -> (usize, usize) {
    let mut stm = 0usize;
    let mut epc = 0usize;
    for g in games {
        if g.blacklisted {
            continue;
        }
        let p = canonical_db_platform(&g.platform);
        let merged = g.merged_platforms.as_deref().unwrap_or(&[]);
        if p == "steam" || merged.iter().any(|m| canonical_db_platform(m) == "steam") {
            stm += 1;
        }
        if p == "epic" || merged.iter().any(|m| canonical_db_platform(m) == "epic") {
            epc += 1;
        }
    }
    (stm, epc)
}

#[tauri::command]
async fn sync_steam(app: tauri::AppHandle) -> Result<SyncResponse, String> {
    let settings = {
        let conn = open_library_db(&app)?;
        read_sync_settings_from_conn(&conn)
    };

    let steam_out = scan_steam(
        Some(&settings.steam_api_key),
        Some(&settings.steam_id_64),
    )
    .await;

    let conn = open_library_db(&app)?;
    let updated = apply_steam_outcome(&conn, &steam_out)?;
    let games = query_all_games(&conn, app_covers_dir(&app).as_deref())?;
    let (stm_count, epc_count) = compute_platform_counts(&games);
    let hm = current_hm_utc_or_local();

    Ok(SyncResponse {
        games,
        report: SyncReport {
            steam_ok: true,
            steam_count: stm_count,
            steam_playtime_updated: updated,
            epic_ok: true,
            epic_count: epc_count,
            amd_ok: true,
            amd_matched: 0,
            amd_inserted: 0,
            amd_blacklisted: 0,
            amd_status_label: format!("synced {hm}"),
            warnings: steam_out.warnings,
            synced_at_hm: hm,
        },
    })
}

#[tauri::command]
fn sync_epic(app: tauri::AppHandle) -> Result<SyncResponse, String> {
    let epic_out = scan_epic();
    let conn = open_library_db(&app)?;
    apply_epic_outcome(&conn, &epic_out)?;
    let games = query_all_games(&conn, app_covers_dir(&app).as_deref())?;
    let (stm_count, epc_count) = compute_platform_counts(&games);
    let hm = current_hm_utc_or_local();

    Ok(SyncResponse {
        games,
        report: SyncReport {
            steam_ok: true,
            steam_count: stm_count,
            steam_playtime_updated: 0,
            epic_ok: true,
            epic_count: epc_count,
            amd_ok: true,
            amd_matched: 0,
            amd_inserted: 0,
            amd_blacklisted: 0,
            amd_status_label: format!("synced {hm}"),
            warnings: epic_out.warnings,
            synced_at_hm: hm,
        },
    })
}

#[tauri::command]
fn sync_amd(app: tauri::AppHandle) -> Result<SyncResponse, String> {
    let conn = open_library_db(&app)?;
    let settings = read_sync_settings_from_conn(&conn);
    let amd_out = scan_amd_gmdb(Some(&settings.amd_gmdb_path));
    let (matched, inserted, blacklisted) = if amd_out.source_found {
        cleanup_stale_amd_rows(&conn)?;
        apply_amd_outcome(&conn, &amd_out)?
    } else {
        (0, 0, 0)
    };
    let games = query_all_games(&conn, app_covers_dir(&app).as_deref())?;
    let (stm_count, epc_count) = compute_platform_counts(&games);
    let hm = current_hm_utc_or_local();
    let amd_label = if amd_out.source_found {
        format!("synced {hm}")
    } else {
        "gmdb.blb not found".to_string()
    };

    Ok(SyncResponse {
        games,
        report: SyncReport {
            steam_ok: true,
            steam_count: stm_count,
            steam_playtime_updated: 0,
            epic_ok: true,
            epic_count: epc_count,
            amd_ok: amd_out.source_found,
            amd_matched: matched,
            amd_inserted: inserted,
            amd_blacklisted: blacklisted,
            amd_status_label: amd_label,
            warnings: amd_out.warnings,
            synced_at_hm: hm,
        },
    })
}

#[tauri::command]
async fn sync_all(app: tauri::AppHandle) -> Result<SyncResponse, String> {
    let settings = {
        let conn = open_library_db(&app)?;
        read_sync_settings_from_conn(&conn)
    };

    let steam_out = scan_steam(
        Some(&settings.steam_api_key),
        Some(&settings.steam_id_64),
    )
    .await;
    let epic_out = scan_epic();
    let amd_out = scan_amd_gmdb(Some(&settings.amd_gmdb_path));

    let conn = open_library_db(&app)?;
    let steam_updated = apply_steam_outcome(&conn, &steam_out)?;
    apply_epic_outcome(&conn, &epic_out)?;
    let (amd_matched, amd_inserted, amd_blacklisted) = if amd_out.source_found {
        cleanup_stale_amd_rows(&conn)?;
        apply_amd_outcome(&conn, &amd_out)?
    } else {
        (0, 0, 0)
    };

    let mut warnings = Vec::new();
    warnings.extend(steam_out.warnings);
    warnings.extend(epic_out.warnings);
    warnings.extend(amd_out.warnings);

    let games = query_all_games(&conn, app_covers_dir(&app).as_deref())?;
    let (stm_count, epc_count) = compute_platform_counts(&games);
    let hm = current_hm_utc_or_local();
    let amd_label = if amd_out.source_found {
        format!("synced {hm}")
    } else {
        "gmdb.blb not found".to_string()
    };

    Ok(SyncResponse {
        games,
        report: SyncReport {
            steam_ok: true,
            steam_count: stm_count,
            steam_playtime_updated: steam_updated,
            epic_ok: true,
            epic_count: epc_count,
            amd_ok: amd_out.source_found,
            amd_matched,
            amd_inserted,
            amd_blacklisted,
            amd_status_label: amd_label,
            warnings,
            synced_at_hm: hm,
        },
    })
}

#[tauri::command]
async fn load_library_db(app: tauri::AppHandle) -> Result<Vec<StoredGameEntry>, String> {
    let res = sync_all(app).await?;
    Ok(res.games)
}

#[tauri::command]
async fn sync_library_db(app: tauri::AppHandle) -> Result<Vec<StoredGameEntry>, String> {
    let res = sync_all(app).await?;
    Ok(res.games)
}

#[tauri::command]
fn get_sync_settings(app: tauri::AppHandle) -> Result<SyncSettings, String> {
    let conn = open_library_db(&app)?;
    Ok(read_sync_settings_from_conn(&conn))
}

#[tauri::command]
fn save_sync_settings(app: tauri::AppHandle, settings: SyncSettings) -> Result<(), String> {
    let conn = open_library_db(&app)?;
    for (k, v) in [
        ("steam_api_key", settings.steam_api_key.trim()),
        ("steam_id_64", settings.steam_id_64.trim()),
        ("amd_gmdb_path", settings.amd_gmdb_path.trim()), ("steamgriddb_api_key", settings.steamgriddb_api_key.trim()),
    ] {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![k, v],
        )
        .map_err(|e| format!("Failed saving setting {k}: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
fn save_library_db(app: tauri::AppHandle, games: Vec<StoredGameEntry>) -> Result<(), String> {
    let mut conn = open_library_db(&app)?;
    let tx = conn
        .transaction()
        .map_err(|e| format!("Failed starting SQLite transaction: {e}"))?;

    let keep_ids: HashSet<&str> = games.iter().map(|g| g.id.as_str()).collect();
    {
        let mut existing_stmt = tx
            .prepare("SELECT id FROM games")
            .map_err(|e| format!("Failed reading existing IDs: {e}"))?;
        let existing_ids: Vec<String> = existing_stmt
            .query_map([], |r| r.get(0))
            .map_err(|e| format!("Failed iterating IDs: {e}"))?
            .filter_map(Result::ok)
            .collect();
        for old_id in existing_ids {
            if !keep_ids.contains(old_id.as_str()) {
                tx.execute("DELETE FROM games WHERE id = ?1", params![old_id])
                    .map_err(|e| format!("Failed deleting merged/removed row: {e}"))?;
            }
        }
    }

    for g in &games {
        let db_platform = canonical_db_platform(&g.platform);
        let palette_json = serde_json::to_string(&g.cover_palette)
            .unwrap_or_else(|_| "[\"#161b20\",\"#24303c\",\"#6c8ea8\"]".to_string());
        let merged_norm: Option<Vec<&str>> = g
            .merged_platforms
            .as_ref()
            .map(|m| m.iter().map(|code| canonical_db_platform(code)).collect());
        let merged_json = merged_norm
            .as_ref()
            .and_then(|m| serde_json::to_string(m).ok());

        // If user edited playtime_hours manually above tracked scanner minutes, reflect in local_playtime_min.
        let manual_min = (g.playtime_hours.max(0.0) * 60.0).round() as i64;
        let base_min = base_playtime_minutes(db_platform, g.steam_playtime_min, g.amd_playtime_min);
        let current_eff = base_min + g.local_playtime_min.max(0);
        let local_min = if manual_min > current_eff + 1 {
            manual_min - base_min
        } else {
            g.local_playtime_min
        };
        let eff_min = effective_playtime_minutes(
            db_platform,
            g.steam_playtime_min,
            g.amd_playtime_min,
            local_min,
        );
        let eff_hours = (eff_min as f64) / 60.0;

        if g.blacklisted {
            let base = exe_basename(&g.executable);
            if base.ends_with(".exe") {
                let _ = tx.execute(
                    "INSERT OR IGNORE INTO blacklist (pattern, reason) VALUES (?1, 'user')",
                    params![base],
                );
            }
        }

        tx.execute(
            "INSERT INTO games (
                id, title, platform, source_label, playtime_hours, avg_fps, last_played_iso,
                installed, favorite, hidden, blacklisted, executable, launch_args, install_dir,
                cover_palette_json, cover_motif, custom_cover_url, merged_platforms_json,
                steam_playtime_min, amd_playtime_min, local_playtime_min, amd_avg_fps, hero_path
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)
            ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                platform = excluded.platform,
                source_label = excluded.source_label,
                playtime_hours = excluded.playtime_hours,
                avg_fps = excluded.avg_fps,
                last_played_iso = excluded.last_played_iso,
                installed = excluded.installed,
                favorite = excluded.favorite,
                hidden = excluded.hidden,
                blacklisted = excluded.blacklisted,
                executable = excluded.executable,
                launch_args = excluded.launch_args,
                install_dir = excluded.install_dir,
                cover_palette_json = excluded.cover_palette_json,
                cover_motif = excluded.cover_motif,
                custom_cover_url = excluded.custom_cover_url,
                merged_platforms_json = excluded.merged_platforms_json,
                local_playtime_min = excluded.local_playtime_min,
                hero_path = COALESCE(excluded.hero_path, games.hero_path)",
            params![
                g.id,
                g.title,
                db_platform,
                g.source_label,
                eff_hours,
                g.avg_fps,
                g.last_played_iso,
                i32::from(g.installed),
                i32::from(g.favorite),
                i32::from(g.hidden),
                i32::from(g.blacklisted),
                g.executable,
                g.launch_args,
                g.install_dir,
                palette_json,
                g.cover_motif,
                g.custom_cover_url,
                merged_json,
                g.steam_playtime_min,
                g.amd_playtime_min,
                local_min,
                g.amd_avg_fps,
                g.hero_path,
            ],
        )
        .map_err(|e| format!("Failed saving game {}: {e}", g.id))?;
    }

    tx.commit()
        .map_err(|e| format!("Failed committing SQLite transaction: {e}"))?;
    Ok(())
}

#[tauri::command]
fn load_custom_css(app: tauri::AppHandle) -> Result<CustomCssPayload, String> {
    let (config_dir, css_path) = resolve_custom_css_path(&app)?;
    let exists = css_path.is_file();
    let css = if exists {
        fs::read_to_string(&css_path)
            .map_err(|e| format!("Failed reading {}: {e}", css_path.display()))?
    } else {
        String::new()
    };

    Ok(CustomCssPayload {
        config_dir: config_dir.to_string_lossy().to_string(),
        custom_css_path: css_path.to_string_lossy().to_string(),
        exists,
        css,
    })
}

#[tauri::command]
fn create_starter_custom_css(app: tauri::AppHandle) -> Result<CustomCssPayload, String> {
    let (config_dir, css_path) = resolve_custom_css_path(&app)?;
    fs::create_dir_all(&config_dir)
        .map_err(|e| format!("Failed creating config dir {}: {e}", config_dir.display()))?;

    if !css_path.exists() {
        let starter = concat!(
            "/* ZetLauncher user overrides (loaded after src/styles.css) */\n",
            ":root {\n",
            "  /* --bg-window: #121316; */\n",
            "  /* --bg-panel: #181a20; */\n",
            "  /* --bg-surface: #20232b; */\n",
            "}\n"
        );
        fs::write(&css_path, starter)
            .map_err(|e| format!("Failed writing {}: {e}", css_path.display()))?;
    }

    load_custom_css(app)
}

#[tauri::command]
fn open_folder_in_shell(target_path: String) -> Result<(), String> {
    let candidate = Path::new(&target_path);
    let dir_to_open = if candidate.is_dir() {
        candidate.to_path_buf()
    } else if let Some(parent) = candidate.parent() {
        if parent.as_os_str().is_empty() {
            return Err("Target path has no parent directory.".to_string());
        }
        parent.to_path_buf()
    } else {
        return Err("Unable to determine directory to open.".to_string());
    };

    if !dir_to_open.exists() {
        return Err(format!(
            "Directory does not exist on disk: {}",
            dir_to_open.display()
        ));
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(&dir_to_open)
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
    }

    Ok(())
}

#[tauri::command]
fn launch_game(app: tauri::AppHandle, id: String) -> Result<tracker::RunningGame, String> {
    if app.state::<tracker::TrackerState>().running().is_some() {
        return Err("A game is already running.".to_string());
    }
    let row = {
        let conn = open_library_db(&app)?;
        launcher::load_launch_row(&conn, &id)?
    };
    let outcome = launcher::launch(&row)?;
    tracker::start(&app, row.id.clone(), row.title.clone(), outcome);
    Ok(tracker::RunningGame { id: row.id, title: row.title })
}

#[tauri::command]
fn stop_game(app: tauri::AppHandle) -> Result<(), String> {
    tracker::stop(&app)
}

#[tauri::command]
fn get_running_game(app: tauri::AppHandle) -> Option<tracker::RunningGame> {
    app.state::<tracker::TrackerState>().running()
}

#[tauri::command]
fn open_game_dir(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let row = {
        let conn = open_library_db(&app)?;
        launcher::load_launch_row(&conn, &id)?
    };
    let install = PathBuf::from(row.install_dir.trim());
    if !row.install_dir.trim().is_empty() && install.is_dir() {
        return launcher::open_dir(&install);
    }
    let exe = PathBuf::from(row.executable.trim());
    match exe.parent() {
        Some(p) if !row.executable.contains("://") => launcher::open_dir(p),
        _ => Err("No install directory known for this game.".to_string()),
    }
}

/// Returns the cached local poster path (downloading Steam art if needed), or None for the SVG fallback.
#[tauri::command]
async fn ensure_game_cover(app: tauri::AppHandle, id: String) -> Result<Option<String>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    let (custom, app_id, title, sgdb_key) = {
        let conn = open_library_db(&app)?;
        let (custom, app_id, title) = conn
            .query_row(
                "SELECT custom_cover_url, steam_app_id, title FROM games WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(|e| format!("Game {id} not found: {e}"))?;
        (custom, app_id, title, read_sync_settings_from_conn(&conn).steamgriddb_api_key)
    };
    if let Some(ref c) = custom {
        if covers::is_valid_existing_custom_cover(c) {
            return Ok(None);
        }
        if !c.trim().is_empty() {
            if let Ok(conn) = open_library_db(&app) {
                let _ = conn.execute(
                    "UPDATE games SET custom_cover_url = NULL WHERE id = ?1",
                    params![id],
                );
            }
        }
    }
    let app_id = app_id
        .filter(|a| !a.is_empty())
        .or_else(|| id.strip_prefix("stm-").map(str::to_string));
    let path = covers::ensure_cover(&data_dir, &id, app_id.as_deref(), &title, &sgdb_key).await?;
    Ok(path.map(|p| p.to_string_lossy().to_string()))
}

/// Ensures up to 4 dedicated static widescreen hero backdrops (`hero_<game_id>_0..3.<ext>`)
/// are cached for Console Mode, persists primary `hero_path` to SQLite, and returns all valid `hero_paths`.
#[tauri::command]
async fn fetch_hero_backdrop(app: tauri::AppHandle, id: String) -> Result<Vec<String>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    let (app_id, title, sgdb_key) = {
        let conn = open_library_db(&app)?;
        let (app_id, title) = conn
            .query_row(
                "SELECT steam_app_id, title FROM games WHERE id = ?1",
                params![id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
            )
            .map_err(|e| format!("Game {id} not found: {e}"))?;
        (
            app_id,
            title,
            read_sync_settings_from_conn(&conn).steamgriddb_api_key,
        )
    };

    let app_id = app_id
        .filter(|a| !a.is_empty())
        .or_else(|| id.strip_prefix("stm-").map(str::to_string));

    let Ok(paths) =
        covers::ensure_hero_backdrops(&data_dir, &id, app_id.as_deref(), &title, &sgdb_key).await
    else {
        return Ok(Vec::new());
    };

    let path_strings: Vec<String> = paths
        .into_iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();

    if let Ok(conn) = open_library_db(&app) {
        if let Some(first) = path_strings.first() {
            let _ = conn.execute(
                "UPDATE games SET hero_path = ?1 WHERE id = ?2",
                params![first, id],
            );
        } else {
            let _ = conn.execute(
                "UPDATE games SET hero_path = NULL WHERE id = ?1 AND hero_path IS NOT NULL",
                params![id],
            );
        }
    }

    Ok(path_strings)
}
#[tauri::command]
fn set_game_cover(app: tauri::AppHandle, id: String, path: String) -> Result<String, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    let dest = covers::set_custom_cover(&data_dir, &id, &path)?;
    let dest_str = dest.to_string_lossy().to_string();
    let conn = open_library_db(&app)?;
    conn.execute(
        "UPDATE games SET custom_cover_url = ?1 WHERE id = ?2",
        params![dest_str, id],
    )
    .map_err(|e| format!("Failed saving cover for {id}: {e}"))?;
    Ok(dest_str)
}

#[tauri::command]
async fn pick_custom_cover(app: tauri::AppHandle, id: String) -> Result<Option<String>, String> {
    let default_dir = app
        .path()
        .picture_dir()
        .ok()
        .or_else(|| app.path().download_dir().ok());
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let mut dlg = rfd::FileDialog::new()
            .set_title("Choose Custom Cover Image")
            .add_filter("Cover Images", &["png", "jpg", "jpeg", "webp"]);
        if let Some(dir) = default_dir {
            dlg = dlg.set_directory(dir);
        }
        dlg.pick_file()
    })
    .await
    .map_err(|e| format!("Failed opening image picker dialog: {e}"))?;

    let Some(chosen_path) = picked else {
        return Ok(None);
    };

    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    let dest = covers::set_custom_cover(&data_dir, &id, &chosen_path.to_string_lossy())?;
    let dest_str = dest.to_string_lossy().to_string();
    let conn = open_library_db(&app)?;
    conn.execute(
        "UPDATE games SET custom_cover_url = ?1 WHERE id = ?2",
        params![dest_str, id],
    )
    .map_err(|e| format!("Failed saving custom cover for {id}: {e}"))?;
    Ok(Some(dest_str))
}

#[tauri::command]
async fn reset_custom_cover(app: tauri::AppHandle, id: String) -> Result<Option<String>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    covers::remove_custom_cover_files(&data_dir, &id)?;
    {
        let conn = open_library_db(&app)?;
        conn.execute(
            "UPDATE games SET custom_cover_url = NULL WHERE id = ?1",
            params![id],
        )
        .map_err(|e| format!("Failed clearing custom cover for {id}: {e}"))?;
    }
    ensure_game_cover(app, id).await
}

#[tauri::command]
fn get_backup_settings(app: tauri::AppHandle) -> Result<sync::BackupSettings, String> {
    let conn = open_library_db(&app)?;
    Ok(sync::read_backup_settings(&conn))
}

#[tauri::command]
fn save_backup_settings(
    app: tauri::AppHandle,
    discord_webhook_url: String,
    auto_backup_discord: bool,
) -> Result<sync::BackupSettings, String> {
    let conn = open_library_db(&app)?;
    sync::save_backup_settings_to_conn(&conn, &discord_webhook_url, auto_backup_discord)
}

#[tauri::command]
async fn export_sync_json(
    app: tauri::AppHandle,
    target_path: Option<String>,
) -> Result<Option<sync::ExportSyncResult>, String> {
    let chosen = if let Some(raw) = target_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        PathBuf::from(raw)
    } else {
        let default_dir = app
            .path()
            .document_dir()
            .ok()
            .or_else(|| app.path().download_dir().ok());
        let picked = tauri::async_runtime::spawn_blocking(move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Export ZetLauncher Metadata Backup")
                .set_file_name(sync::DEFAULT_SYNC_FILENAME)
                .add_filter("JSON Backup", &["json"]);
            if let Some(dir) = default_dir {
                dlg = dlg.set_directory(dir);
            }
            dlg.save_file()
        })
        .await
        .map_err(|e| format!("Failed opening save file dialog: {e}"))?;
        let Some(path) = picked else {
            return Ok(None);
        };
        path
    };

    let conn = open_library_db(&app)?;
    let res = sync::export_backup_to_path(&conn, &chosen)?;
    Ok(Some(res))
}

#[tauri::command]
async fn import_sync_json(
    app: tauri::AppHandle,
    source_path: Option<String>,
) -> Result<Option<ImportSyncPayload>, String> {
    let chosen = if let Some(raw) = source_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        PathBuf::from(raw)
    } else {
        let default_dir = app
            .path()
            .document_dir()
            .ok()
            .or_else(|| app.path().download_dir().ok());
        let picked = tauri::async_runtime::spawn_blocking(move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Import ZetLauncher Metadata Backup")
                .add_filter("JSON Backup", &["json"]);
            if let Some(dir) = default_dir {
                dlg = dlg.set_directory(dir);
            }
            dlg.pick_file()
        })
        .await
        .map_err(|e| format!("Failed opening file picker dialog: {e}"))?;
        let Some(path) = picked else {
            return Ok(None);
        };
        path
    };

    let mut conn = open_library_db(&app)?;
    let summary = sync::import_backup_from_path(&mut conn, &chosen)?;
    let games = query_all_games(&conn, app_covers_dir(&app).as_deref())?;
    Ok(Some(ImportSyncPayload { summary, games }))
}

#[tauri::command]
async fn send_discord_backup(app: tauri::AppHandle) -> Result<sync::DiscordBackupResult, String> {
    let (webhook_url, doc) = {
        let conn = open_library_db(&app)?;
        let settings = sync::read_backup_settings(&conn);
        let doc = sync::build_backup_document(&conn)?;
        (settings.discord_webhook_url, doc)
    };

    let res = sync::upload_backup_to_discord(
        &webhook_url,
        &doc,
        std::time::Duration::from_secs(10),
    )
    .await?;

    if let Ok(conn) = open_library_db(&app) {
        let _ = sync::set_last_sync_status(&conn, &res.status_text);
    }
    Ok(res)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(tracker::TrackerState::default())
        .manage(ExitBackupGuard::default())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let guard = app.state::<ExitBackupGuard>();
                if guard.0.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return;
                }

                let maybe_job = open_library_db(app).ok().and_then(|conn| {
                    let settings = sync::read_backup_settings(&conn);
                    if !settings.auto_backup_discord {
                        return None;
                    }
                    let valid_url =
                        sync::validate_discord_webhook_url(&settings.discord_webhook_url).ok()?;
                    let doc = sync::build_backup_document(&conn).ok()?;
                    Some((valid_url, doc))
                });

                if let Some((valid_url, doc)) = maybe_job {
                    api.prevent_close();
                    let win = window.clone();
                    let app_handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let attempt = tokio::time::timeout(
                            std::time::Duration::from_secs(4),
                            sync::upload_backup_to_discord(
                                &valid_url,
                                &doc,
                                std::time::Duration::from_secs(4),
                            ),
                        )
                        .await;
                        if let Ok(Ok(res)) = attempt {
                            if let Ok(conn) = open_library_db(&app_handle) {
                                let _ = sync::set_last_sync_status(&conn, &res.status_text);
                            }
                        }
                        if win.close().is_err() {
                            let _ = win.destroy();
                        }
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            load_custom_css,
            create_starter_custom_css,
            open_folder_in_shell,
            launch_game,
            stop_game,
            get_running_game,
            open_game_dir,
            ensure_game_cover,
            fetch_hero_backdrop,
            set_game_cover,
            pick_custom_cover,
            reset_custom_cover,
            load_library_db,
            sync_library_db,
            save_library_db,
            sync_steam,
            sync_epic,
            sync_amd,
            sync_all,
            get_sync_settings,
            save_sync_settings,
            get_backup_settings,
            save_backup_settings,
            export_sync_json,
            import_sync_json,
            send_discord_backup
        ])
        .run(tauri::generate_context!())
        .expect("error while running ZetLauncher");
}

#[cfg(test)]
mod verify_real_data {
    use super::*;

    fn fmt_playtime(min: i64) -> String {
        if min < 60 {
            format!("{min}m")
        } else {
            format!("{:.1}h", min as f64 / 60.0)
        }
    }

    /// Manual: `cargo test merged_library_table -- --ignored --nocapture` (uses this PC's real data).
    #[test]
    #[ignore]
    fn merged_library_table() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();

        let mut api_key = String::new();
        let mut steam_id = String::new();
        if let Ok(appdata) = std::env::var("APPDATA") {
            let real = Path::new(&appdata).join("com.zetlauncher.desktop").join("zetlauncher.db");
            if let Ok(rc) = Connection::open_with_flags(&real, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
                let s = read_sync_settings_from_conn(&rc);
                api_key = s.steam_api_key;
                steam_id = s.steam_id_64;
            }
        }

        let steam = tauri::async_runtime::block_on(scan_steam(Some(&api_key), Some(&steam_id)));
        apply_steam_outcome(&conn, &steam).unwrap();
        apply_epic_outcome(&conn, &scan_epic()).unwrap();
        let amd = scan_amd_gmdb(None);
        println!("AMD source_found={} records={} warnings={:?}", amd.source_found, amd.records.len(), amd.warnings);
        cleanup_stale_amd_rows(&conn).unwrap();
        let (m, i, b) = apply_amd_outcome(&conn, &amd).unwrap();
        println!("AMD matched={m} inserted={i} blacklisted={b}");

        let games = query_all_games(&conn, None).unwrap();
        println!("\n{:<44}| {:<9}| {:<5}| {:>9}| {:>7}| {:>9}| {:>10}| {}", "title", "platform", "inst", "steam_min", "amd_min", "displayed", "amd_fps", "flags");
        for g in &games {
            println!(
                "{:<44}| {:<9}| {:<5}| {:>9}| {:>7}| {:>9}| {:>10}| {}{}",
                g.title.chars().take(43).collect::<String>(),
                g.platform,
                g.installed,
                g.steam_playtime_min,
                g.amd_playtime_min,
                fmt_playtime((g.playtime_hours * 60.0).round() as i64),
                g.amd_avg_fps.map(|f| format!("{f:.2}")).unwrap_or_else(|| "-".into()),
                if g.blacklisted { "BLACKLISTED " } else { "" },
                if g.hidden { "hidden" } else { "" },
            );
        }
    }
}
