//! Step 4: Portable metadata backup (`zetlauncher-sync.json`) & opt-in Discord webhook upload.
//! Strictly excludes local executable/install paths, cached cover paths, API keys, and webhook URLs.

use crate::{
    base_playtime_minutes, canonical_db_platform, covers, effective_playtime_minutes,
    scanners::default_palette_and_motif, unix_epoch_to_iso8601,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SYNC_SCHEMA_VERSION: u32 = 1;
pub const SYNC_APP_NAME: &str = "ZetLauncher";
pub const DEFAULT_SYNC_FILENAME: &str = "zetlauncher-sync.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncBackupDocument {
    pub version: u32,
    pub app: String,
    pub updated_at: String,
    pub games: Vec<PortableGameRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableGameRecord {
    pub title: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<String>,
    #[serde(default)]
    pub playtime_mins: i64,
    #[serde(default)]
    pub avg_fps: Option<f64>,
    #[serde(default)]
    pub total_sessions: i64,
    #[serde(default)]
    pub last_played: Option<String>,
    #[serde(default)]
    pub is_favorite: bool,
    #[serde(default)]
    pub is_hidden: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BackupSettings {
    pub discord_webhook_url: String,
    pub auto_backup_discord: bool,
    pub last_sync_status: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSyncResult {
    pub path: String,
    pub games_count: usize,
    pub timestamp: String,
    pub status_text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSyncSummary {
    pub path: String,
    pub imported_total: usize,
    pub merged_count: usize,
    pub added_count: usize,
    pub timestamp: String,
    pub status_text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordBackupResult {
    pub games_count: usize,
    pub timestamp: String,
    pub status_text: String,
}

pub fn now_iso8601_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    unix_epoch_to_iso8601(secs).unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

pub fn format_human_utc(iso: &str) -> String {
    let trimmed = iso.trim();
    if trimmed.len() >= 16 && trimmed.as_bytes().get(10) == Some(&b'T') {
        return format!("{} {} UTC", &trimmed[0..10], &trimmed[11..16]);
    }
    trimmed.to_string()
}

/// Normalizes a title for backup matching: lowercase, trimmed, punctuation stripped, whitespace collapsed.
pub fn normalize_sync_title(raw: &str) -> String {
    let cleaned = raw
        .to_lowercase()
        .replace(['\'', '\u{2019}'], "")
        .replace(['\u{2122}', '\u{00ae}', '\u{00a9}'], " ");
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in cleaned.chars() {
        if ch.is_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens.join(" ")
}

fn slugify_game_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "game".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01 UTC).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Parses an ISO-8601 / RFC-3339 timestamp string into UTC Unix epoch seconds.
pub fn parse_iso8601_to_epoch(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 10 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }

    let days = days_from_civil(year, month, day);
    if s.len() == 10 {
        return Some(days * 86_400);
    }

    if !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let rest = &s[11..];
    if rest.len() < 5 || rest.as_bytes()[2] != b':' {
        return None;
    }
    let hour: i64 = rest[0..2].parse().ok()?;
    let minute: i64 = rest[3..5].parse().ok()?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return None;
    }

    let mut idx = 5usize;
    let mut second: i64 = 0;
    if idx < rest.len() && rest.as_bytes()[idx] == b':' {
        if idx + 3 > rest.len() {
            return None;
        }
        second = rest[idx + 1..idx + 3].parse().ok()?;
        if !(0..=60).contains(&second) {
            return None;
        }
        idx += 3;
    }

    // Optional fractional seconds (.123...)
    if idx < rest.len() && rest.as_bytes()[idx] == b'.' {
        idx += 1;
        let frac_start = idx;
        while idx < rest.len() && rest.as_bytes()[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            return None;
        }
    }

    let tz = rest[idx..].trim();
    let offset_secs: i64 = if tz.is_empty() || tz.eq_ignore_ascii_case("Z") {
        0
    } else if tz.starts_with('+') || tz.starts_with('-') {
        let sign: i64 = if tz.starts_with('-') { -1 } else { 1 };
        let tz_body = &tz[1..];
        let (th, tm) = if tz_body.len() == 5 && tz_body.as_bytes()[2] == b':' {
            (
                tz_body[0..2].parse::<i64>().ok()?,
                tz_body[3..5].parse::<i64>().ok()?,
            )
        } else if tz_body.len() == 4 {
            (
                tz_body[0..2].parse::<i64>().ok()?,
                tz_body[2..4].parse::<i64>().ok()?,
            )
        } else {
            return None;
        };
        if !(0..=23).contains(&th) || !(0..=59).contains(&tm) {
            return None;
        }
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };

    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset_secs)
}

/// Returns the most recent valid ISO-8601 timestamp, discarding invalid strings.
pub fn most_recent_timestamp(local: Option<&str>, imported: Option<&str>) -> Option<String> {
    let l_clean = local.map(str::trim).filter(|s| !s.is_empty());
    let i_clean = imported.map(str::trim).filter(|s| !s.is_empty());
    let l_ep = l_clean.and_then(parse_iso8601_to_epoch);
    let i_ep = i_clean.and_then(parse_iso8601_to_epoch);

    match (l_ep, i_ep) {
        (Some(lt), Some(it)) => {
            if it > lt {
                i_clean.map(str::to_string)
            } else {
                l_clean.map(str::to_string)
            }
        }
        (Some(_), None) => l_clean.map(str::to_string),
        (None, Some(_)) => i_clean.map(str::to_string),
        (None, None) => None,
    }
}

/// Merges `avg_fps` weighted by `playtime_mins` (falling back to simple average when total weight is 0).
pub fn merge_weighted_fps(
    local_fps: Option<f64>,
    local_mins: i64,
    imported_fps: Option<f64>,
    imported_mins: i64,
) -> Option<f64> {
    let lf = local_fps.filter(|&f| f.is_finite() && f > 0.0);
    let ifps = imported_fps.filter(|&f| f.is_finite() && f > 0.0);
    match (lf, ifps) {
        (Some(a), Some(b)) => {
            let wa = (local_mins.max(0)) as f64;
            let wb = (imported_mins.max(0)) as f64;
            let merged = if wa + wb > 0.0 {
                (a * wa + b * wb) / (wa + wb)
            } else {
                (a + b) / 2.0
            };
            Some((merged * 100.0).round() / 100.0)
        }
        (Some(a), None) => Some((a * 100.0).round() / 100.0),
        (None, Some(b)) => Some((b * 100.0).round() / 100.0),
        (None, None) => None,
    }
}

/// Case-insensitive union of custom tags without duplicates, preserving first-seen casing.
pub fn merge_custom_tags(local_tags: &[String], imported_tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in local_tags.iter().chain(imported_tags.iter()) {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Merges notes: if local is empty, adopts imported; if both non-empty and different, keeps local unless imported is newer.
pub fn merge_notes(
    local_notes: Option<&str>,
    imported_notes: Option<&str>,
    imported_is_newer: bool,
) -> Option<String> {
    let l = local_notes.map(str::trim).filter(|s| !s.is_empty());
    let i = imported_notes.map(str::trim).filter(|s| !s.is_empty());
    match (l, i) {
        (None, None) => None,
        (None, Some(imp)) => Some(imp.to_string()),
        (Some(loc), None) => Some(loc.to_string()),
        (Some(loc), Some(imp)) => {
            if loc != imp && imported_is_newer {
                Some(imp.to_string())
            } else {
                Some(loc.to_string())
            }
        }
    }
}

pub fn merge_is_hidden(
    local_hidden: bool,
    local_is_newly_scanned_default: bool,
    imported_hidden: bool,
    imported_is_newer: bool,
) -> bool {
    if local_is_newly_scanned_default || imported_is_newer {
        imported_hidden
    } else {
        local_hidden
    }
}

/// Strictly validates Discord incoming webhook URLs without ever echoing user input in errors.
pub fn validate_discord_webhook_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Discord webhook URL is empty. Paste a valid Discord channel webhook URL first.".to_string());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(
            "Invalid Discord webhook URL. Must start with https://discord.com/api/webhooks/<id>/<token>."
                .to_string(),
        );
    }

    let rest = trimmed
        .strip_prefix("https://discord.com/api/webhooks/")
        .or_else(|| trimmed.strip_prefix("https://discordapp.com/api/webhooks/"))
        .ok_or_else(|| {
            "Invalid Discord webhook URL. Only https://discord.com/api/webhooks/... or https://discordapp.com/api/webhooks/... URLs are accepted.".to_string()
        })?;

    let path_part = rest.split(['?', '#']).next().unwrap_or("").trim_matches('/');
    let mut segs = path_part.split('/');
    let webhook_id = segs.next().unwrap_or("");
    let webhook_token = segs.next().unwrap_or("");

    if webhook_id.is_empty()
        || !webhook_id.bytes().all(|b| b.is_ascii_digit())
        || webhook_token.is_empty()
    {
        return Err(
            "Invalid Discord webhook URL. Expected https://discord.com/api/webhooks/<id>/<token>."
                .to_string(),
        );
    }

    Ok(trimmed.to_string())
}

pub fn read_backup_settings(conn: &Connection) -> BackupSettings {
    let mut discord_webhook_url = String::new();
    let mut auto_backup_discord = false;
    let mut last_sync_status = String::new();

    if let Ok(mut stmt) = conn.prepare(
        "SELECT key, value FROM settings WHERE key IN ('discord_webhook_url', 'auto_backup_discord', 'last_sync_status')",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            for (k, v) in rows.flatten() {
                match k.as_str() {
                    "discord_webhook_url" => discord_webhook_url = v,
                    "auto_backup_discord" => {
                        auto_backup_discord = matches!(
                            v.trim().to_ascii_lowercase().as_str(),
                            "1" | "true" | "yes" | "on"
                        );
                    }
                    "last_sync_status" => last_sync_status = v,
                    _ => {}
                }
            }
        }
    }

    BackupSettings {
        discord_webhook_url,
        auto_backup_discord,
        last_sync_status,
    }
}

pub fn save_backup_settings_to_conn(
    conn: &Connection,
    discord_webhook_url: &str,
    auto_backup_discord: bool,
) -> Result<BackupSettings, String> {
    let clean_url = discord_webhook_url.trim();
    if !clean_url.is_empty() {
        validate_discord_webhook_url(clean_url)?;
    } else if auto_backup_discord {
        return Err(
            "Enter a valid Discord webhook URL before enabling auto-backup on exit.".to_string(),
        );
    }

    for (k, v) in [
        ("discord_webhook_url", clean_url),
        (
            "auto_backup_discord",
            if auto_backup_discord { "true" } else { "false" },
        ),
    ] {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![k, v],
        )
        .map_err(|e| format!("Failed saving setting {k}: {e}"))?;
    }

    Ok(read_backup_settings(conn))
}

pub fn set_last_sync_status(conn: &Connection, status: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('last_sync_status', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![status],
    )
    .map_err(|e| format!("Failed recording sync status: {e}"))?;
    Ok(())
}

fn table_has_column(conn: &Connection, table: &str, col: &str) -> bool {
    let pragma = format!("PRAGMA table_info({table})");
    let Ok(mut stmt) = conn.prepare(&pragma) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
        return false;
    };
    let found = rows.flatten().any(|c| c.eq_ignore_ascii_case(col));
    found
}

fn parse_tags_column(raw: Option<String>) -> Vec<String> {
    let Some(s) = raw else {
        return Vec::new();
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(parsed) = serde_json::from_str::<Vec<String>>(trimmed) {
        return merge_custom_tags(&parsed, &[]);
    }
    let split: Vec<String> = trimmed
        .split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    merge_custom_tags(&split, &[])
}

/// Builds a sanitized [`SyncBackupDocument`] from non-blacklisted SQLite library records.
pub fn build_backup_document(conn: &Connection) -> Result<SyncBackupDocument, String> {
    let has_sessions = table_has_column(conn, "games", "total_sessions");
    let has_tags = table_has_column(conn, "games", "custom_tags");
    let has_notes = table_has_column(conn, "games", "notes");

    let sessions_expr = if has_sessions { "COALESCE(total_sessions, 0)" } else { "0" };
    let tags_expr = if has_tags { "custom_tags" } else { "NULL" };
    let notes_expr = if has_notes { "notes" } else { "NULL" };

    let sql = format!(
        "SELECT
            id, title, platform, playtime_hours, avg_fps, last_played_iso,
            favorite, hidden, steam_app_id,
            steam_playtime_min, amd_playtime_min, local_playtime_min, amd_avg_fps,
            {sessions_expr}, {tags_expr}, {notes_expr}
         FROM games
         WHERE blacklisted = 0"
    );

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed preparing backup export query: {e}"))?;

    let rows = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let title: String = row.get(1)?;
            let platform_raw: String = row.get(2)?;
            let platform = canonical_db_platform(&platform_raw).to_string();
            let raw_hours: f64 = row.get(3)?;
            let raw_fps: Option<f64> = row.get(4)?;
            let last_played_iso: Option<String> = row.get(5)?;
            let favorite = row.get::<_, i32>(6)? != 0;
            let hidden = row.get::<_, i32>(7)? != 0;
            let steam_app_id_col: Option<String> = row.get(8)?;
            let steam_min: i64 = row.get(9)?;
            let amd_min: i64 = row.get(10)?;
            let local_min: i64 = row.get(11)?;
            let amd_fps: Option<f64> = row.get(12)?;
            let total_sessions: i64 = row.get(13)?;
            let raw_tags: Option<String> = row.get(14)?;
            let raw_notes: Option<String> = row.get(15)?;

            let eff_min = effective_playtime_minutes(&platform, steam_min, amd_min, local_min);
            let hours_min = (raw_hours.max(0.0) * 60.0).round() as i64;
            let playtime_mins = eff_min.max(hours_min).max(0);

            let avg_fps = amd_fps
                .or(raw_fps)
                .filter(|&f| f.is_finite() && f > 0.0)
                .map(|f| (f * 100.0).round() / 100.0);

            let steam_app_id = steam_app_id_col
                .map(|s| s.trim().to_string())
                .filter(|s| covers::valid_steam_app_id(s))
                .or_else(|| {
                    if platform == "steam" {
                        id.strip_prefix("stm-")
                            .filter(|s| covers::valid_steam_app_id(s))
                            .map(str::to_string)
                    } else {
                        None
                    }
                });

            let last_played = last_played_iso
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let custom_tags = parse_tags_column(raw_tags);
            let notes = raw_notes
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            Ok(PortableGameRecord {
                title,
                platform,
                steam_app_id,
                playtime_mins,
                avg_fps,
                total_sessions: total_sessions.max(0),
                last_played,
                is_favorite: favorite,
                is_hidden: hidden,
                custom_tags,
                notes,
            })
        })
        .map_err(|e| format!("Failed reading games for backup export: {e}"))?;

    let mut games = Vec::new();
    for r in rows {
        games.push(r.map_err(|e| format!("Failed decoding game row for export: {e}"))?);
    }
    games.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.platform.cmp(&b.platform))
    });

    Ok(SyncBackupDocument {
        version: SYNC_SCHEMA_VERSION,
        app: SYNC_APP_NAME.to_string(),
        updated_at: now_iso8601_utc(),
        games,
    })
}

/// Atomically writes pretty JSON via `<target>.tmp` + flush + fsync + rename.
pub fn atomic_write_json(target: &Path, pretty_json: &str) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating backup folder {}: {e}", parent.display()))?;
        }
    }
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.trim().is_empty())
        .ok_or_else(|| "Invalid backup file path.".to_string())?;
    let tmp_path = target.with_file_name(format!("{file_name}.tmp"));

    {
        let mut f = File::create(&tmp_path)
            .map_err(|e| format!("Failed creating temporary file {}: {e}", tmp_path.display()))?;
        f.write_all(pretty_json.as_bytes())
            .map_err(|e| format!("Failed writing temporary backup file: {e}"))?;
        f.flush()
            .map_err(|e| format!("Failed flushing temporary backup file: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("Failed syncing temporary backup file: {e}"))?;
    }

    if let Err(e) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed finalizing backup file {}: {e}",
            target.display()
        ));
    }
    Ok(())
}

pub fn export_backup_to_path(conn: &Connection, target: &Path) -> Result<ExportSyncResult, String> {
    let doc = build_backup_document(conn)?;
    let pretty = serde_json::to_string_pretty(&doc)
        .map_err(|e| format!("Failed serializing backup JSON: {e}"))?;
    atomic_write_json(target, &pretty)?;

    let count = doc.games.len();
    let noun = if count == 1 { "game" } else { "games" };
    let human = format_human_utc(&doc.updated_at);
    let status_text = format!("Exported {count} {noun} · {human}");
    let _ = set_last_sync_status(conn, &status_text);

    Ok(ExportSyncResult {
        path: target.to_string_lossy().to_string(),
        games_count: count,
        timestamp: doc.updated_at,
        status_text,
    })
}

pub fn parse_and_validate_backup_json(raw: &str) -> Result<SyncBackupDocument, String> {
    let value: serde_json::Value = serde_json::from_str(raw)
        .map_err(|e| format!("Invalid zetlauncher-sync.json format: {e}"))?;

    let obj = value
        .as_object()
        .ok_or_else(|| "Invalid backup file: top-level JSON must be an object.".to_string())?;

    let version = obj
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "Invalid backup file: missing integer 'version' field.".to_string())?;
    if version != u64::from(SYNC_SCHEMA_VERSION) {
        return Err(format!(
            "Unsupported backup schema version ({version}). ZetLauncher supports version {SYNC_SCHEMA_VERSION}."
        ));
    }

    if let Some(app_val) = obj.get("app") {
        let app_str = app_val
            .as_str()
            .ok_or_else(|| "Invalid backup file: 'app' must be a string.".to_string())?;
        if !app_str.trim().is_empty() && !app_str.trim().eq_ignore_ascii_case(SYNC_APP_NAME) {
            return Err(format!(
                "Unrecognized backup application '{}'. Expected '{SYNC_APP_NAME}'.",
                app_str.trim()
            ));
        }
    }

    if !obj.get("games").is_some_and(serde_json::Value::is_array) {
        return Err("Invalid backup file: missing 'games' array.".to_string());
    }

    let doc: SyncBackupDocument = serde_json::from_value(value)
        .map_err(|e| format!("Malformed game entry in backup JSON: {e}"))?;
    Ok(doc)
}

#[derive(Clone)]
struct LocalMergeRow {
    id: String,
    title: String,
    platform: String,
    playtime_hours: f64,
    avg_fps: Option<f64>,
    last_played_iso: Option<String>,
    favorite: bool,
    hidden: bool,
    blacklisted: bool,
    launch_args: String,
    custom_cover_url: Option<String>,
    steam_app_id: Option<String>,
    steam_playtime_min: i64,
    amd_playtime_min: i64,
    local_playtime_min: i64,
    amd_avg_fps: Option<f64>,
    total_sessions: i64,
    custom_tags: Vec<String>,
    notes: Option<String>,
}

impl LocalMergeRow {
    fn effective_steam_app_id(&self) -> Option<String> {
        self.steam_app_id
            .as_deref()
            .map(str::trim)
            .filter(|s| covers::valid_steam_app_id(s))
            .map(str::to_string)
            .or_else(|| {
                if canonical_db_platform(&self.platform) == "steam" {
                    self.id
                        .strip_prefix("stm-")
                        .filter(|s| covers::valid_steam_app_id(s))
                        .map(str::to_string)
                } else {
                    None
                }
            })
    }

    fn effective_mins(&self) -> i64 {
        let base = base_playtime_minutes(
            &self.platform,
            self.steam_playtime_min,
            self.amd_playtime_min,
        );
        let cols = base + self.local_playtime_min.max(0);
        let hrs = (self.playtime_hours.max(0.0) * 60.0).round() as i64;
        cols.max(hrs).max(0)
    }

    fn effective_fps(&self) -> Option<f64> {
        self.amd_avg_fps
            .or(self.avg_fps)
            .filter(|&f| f.is_finite() && f > 0.0)
    }

    fn is_newly_scanned_default(&self) -> bool {
        !self.hidden
            && !self.favorite
            && self.local_playtime_min == 0
            && self.total_sessions == 0
            && self.launch_args.trim().is_empty()
            && self
                .custom_cover_url
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
    }
}

fn find_matching_local_row(
    existing: &[LocalMergeRow],
    imp_app_id: Option<&str>,
    imp_norm_title: &str,
) -> Option<usize> {
    // 1. Match by steam_app_id when both local and imported have a non-empty steam_app_id.
    if let Some(aid) = imp_app_id {
        if let Some(idx) = existing
            .iter()
            .position(|r| !r.blacklisted && r.effective_steam_app_id().as_deref() == Some(aid))
        {
            return Some(idx);
        }
        if let Some(idx) = existing
            .iter()
            .position(|r| r.effective_steam_app_id().as_deref() == Some(aid))
        {
            return Some(idx);
        }
    }

    // 2. Otherwise match by normalized title (do not cross-match two distinct Steam AppIDs).
    if !imp_norm_title.is_empty() {
        let eligible = |r: &LocalMergeRow| -> bool {
            let both_have_distinct_app_ids =
                imp_app_id.is_some() && r.effective_steam_app_id().is_some();
            !both_have_distinct_app_ids && normalize_sync_title(&r.title) == imp_norm_title
        };
        if let Some(idx) = existing.iter().position(|r| !r.blacklisted && eligible(r)) {
            return Some(idx);
        }
        if let Some(idx) = existing.iter().position(eligible) {
            return Some(idx);
        }
    }

    None
}

/// Non-destructively merges a validated [`SyncBackupDocument`] into SQLite inside a transaction.
pub fn import_backup_document(
    conn: &mut Connection,
    doc: &SyncBackupDocument,
    source_label_path: &str,
) -> Result<ImportSyncSummary, String> {
    let has_sessions = table_has_column(conn, "games", "total_sessions");
    let has_tags = table_has_column(conn, "games", "custom_tags");
    let has_notes = table_has_column(conn, "games", "notes");

    let tx = conn
        .transaction()
        .map_err(|e| format!("Failed starting import transaction: {e}"))?;

    let mut existing: Vec<LocalMergeRow> = {
        let sessions_expr = if has_sessions { "COALESCE(total_sessions, 0)" } else { "0" };
        let tags_expr = if has_tags { "custom_tags" } else { "NULL" };
        let notes_expr = if has_notes { "notes" } else { "NULL" };
        let sql = format!(
            "SELECT
                id, title, platform, playtime_hours, avg_fps, last_played_iso,
                favorite, hidden, blacklisted, launch_args, custom_cover_url,
                steam_app_id, steam_playtime_min, amd_playtime_min, local_playtime_min,
                amd_avg_fps, {sessions_expr}, {tags_expr}, {notes_expr}
             FROM games"
        );
        let mut stmt = tx
            .prepare(&sql)
            .map_err(|e| format!("Failed reading local games for merge: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LocalMergeRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    platform: r.get(2)?,
                    playtime_hours: r.get(3)?,
                    avg_fps: r.get(4)?,
                    last_played_iso: r.get(5)?,
                    favorite: r.get::<_, i32>(6)? != 0,
                    hidden: r.get::<_, i32>(7)? != 0,
                    blacklisted: r.get::<_, i32>(8)? != 0,
                    launch_args: r.get(9)?,
                    custom_cover_url: r.get(10)?,
                    steam_app_id: r.get(11)?,
                    steam_playtime_min: r.get(12)?,
                    amd_playtime_min: r.get(13)?,
                    local_playtime_min: r.get(14)?,
                    amd_avg_fps: r.get(15)?,
                    total_sessions: r.get(16)?,
                    custom_tags: parse_tags_column(r.get(17)?),
                    notes: r.get::<_, Option<String>>(18)?,
                })
            })
            .map_err(|e| format!("Failed querying local games for merge: {e}"))?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row.map_err(|e| format!("Failed decoding local game row: {e}"))?);
        }
        list
    };

    let doc_updated_epoch = parse_iso8601_to_epoch(&doc.updated_at);
    let mut imported_total = 0usize;
    let mut merged_count = 0usize;
    let mut added_count = 0usize;

    for (idx, imp) in doc.games.iter().enumerate() {
        let clean_title = imp.title.trim();
        if clean_title.is_empty() {
            continue;
        }
        imported_total += 1;

        let imp_platform = canonical_db_platform(&imp.platform);
        let imp_app_id = imp
            .steam_app_id
            .as_deref()
            .map(str::trim)
            .filter(|s| covers::valid_steam_app_id(s))
            .map(str::to_string);
        let imp_norm_title = normalize_sync_title(clean_title);

        if let Some(pos) =
            find_matching_local_row(&existing, imp_app_id.as_deref(), &imp_norm_title)
        {
            if existing[pos].blacklisted {
                continue;
            }

            let row = existing[pos].clone();
            let local_mins = row.effective_mins();
            let imp_mins = imp.playtime_mins.max(0);
            let merged_mins = local_mins.max(imp_mins);
            let merged_hours = (merged_mins as f64) / 60.0;
            let merged_sessions = row.total_sessions.max(0).max(imp.total_sessions.max(0));

            let local_lp_epoch = row
                .last_played_iso
                .as_deref()
                .and_then(parse_iso8601_to_epoch);
            let imp_lp_epoch = imp.last_played.as_deref().and_then(parse_iso8601_to_epoch);
            let imported_is_newer = match (local_lp_epoch, imp_lp_epoch.or(doc_updated_epoch)) {
                (Some(lt), Some(it)) => it > lt,
                (None, Some(_)) => true,
                _ => false,
            };

            let merged_last_played =
                most_recent_timestamp(row.last_played_iso.as_deref(), imp.last_played.as_deref());
            let merged_fps =
                merge_weighted_fps(row.effective_fps(), local_mins, imp.avg_fps, imp_mins);
            let merged_fav = row.favorite || imp.is_favorite;
            let merged_hidden = merge_is_hidden(
                row.hidden,
                row.is_newly_scanned_default(),
                imp.is_hidden,
                imported_is_newer,
            );
            let merged_tags = merge_custom_tags(&row.custom_tags, &imp.custom_tags);
            let merged_notes = merge_notes(
                row.notes.as_deref(),
                imp.notes.as_deref(),
                imported_is_newer,
            );

            let db_plat = canonical_db_platform(&row.platform);
            let mut new_steam_min = row.steam_playtime_min;
            let mut new_amd_min = row.amd_playtime_min;
            let mut new_local_min = row.local_playtime_min;
            if merged_mins > local_mins {
                if db_plat == "steam" {
                    new_steam_min =
                        new_steam_min.max(merged_mins - row.local_playtime_min.max(0));
                } else if new_amd_min > 0 {
                    new_amd_min = new_amd_min.max(merged_mins - row.local_playtime_min.max(0));
                } else {
                    new_local_min = new_local_min.max(merged_mins);
                }
            }

            let new_amd_fps = if row.amd_avg_fps.is_some() {
                merged_fps
            } else {
                row.amd_avg_fps
            };
            let new_steam_app_id = row.steam_app_id.clone().or_else(|| {
                if db_plat == "steam" {
                    imp_app_id.clone()
                } else {
                    None
                }
            });

            tx.execute(
                "UPDATE games
                 SET playtime_hours = ?1,
                     avg_fps = ?2,
                     amd_avg_fps = ?3,
                     last_played_iso = ?4,
                     favorite = ?5,
                     hidden = ?6,
                     steam_app_id = COALESCE(?7, steam_app_id),
                     steam_playtime_min = ?8,
                     amd_playtime_min = ?9,
                     local_playtime_min = ?10
                 WHERE id = ?11",
                params![
                    merged_hours,
                    merged_fps,
                    new_amd_fps,
                    merged_last_played,
                    i32::from(merged_fav),
                    i32::from(merged_hidden),
                    new_steam_app_id,
                    new_steam_min,
                    new_amd_min,
                    new_local_min,
                    row.id,
                ],
            )
            .map_err(|e| format!("Failed merging backup record for {}: {e}", row.title))?;

            if has_sessions {
                tx.execute(
                    "UPDATE games SET total_sessions = ?1 WHERE id = ?2",
                    params![merged_sessions, row.id],
                )
                .map_err(|e| format!("Failed updating total_sessions for {}: {e}", row.title))?;
            }
            if has_tags {
                let tags_json = serde_json::to_string(&merged_tags).unwrap_or_else(|_| "[]".into());
                tx.execute(
                    "UPDATE games SET custom_tags = ?1 WHERE id = ?2",
                    params![tags_json, row.id],
                )
                .map_err(|e| format!("Failed updating custom_tags for {}: {e}", row.title))?;
            }
            if has_notes {
                tx.execute(
                    "UPDATE games SET notes = ?1 WHERE id = ?2",
                    params![merged_notes, row.id],
                )
                .map_err(|e| format!("Failed updating notes for {}: {e}", row.title))?;
            }

            existing[pos] = LocalMergeRow {
                playtime_hours: merged_hours,
                avg_fps: merged_fps,
                amd_avg_fps: new_amd_fps,
                last_played_iso: merged_last_played,
                favorite: merged_fav,
                hidden: merged_hidden,
                steam_app_id: new_steam_app_id,
                steam_playtime_min: new_steam_min,
                amd_playtime_min: new_amd_min,
                local_playtime_min: new_local_min,
                total_sessions: merged_sessions,
                custom_tags: merged_tags,
                notes: merged_notes,
                ..row
            };
            merged_count += 1;
            continue;
        }

        // Insert missing game as uninstalled metadata record without fabricating fake .exe paths.
        let base_id = if imp_platform == "steam" {
            if let Some(ref aid) = imp_app_id {
                format!("stm-{aid}")
            } else {
                format!("stm-sync-{}", slugify_game_id(clean_title))
            }
        } else if imp_platform == "epic" {
            format!("epc-sync-{}", slugify_game_id(clean_title))
        } else {
            format!("ext-sync-{}", slugify_game_id(clean_title))
        };

        let mut new_id = base_id.clone();
        let mut suffix = 2usize;
        while existing.iter().any(|r| r.id == new_id) {
            new_id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let executable = if imp_platform == "steam" {
            if let Some(ref aid) = imp_app_id {
                format!("steam://rungameid/{aid}")
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let source_label = match imp_platform {
            "steam" => match imp_app_id.as_deref() {
                Some(aid) => format!("Steam · AppID {aid}"),
                None => "Steam · Restored Backup".to_string(),
            },
            "epic" => "Epic Games · Restored Backup".to_string(),
            _ => "Restored Backup · Relink Executable".to_string(),
        };

        let (palette, motif) = default_palette_and_motif(imp_platform, existing.len() + idx);
        let palette_json = serde_json::to_string(&palette)
            .unwrap_or_else(|_| "[\"#161b20\",\"#24303c\",\"#6c8ea8\"]".to_string());

        let imp_mins = imp.playtime_mins.max(0);
        let playtime_hours = (imp_mins as f64) / 60.0;
        let (steam_min, amd_min, local_min) = if imp_platform == "steam" {
            (imp_mins, 0, 0)
        } else {
            (0, 0, imp_mins)
        };
        let valid_fps = imp
            .avg_fps
            .filter(|&f| f.is_finite() && f > 0.0)
            .map(|f| (f * 100.0).round() / 100.0);
        let valid_last_played = most_recent_timestamp(None, imp.last_played.as_deref());
        let sessions = imp.total_sessions.max(0);
        let clean_tags = merge_custom_tags(&imp.custom_tags, &[]);
        let clean_notes = merge_notes(None, imp.notes.as_deref(), true);

        tx.execute(
            "INSERT INTO games (
                id, title, platform, source_label, playtime_hours, avg_fps, last_played_iso,
                installed, favorite, hidden, blacklisted, executable, launch_args, install_dir,
                cover_palette_json, cover_motif, steam_app_id,
                steam_playtime_min, amd_playtime_min, local_playtime_min
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, 0, ?10, '', '', ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                new_id,
                clean_title,
                imp_platform,
                source_label,
                playtime_hours,
                valid_fps,
                valid_last_played,
                i32::from(imp.is_favorite),
                i32::from(imp.is_hidden),
                executable,
                palette_json,
                motif,
                imp_app_id,
                steam_min,
                amd_min,
                local_min,
            ],
        )
        .map_err(|e| format!("Failed inserting restored game {clean_title}: {e}"))?;

        if has_sessions {
            tx.execute(
                "UPDATE games SET total_sessions = ?1 WHERE id = ?2",
                params![sessions, new_id],
            )
            .map_err(|e| format!("Failed saving total_sessions for {clean_title}: {e}"))?;
        }
        if has_tags && !clean_tags.is_empty() {
            let tags_json = serde_json::to_string(&clean_tags).unwrap_or_else(|_| "[]".into());
            tx.execute(
                "UPDATE games SET custom_tags = ?1 WHERE id = ?2",
                params![tags_json, new_id],
            )
            .map_err(|e| format!("Failed saving custom_tags for {clean_title}: {e}"))?;
        }
        if has_notes && clean_notes.is_some() {
            tx.execute(
                "UPDATE games SET notes = ?1 WHERE id = ?2",
                params![clean_notes, new_id],
            )
            .map_err(|e| format!("Failed saving notes for {clean_title}: {e}"))?;
        }

        existing.push(LocalMergeRow {
            id: new_id,
            title: clean_title.to_string(),
            platform: imp_platform.to_string(),
            playtime_hours,
            avg_fps: valid_fps,
            last_played_iso: valid_last_played,
            favorite: imp.is_favorite,
            hidden: imp.is_hidden,
            blacklisted: false,
            launch_args: String::new(),
            custom_cover_url: None,
            steam_app_id: imp_app_id,
            steam_playtime_min: steam_min,
            amd_playtime_min: amd_min,
            local_playtime_min: local_min,
            amd_avg_fps: None,
            total_sessions: sessions,
            custom_tags: clean_tags,
            notes: clean_notes,
        });
        added_count += 1;
    }

    let now_iso = now_iso8601_utc();
    let human = format_human_utc(&now_iso);
    let noun = if imported_total == 1 { "game" } else { "games" };
    let status_text =
        format!("Imported {imported_total} {noun} ({merged_count} merged, {added_count} added) · {human}");

    tx.execute(
        "INSERT INTO settings (key, value) VALUES ('last_sync_status', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![status_text],
    )
    .map_err(|e| format!("Failed recording import sync status: {e}"))?;

    tx.commit()
        .map_err(|e| format!("Failed committing import transaction: {e}"))?;

    Ok(ImportSyncSummary {
        path: source_label_path.to_string(),
        imported_total,
        merged_count,
        added_count,
        timestamp: now_iso,
        status_text,
    })
}

pub fn import_backup_from_path(
    conn: &mut Connection,
    source: &Path,
) -> Result<ImportSyncSummary, String> {
    let meta = fs::metadata(source)
        .map_err(|e| format!("Cannot read backup file {}: {e}", source.display()))?;
    if !meta.is_file() {
        return Err("Selected path is not a regular file.".to_string());
    }
    if meta.len() > 16 * 1024 * 1024 {
        return Err("Backup JSON file exceeds 16 MB safety limit.".to_string());
    }
    let raw = fs::read_to_string(source)
        .map_err(|e| format!("Failed reading {}: {e}", source.display()))?;
    let doc = parse_and_validate_backup_json(&raw)?;
    import_backup_document(conn, &doc, &source.to_string_lossy())
}

/// Uploads the sanitized `zetlauncher-sync.json` document to a validated Discord incoming webhook.
/// Never includes or echoes the webhook URL in error messages.
pub async fn upload_backup_to_discord(
    webhook_url: &str,
    doc: &SyncBackupDocument,
    timeout: Duration,
) -> Result<DiscordBackupResult, String> {
    let valid_url = validate_discord_webhook_url(webhook_url)?;
    let pretty_json = serde_json::to_string_pretty(doc)
        .map_err(|_| "Failed serializing backup payload.".to_string())?;

    let count = doc.games.len();
    let noun = if count == 1 { "game" } else { "games" };
    let human = format_human_utc(&doc.updated_at);
    let summary_line = format!("ZetLauncher metadata backup — {count} {noun} ({human})");
    let payload_json = serde_json::json!({ "content": summary_line }).to_string();

    let file_part = reqwest::multipart::Part::bytes(pretty_json.into_bytes())
        .file_name(DEFAULT_SYNC_FILENAME)
        .mime_str("application/json")
        .map_err(|_| "Failed building multipart JSON attachment.".to_string())?;

    let form = reqwest::multipart::Form::new()
        .text("payload_json", payload_json)
        .part("files[0]", file_part);

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(timeout)
        .user_agent("ZetLauncher/1.0")
        .build()
        .map_err(|_| "Failed initializing HTTP client for Discord backup.".to_string())?;

    let resp = client
        .post(&valid_url)
        .multipart(form)
        .send()
        .await
        .map_err(|err| {
            let clean = err.without_url();
            if clean.is_timeout() {
                "Discord backup timed out (check internet connection).".to_string()
            } else if clean.is_connect() {
                "Could not connect to Discord (offline or DNS error).".to_string()
            } else {
                "Discord backup request failed due to a network error.".to_string()
            }
        })?;

    let status = resp.status();
    if !status.is_success() {
        return Err(format!(
            "Discord webhook rejected the upload (HTTP {}).",
            status.as_u16()
        ));
    }

    let status_text = format!("Discord backup sent · {count} {noun} · {human}");
    Ok(DiscordBackupResult {
        games_count: count,
        timestamp: doc.updated_at.clone(),
        status_text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::init_schema;

    #[test]
    fn discord_webhook_validation_is_strict_and_never_echoes_secret() {
        assert!(validate_discord_webhook_url(
            "https://discord.com/api/webhooks/123456789012345678/AbCdEfGhIjKlMnOpQrStUvWxYz_123"
        )
        .is_ok());
        assert!(validate_discord_webhook_url(
            "  https://discordapp.com/api/webhooks/987654321/token_xyz  "
        )
        .is_ok());

        for bad in [
            "",
            "http://discord.com/api/webhooks/123/secret_tok_999",
            "https://evil.example.com/api/webhooks/123/secret_tok_999",
            "https://discord.com/api/webhooks/",
            "https://discord.com/api/webhooks/notdigits/secret_tok_999",
            "https://discord.com/api/webhooks/123456/",
            "https://discord.com/api/webhooks/123456/secret tok",
        ] {
            let err = validate_discord_webhook_url(bad).unwrap_err();
            assert!(
                !err.contains("secret_tok_999"),
                "Error message leaked secret token: {err}"
            );
        }
    }

    #[test]
    fn normalize_title_and_merge_helpers_follow_spec() {
        assert_eq!(
            normalize_sync_title("  EA SPORTS FC™ 26!! "),
            "ea sports fc 26"
        );
        assert_eq!(normalize_sync_title("osu!(lazer)"), "osu lazer");
        assert_eq!(normalize_sync_title("Karryn's Prison"), "karryns prison");

        // Weighted avg_fps: (60 * 100 + 120 * 200) / 300 = 100.0
        assert_eq!(
            merge_weighted_fps(Some(60.0), 100, Some(120.0), 200),
            Some(100.0)
        );
        // Zero playtime weight falls back to simple average: (50 + 90) / 2 = 70.0
        assert_eq!(merge_weighted_fps(Some(50.0), 0, Some(90.0), 0), Some(70.0));
        // Single valid side preserved
        assert_eq!(merge_weighted_fps(None, 120, Some(144.0), 0), Some(144.0));
        assert_eq!(merge_weighted_fps(Some(75.0), 50, Some(0.0), 80), Some(75.0));

        // Most recent valid timestamp
        assert_eq!(
            most_recent_timestamp(
                Some("2026-11-01T10:00:00Z"),
                Some("2026-12-15T08:30:00Z")
            )
            .as_deref(),
            Some("2026-12-15T08:30:00Z")
        );
        assert_eq!(
            most_recent_timestamp(Some("2026-11-01T10:00:00Z"), Some("not-a-timestamp")).as_deref(),
            Some("2026-11-01T10:00:00Z")
        );

        // Case-insensitive custom_tags union
        let tags = merge_custom_tags(
            &["Action".into(), "RPG".into()],
            &["rpg".into(), "Co-Op".into()],
        );
        assert_eq!(tags, vec!["Action", "RPG", "Co-Op"]);

        // Notes merge
        assert_eq!(
            merge_notes(Some(""), Some("Imported note"), false).as_deref(),
            Some("Imported note")
        );
        assert_eq!(
            merge_notes(Some("Local note"), Some("Older note"), false).as_deref(),
            Some("Local note")
        );
        assert_eq!(
            merge_notes(Some("Local note"), Some("Newer note"), true).as_deref(),
            Some("Newer note")
        );
    }

    #[test]
    fn export_excludes_secrets_and_paths_and_import_merges_non_destructively() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();

        // Store sensitive settings that MUST NEVER appear in exported JSON.
        conn.execute(
            "INSERT INTO settings (key, value) VALUES
             ('steamgriddb_api_key', 'SGDB_SUPER_SECRET_KEY_123'),
             ('discord_webhook_url', 'https://discord.com/api/webhooks/111222/WEBHOOK_SECRET_456')",
            [],
        )
        .unwrap();

        // Insert 1 Steam game, 1 Non-Steam game, 1 local-only game, and 1 blacklisted entry.
        conn.execute(
            "INSERT INTO games (
                id, title, platform, source_label, playtime_hours, avg_fps, last_played_iso,
                installed, favorite, hidden, blacklisted, executable, launch_args, install_dir,
                cover_palette_json, cover_motif, custom_cover_url, steam_app_id,
                steam_playtime_min, amd_playtime_min, local_playtime_min, amd_avg_fps, total_sessions
            ) VALUES
            ('stm-550', 'Left 4 Dead 2', 'steam', 'Steam · AppID 550', 2.0, 120.0, '2026-12-01T10:00:00Z',
             1, 0, 0, 0, 'C:\\SecretPath\\l4d2.exe', '-novid', 'C:\\SecretPath', '[\"#111\",\"#222\",\"#333\"]',
             'topo', 'C:\\Users\\Private\\covers\\l4d2.png', '550', 120, 0, 0, 120.0, 3),
            ('amd-arknights', 'Arknights', 'non_steam', 'AMD Adrenalin', 1.0, 60.0, '2026-12-02T10:00:00Z',
             1, 1, 0, 0, 'D:\\Games\\Arknights\\Arknights.exe', '', 'D:\\Games\\Arknights', '[\"#111\",\"#222\",\"#333\"]',
             'arch', NULL, NULL, 0, 60, 0, 60.0, 2),
            ('stm-228980', 'Steamworks Common Redistributables', 'steam', 'Steam', 0.0, NULL, NULL,
             1, 0, 0, 1, 'steam://rungameid/228980', '', '', '[\"#111\",\"#222\",\"#333\"]',
             'topo', NULL, '228980', 0, 0, 0, NULL, 0)",
            [],
        )
        .unwrap();

        let tmp_dir = std::env::temp_dir().join(format!(
            "zetlauncher_sync_unit_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        let export_path = tmp_dir.join("zetlauncher-sync.json");

        let exp = export_backup_to_path(&conn, &export_path).unwrap();
        assert_eq!(exp.games_count, 2); // Blacklisted game excluded!

        let json_raw = fs::read_to_string(&export_path).unwrap();
        assert!(!json_raw.contains("SGDB_SUPER_SECRET_KEY_123"));
        assert!(!json_raw.contains("WEBHOOK_SECRET_456"));
        assert!(!json_raw.contains("SecretPath"));
        assert!(!json_raw.contains("D:\\Games\\Arknights"));
        assert!(!json_raw.contains("Private\\covers"));
        assert!(!json_raw.contains("Steamworks Common Redistributables"));

        // Prepare an incoming backup with updated stats for Left 4 Dead 2, title-matched osu!(lazer) missing locally,
        // and verify local-only Arknights is NEVER deleted!
        let incoming_json = r#"{
          "version": 1,
          "app": "ZetLauncher",
          "updated_at": "2026-12-19T18:00:00Z",
          "games": [
            {
              "title": "Left 4 Dead 2 (Renamed on Laptop)",
              "platform": "steam",
              "steam_app_id": "550",
              "playtime_mins": 240,
              "avg_fps": 90.0,
              "total_sessions": 8,
              "last_played": "2026-12-18T20:00:00Z",
              "is_favorite": true,
              "is_hidden": true
            },
            {
              "title": "osu!(lazer)",
              "platform": "non_steam",
              "playtime_mins": 300,
              "avg_fps": 240.0,
              "total_sessions": 15,
              "last_played": "2026-12-19T12:00:00Z",
              "is_favorite": true,
              "is_hidden": false
            }
          ]
        }"#;

        let parsed = parse_and_validate_backup_json(incoming_json).unwrap();
        let summary = import_backup_document(&mut conn, &parsed, "memory.json").unwrap();
        assert_eq!(summary.imported_total, 2);
        assert_eq!(summary.merged_count, 1);
        assert_eq!(summary.added_count, 1);

        // Verify Left 4 Dead 2 merged by steam_app_id=550:
        // playtime = max(120, 240) = 240 min (4.0h), weighted FPS = (120*120 + 90*240)/360 = 100.0,
        // favorite = false || true = true, total_sessions = max(3, 8) = 8, executable untouched!
        let (l4d_hrs, l4d_fps, l4d_fav, l4d_exe, l4d_sess): (f64, f64, i32, String, i64) = conn
            .query_row(
                "SELECT playtime_hours, avg_fps, favorite, executable, total_sessions FROM games WHERE id = 'stm-550'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert!((l4d_hrs - 4.0).abs() < 1e-6);
        assert!((l4d_fps - 100.0).abs() < 1e-6);
        assert_eq!(l4d_fav, 1);
        assert_eq!(l4d_exe, "C:\\SecretPath\\l4d2.exe");
        assert_eq!(l4d_sess, 8);

        // Verify osu!(lazer) inserted as non-installed without fake .exe path!
        let (osu_inst, osu_exe, osu_min): (i32, String, i64) = conn
            .query_row(
                "SELECT installed, executable, local_playtime_min FROM games WHERE title = 'osu!(lazer)'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(osu_inst, 0);
        assert_eq!(osu_exe, "");
        assert_eq!(osu_min, 300);

        // Verify Arknights (absent from incoming JSON) was NOT deleted!
        let ark_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM games WHERE id = 'amd-arknights'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ark_exists, 1);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
