pub mod scanners;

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

fn canonical_db_platform(raw: &str) -> &'static str {
    match raw.trim() {
        "epic" | "EPC" => "epic",
        "non_steam" | "EXT" | "non-steam" => "non_steam",
        _ => "steam",
    }
}

// Enforces Step 2 priority: steam -> max(steam_playtime_min, local_playtime_min); epic/non_steam -> max(amd_playtime_min, local_playtime_min).
fn effective_playtime_minutes(
    platform: &str,
    steam_min: i64,
    amd_min: i64,
    local_min: i64,
) -> i64 {
    if canonical_db_platform(platform) == "steam" {
        steam_min.max(local_min).max(0)
    } else {
        amd_min.max(local_min).max(0)
    }
}

fn unix_epoch_to_iso8601(ts: i64) -> Option<String> {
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

fn open_library_db(app: &tauri::AppHandle) -> Result<Connection, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    fs::create_dir_all(&data_dir)
        .map_err(|e| format!("Failed creating data directory {}: {e}", data_dir.display()))?;
    let db_path = data_dir.join("zetlauncher.db");
    let conn = Connection::open(&db_path)
        .map_err(|e| format!("Failed opening SQLite database {}: {e}", db_path.display()))?;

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
            merged_platforms_json TEXT,
            steam_app_id TEXT,
            steam_playtime_min INTEGER NOT NULL DEFAULT 0,
            amd_playtime_min INTEGER NOT NULL DEFAULT 0,
            local_playtime_min INTEGER NOT NULL DEFAULT 0,
            amd_avg_fps REAL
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

    Ok(conn)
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
        amd_gmdb_path: map.remove("amd_gmdb_path").unwrap_or_default(),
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
}

fn load_existing_rows_for_matching(conn: &Connection) -> Result<Vec<ExistingDbRow>, String> {
    let mut stmt = conn
        .prepare("SELECT id, title, platform, blacklisted, executable, install_dir FROM games")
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
            })
        })
        .map_err(|e| format!("Failed reading rows for AMD matching: {e}"))?;

    let mut list = Vec::new();
    for r in rows {
        list.push(r.map_err(|e| format!("Row decode error: {e}"))?);
    }
    Ok(list)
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

    for (idx, rec) in outcome.records.iter().enumerate() {
        if matches_blacklist(&rec.exe_path, &rec.title, &blacklist) {
            blacklisted_count += 1;
            continue;
        }

        let rec_norm_exe = normalize_exe_path(&rec.exe_path);
        let rec_norm_title = normalize_game_title(&rec.title);

        // 1. Prefer matching existing epic or non_steam rows by exe path, install_dir containment, or normalized title.
        let mut matched_idx = existing.iter().position(|row| {
            let plat = canonical_db_platform(&row.platform);
            if plat != "epic" && plat != "non_steam" {
                return false;
            }
            let row_exe = normalize_exe_path(&row.executable);
            let row_dir = normalize_exe_path(&row.install_dir);
            let exe_hit = !rec_norm_exe.is_empty()
                && ((!row_exe.is_empty() && row_exe == rec_norm_exe)
                    || (!row_dir.is_empty()
                        && rec_norm_exe.starts_with(&format!("{row_dir}\\"))));
            let title_hit =
                !rec_norm_title.is_empty() && normalize_game_title(&row.title) == rec_norm_title;
            exe_hit || title_hit
        });

        // 2. If exe physically lives inside an existing Steam game's install_dir, attach AMD FPS to that Steam row instead of duplicating it.
        if matched_idx.is_none() && !rec_norm_exe.is_empty() {
            matched_idx = existing.iter().position(|row| {
                if canonical_db_platform(&row.platform) != "steam" {
                    return false;
                }
                let row_dir = normalize_exe_path(&row.install_dir);
                !row_dir.is_empty() && rec_norm_exe.starts_with(&format!("{row_dir}\\"))
            });
        }

        if let Some(pos) = matched_idx {
            let target = &existing[pos];
            if target.blacklisted {
                blacklisted_count += 1;
                continue;
            }
            let plat = canonical_db_platform(&target.platform);
            if plat == "steam" {
                conn.execute(
                    "UPDATE games
                     SET amd_playtime_min = MAX(amd_playtime_min, ?1),
                         amd_avg_fps = COALESCE(?2, amd_avg_fps),
                         avg_fps = COALESCE(?2, avg_fps),
                         playtime_hours = CAST(MAX(steam_playtime_min, local_playtime_min) AS REAL) / 60.0
                     WHERE id = ?3",
                    params![rec.playtime_min, rec.avg_fps, target.id],
                )
                .map_err(|e| format!("Failed updating Steam AMD FPS for {}: {e}", target.id))?;
            } else {
                conn.execute(
                    "UPDATE games
                     SET amd_playtime_min = MAX(amd_playtime_min, ?1),
                         amd_avg_fps = COALESCE(?2, amd_avg_fps),
                         avg_fps = COALESCE(?2, avg_fps),
                         playtime_hours = CAST(MAX(MAX(amd_playtime_min, ?1), local_playtime_min) AS REAL) / 60.0
                     WHERE id = ?3",
                    params![rec.playtime_min, rec.avg_fps, target.id],
                )
                .map_err(|e| format!("Failed updating AMD telemetry for {}: {e}", target.id))?;
            }
            matched_count += 1;
            continue;
        }

        // 3. Unmatched non-blacklisted entry: insert as a new non_steam row.
        let slug_source = if !rec_norm_title.is_empty() {
            rec_norm_title.clone()
        } else {
            exe_basename(&rec.exe_path).replace(".exe", "")
        };
        if slug_source.is_empty() {
            continue;
        }

        let new_id = format!("amd-{slug_source}");
        let exe_exists = !rec.exe_path.is_empty() && Path::new(&rec.exe_path).exists();
        let install_dir = Path::new(&rec.exe_path)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let (palette, motif) = default_palette_and_motif("non_steam", idx);
        let palette_json = serde_json::to_string(&palette)
            .unwrap_or_else(|_| "[\"#1d1615\",\"#322320\",\"#b86b5e\"]".to_string());
        let hours = (rec.playtime_min.max(0) as f64) / 60.0;

        conn.execute(
            "INSERT INTO games (
                id, title, platform, source_label, playtime_hours, avg_fps, installed, blacklisted,
                executable, launch_args, install_dir, cover_palette_json, cover_motif,
                amd_playtime_min, amd_avg_fps
            ) VALUES (?1, ?2, 'non_steam', 'AMD Adrenalin', ?3, ?4, ?5, 0, ?6, '', ?7, ?8, ?9, ?10, ?4)
            ON CONFLICT(id) DO UPDATE SET
                amd_playtime_min = MAX(games.amd_playtime_min, excluded.amd_playtime_min),
                amd_avg_fps = COALESCE(excluded.amd_avg_fps, games.amd_avg_fps),
                avg_fps = COALESCE(excluded.amd_avg_fps, games.avg_fps),
                playtime_hours = CAST(MAX(MAX(games.amd_playtime_min, excluded.amd_playtime_min), games.local_playtime_min) AS REAL) / 60.0",
            params![
                new_id,
                rec.title,
                hours,
                rec.avg_fps,
                i32::from(exe_exists),
                rec.exe_path,
                install_dir,
                palette_json,
                motif,
                rec.playtime_min.max(0),
            ],
        )
        .map_err(|e| format!("Failed inserting AMD non_steam entry {}: {e}", rec.title))?;

        existing.push(ExistingDbRow {
            id: new_id,
            title: rec.title.clone(),
            platform: "non_steam".to_string(),
            blacklisted: false,
            executable: rec.exe_path.clone(),
            install_dir,
        });
        inserted_count += 1;
    }

    Ok((matched_count, inserted_count, blacklisted_count))
}

fn query_all_games(conn: &Connection) -> Result<Vec<StoredGameEntry>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT
                id, title, platform, source_label, playtime_hours, avg_fps, last_played_iso,
                installed, favorite, hidden, blacklisted, executable, launch_args, install_dir,
                cover_palette_json, cover_motif, custom_cover_url, merged_platforms_json,
                steam_playtime_min, amd_playtime_min, local_playtime_min, amd_avg_fps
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
            let merged_str: Option<String> = row.get(17)?;
            let merged: Option<Vec<String>> =
                merged_str.and_then(|s| serde_json::from_str(&s).ok());
            let steam_min: i64 = row.get(18)?;
            let amd_min: i64 = row.get(19)?;
            let local_min: i64 = row.get(20)?;
            let amd_fps: Option<f64> = row.get(21)?;

            let eff_min = effective_playtime_minutes(&platform, steam_min, amd_min, local_min);
            let playtime_hours = if eff_min > 0 || (steam_min == 0 && amd_min == 0 && local_min == 0 && raw_hours <= 0.0) {
                (eff_min as f64) / 60.0
            } else {
                raw_hours
            };

            Ok(StoredGameEntry {
                id: row.get(0)?,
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
                custom_cover_url: row.get(16)?,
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
    let games = query_all_games(&conn)?;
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
    let games = query_all_games(&conn)?;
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
        apply_amd_outcome(&conn, &amd_out)?
    } else {
        (0, 0, 0)
    };
    let games = query_all_games(&conn)?;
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
        apply_amd_outcome(&conn, &amd_out)?
    } else {
        (0, 0, 0)
    };

    let mut warnings = Vec::new();
    warnings.extend(steam_out.warnings);
    warnings.extend(epic_out.warnings);
    warnings.extend(amd_out.warnings);

    let games = query_all_games(&conn)?;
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
        ("amd_gmdb_path", settings.amd_gmdb_path.trim()),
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
        let synced_floor = if db_platform == "steam" {
            g.steam_playtime_min
        } else {
            g.amd_playtime_min
        };
        let local_min = if manual_min > synced_floor.max(g.local_playtime_min) {
            manual_min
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
                steam_playtime_min, amd_playtime_min, local_playtime_min, amd_avg_fps
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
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
                local_playtime_min = excluded.local_playtime_min",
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
fn launch_game_target(executable: String, launch_args: String) -> Result<String, String> {
    let trimmed = executable.trim();
    if trimmed.is_empty() {
        return Err("Executable path is empty.".to_string());
    }

    if trimmed.starts_with("steam://") || trimmed.starts_with("com.epicgames.launcher://") {
        #[cfg(target_os = "windows")]
        {
            Command::new("cmd")
                .args(["/C", "start", "", trimmed])
                .spawn()
                .map_err(|e| format!("Failed launching store URI: {e}"))?;
            return Ok(format!("Dispatched URI {trimmed}"));
        }
    }

    let exe_path = Path::new(trimmed);
    if !exe_path.exists() {
        return Err(format!("Executable not found on disk: {trimmed}"));
    }

    let mut cmd = Command::new(exe_path);
    if let Some(parent) = exe_path.parent() {
        if parent.is_dir() {
            cmd.current_dir(parent);
        }
    }
    for part in launch_args.split_whitespace() {
        cmd.arg(part);
    }
    cmd.spawn()
        .map_err(|e| format!("Failed launching process: {e}"))?;

    Ok(format!("Started {trimmed}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            load_custom_css,
            create_starter_custom_css,
            open_folder_in_shell,
            launch_game_target,
            load_library_db,
            sync_library_db,
            save_library_db,
            sync_steam,
            sync_epic,
            sync_amd,
            sync_all,
            get_sync_settings,
            save_sync_settings
        ])
        .run(tauri::generate_context!())
        .expect("error while running ZetLauncher");
}
