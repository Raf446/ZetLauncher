use super::{decode_text_lossy, read_bytes_readonly};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

const MAX_GMDB_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct AmdGameRecord {
    pub title: String,
    pub exe_path: String,
    pub playtime_min: i64,
    pub avg_fps: Option<f64>,
    pub steam_app_id: Option<String>,
}

/// Extracts the real executable path from a value that may be a quoted command line with arguments.
pub fn clean_exe_path(raw: &str) -> String {
    let t = raw.trim();
    if let Some(rest) = t.strip_prefix('"') {
        return rest.split('"').next().unwrap_or("").trim().to_string();
    }
    if Path::new(t).exists() {
        return t.to_string();
    }
    let low = t.to_ascii_lowercase();
    if let Some(i) = low.find(".exe") {
        return t[..i + 4].to_string();
    }
    t.to_string()
}

fn digits_after(hay_lower: &str, needle: &str) -> Option<String> {
    let pos = hay_lower.find(needle)? + needle.len();
    let digits: String = hay_lower[pos..]
        .trim_start_matches([' ', '=', ':'])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (!digits.is_empty() && digits.len() <= 12).then_some(digits)
}

/// Detects `steamappid:<digits>` or a Steam app id field in an AMD entry.
fn extract_steam_app_id(map: &Map<String, Value>) -> Option<String> {
    for (k, v) in map {
        let low = k.to_ascii_lowercase();
        if matches!(low.as_str(), "steam_app_id" | "steamappid" | "steam_appid" | "steam_id" | "app_id" | "appid") {
            let s = match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.trim().to_string(),
                _ => continue,
            };
            if !s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit()) {
                return Some(s);
            }
        }
    }
    for v in map.values() {
        if let Some(s) = v.as_str() {
            let low = s.to_ascii_lowercase();
            if let Some(id) = digits_after(&low, "steamappid") {
                return Some(id);
            }
            if let Some(id) = digits_after(&low, "steam://rungameid/") {
                return Some(id);
            }
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
pub struct AmdScanOutcome {
    pub records: Vec<AmdGameRecord>,
    pub source_found: bool,
    pub warnings: Vec<String>,
}

pub fn resolve_gmdb_path(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(custom) = override_path {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            return Some(Path::new(&local_app_data).join(r"AMD\CN\gmdb.blb"));
        }
    }

    None
}

// Snapshots gmdb.blb bytes into memory strictly read-only, then parses varying Adrenalin JSON schemas.
pub fn scan_amd_gmdb(override_path: Option<&str>) -> AmdScanOutcome {
    let mut outcome = AmdScanOutcome::default();

    let Some(gmdb_path) = resolve_gmdb_path(override_path) else {
        outcome
            .warnings
            .push("AMD Adrenalin gmdb.blb path is not configured on this OS.".to_string());
        return outcome;
    };

    if !gmdb_path.exists() {
        outcome.warnings.push(format!(
            "AMD Adrenalin database not found at {}.",
            gmdb_path.display()
        ));
        return outcome;
    }

    let snapshot_bytes = match read_bytes_readonly(&gmdb_path, MAX_GMDB_BYTES) {
        Ok(b) => b,
        Err(e) => {
            outcome
                .warnings
                .push(format!("AMD gmdb.blb could not be read: {e}"));
            return outcome;
        }
    };

    if snapshot_bytes.is_empty() {
        outcome
            .warnings
            .push("AMD gmdb.blb is empty (0 bytes).".to_string());
        return outcome;
    }

    let Some(json_root) = parse_gmdb_json_defensively(&snapshot_bytes) else {
        outcome.warnings.push(format!(
            "AMD gmdb.blb at {} uses an unrecognized binary or non-JSON schema.",
            gmdb_path.display()
        ));
        return outcome;
    };

    outcome.source_found = true;
    let mut raw_objects = Vec::new();
    collect_candidate_game_objects(&json_root, 0, &mut raw_objects);

    if raw_objects.is_empty() {
        // Check if root itself was a recognized empty container before warning.
        let known_empty = json_root.is_array()
            || json_root
                .as_object()
                .map(|m| {
                    m.keys().any(|k| {
                        matches!(
                            k.to_ascii_lowercase().as_str(),
                            "games" | "applicationlist" | "applications" | "entries" | "gamelist"
                        )
                    })
                })
                .unwrap_or(false);

        if !known_empty {
            outcome.warnings.push(
                "AMD gmdb.blb JSON parsed, but no recognized game list fields were found."
                    .to_string(),
            );
        }
        return outcome;
    }

    for obj in raw_objects {
        if let Some(rec) = extract_amd_record(obj) {
            outcome.records.push(rec);
        }
    }

    outcome
}

fn parse_gmdb_json_defensively(bytes: &[u8]) -> Option<Value> {
    if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
        return Some(v);
    }

    let decoded = decode_text_lossy(bytes);
    let trimmed = decoded.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }

    // Some Adrenalin builds prepend a small binary header before the JSON root object/array.
    let first_obj = trimmed.find('{');
    let first_arr = trimmed.find('[');
    let start = match (first_obj, first_arr) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }?;

    let slice = &trimmed[start..];
    let end = if slice.starts_with('{') {
        slice.rfind('}')?
    } else {
        slice.rfind(']')?
    };

    serde_json::from_str::<Value>(&slice[..=end]).ok()
}

fn collect_candidate_game_objects<'a>(
    node: &'a Value,
    depth: usize,
    out: &mut Vec<&'a Map<String, Value>>,
) {
    if depth > 8 {
        return;
    }
    match node {
        Value::Array(items) => {
            for item in items {
                if let Value::Object(map) = item {
                    if looks_like_game_entry(map) {
                        out.push(map);
                    } else {
                        collect_candidate_game_objects(item, depth + 1, out);
                    }
                }
            }
        }
        Value::Object(map) => {
            if depth > 0 && looks_like_game_entry(map) {
                out.push(map);
                return;
            }
            for val in map.values() {
                if val.is_array() || val.is_object() {
                    collect_candidate_game_objects(val, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

fn looks_like_game_entry(map: &Map<String, Value>) -> bool {
    let has_exe = find_string_field(
        map,
        &[
            "exe_path",
            "exepath",
            "executable",
            "binary_path",
            "app_path",
            "install_path",
            "commandline",
            "full_path",
            "path",
        ],
    )
    .is_some();

    let has_title = find_string_field(
        map,
        &[
            "title",
            "game_title",
            "gametitle",
            "display_name",
            "displayname",
            "app_name",
            "appname",
            "name",
        ],
    )
    .is_some();

    has_exe || (has_title && has_telemetry_key(map))
}

fn has_telemetry_key(map: &Map<String, Value>) -> bool {
    map.keys().any(|k| {
        let low = k.to_ascii_lowercase();
        low.contains("fps") || low.contains("play") || low.contains("time")
    })
}

fn find_string_field(map: &Map<String, Value>, candidates: &[&str]) -> Option<String> {
    for target in candidates {
        for (k, v) in map {
            if k.eq_ignore_ascii_case(target) {
                if let Some(s) = v.as_str() {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

fn parse_number_value(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn parse_duration_string_to_minutes(s: &str) -> Option<i64> {
    let t = s.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }

    // HH:MM:SS or MM:SS
    if t.contains(':') {
        let parts: Vec<&str> = t.split(':').collect();
        if parts.len() == 3 {
            let h = parts[0].parse::<f64>().ok()?;
            let m = parts[1].parse::<f64>().ok()?;
            let sec = parts[2].parse::<f64>().ok()?;
            return Some((h * 60.0 + m + sec / 60.0).round() as i64);
        }
        if parts.len() == 2 {
            let m = parts[0].parse::<f64>().ok()?;
            let sec = parts[1].parse::<f64>().ok()?;
            return Some((m + sec / 60.0).round() as i64);
        }
    }

    if let Some(num) = t.strip_suffix("ms").and_then(|v| v.trim().parse::<f64>().ok()) {
        return Some((num / 60_000.0).round() as i64);
    }
    if let Some(num) = t
        .strip_suffix("sec")
        .or_else(|| t.strip_suffix('s'))
        .and_then(|v| v.trim().parse::<f64>().ok())
    {
        return Some((num / 60.0).round() as i64);
    }
    if let Some(num) = t
        .strip_suffix("min")
        .or_else(|| t.strip_suffix('m'))
        .and_then(|v| v.trim().parse::<f64>().ok())
    {
        return Some(num.round() as i64);
    }
    if let Some(num) = t
        .strip_suffix("hr")
        .or_else(|| t.strip_suffix('h'))
        .and_then(|v| v.trim().parse::<f64>().ok())
    {
        return Some((num * 60.0).round() as i64);
    }

    None
}

fn extract_playtime_minutes(map: &Map<String, Value>) -> i64 {
    let unit_hint = find_string_field(map, &["playtime_unit", "time_unit", "duration_unit"])
        .unwrap_or_default()
        .to_ascii_lowercase();

    for (k, v) in map {
        let low = k.to_ascii_lowercase();
        let is_playtime_key = matches!(
            low.as_str(),
            "play_time_minutes"
                | "total_played_mins"
                | "playtimeminutes"
                | "playtime_min"
                | "total_playtime_min"
                | "time_played_min"
                | "play_time_seconds"
                | "playtimeseconds"
                | "play_time_sec"
                | "total_time_played_sec"
                | "seconds_played"
                | "duration_sec"
                | "timeplayedseconds"
                | "play_time_ms"
                | "playtimems"
                | "total_time_ms"
                | "duration_ms"
                | "play_time_hours"
                | "playtimehours"
                | "hours_played"
                | "play_time"
                | "playtime"
                | "total_play_time"
                | "total_playtime"
                | "total_time_played"
                | "time_played"
                | "session_total_time"
        );
        if !is_playtime_key {
            continue;
        }

        if let Some(s) = v.as_str() {
            if let Some(parsed_mins) = parse_duration_string_to_minutes(s) {
                return parsed_mins.max(0);
            }
        }

        let Some(raw_num) = parse_number_value(v) else {
            continue;
        };
        if !raw_num.is_finite() || raw_num <= 0.0 {
            continue;
        }

        let mins = if low.contains("ms") || unit_hint.starts_with("ms") {
            (raw_num / 60_000.0).round() as i64
        } else if low.contains("hour") || low.ends_with("_hr") || unit_hint.starts_with("hour") {
            (raw_num * 60.0).round() as i64
        } else if low.contains("min") || unit_hint.starts_with("min") {
            raw_num.round() as i64
        } else {
            // Adrenalin CN gmdb.blb stores bare play_time / total_time_played in seconds.
            let m = (raw_num / 60.0).round() as i64;
            if m == 0 && raw_num >= 30.0 { 1 } else { m }
        };

        return mins.max(0);
    }

    0
}

fn extract_avg_fps(map: &Map<String, Value>) -> Option<f64> {
    let candidates = [
        "Avg. FPS",
        "avg_fps",
        "average_fps",
        "avgfps",
        "averagefps",
        "hist_fps_avg",
        "fps_avg",
        "mean_fps",
    ];

    for target in candidates {
        for (k, v) in map {
            if k.eq_ignore_ascii_case(target) {
                if let Some(fps) = parse_number_value(v) {
                    if fps.is_finite() && fps > 0.5 && fps < 5000.0 {
                        return Some(fps);
                    }
                }
            }
        }
    }

    // Some Adrenalin versions nest performance counters inside a "telemetry" or "performance" sub-object.
    for sub_key in ["telemetry", "performance", "stats", "metrics"] {
        for (k, v) in map {
            if k.eq_ignore_ascii_case(sub_key) {
                if let Some(sub_obj) = v.as_object() {
                    if let Some(fps) = extract_avg_fps(sub_obj) {
                        return Some(fps);
                    }
                }
            }
        }
    }

    None
}

fn derive_title_from_exe(exe_path: &str) -> String {
    Path::new(exe_path.trim().trim_matches('"'))
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn extract_amd_record(map: &Map<String, Value>) -> Option<AmdGameRecord> {
    let exe_path = find_string_field(
        map,
        &[
            "exe_path",
            "exepath",
            "executable",
            "binary_path",
            "app_path",
            "install_path",
            "commandline",
            "full_path",
            "path",
        ],
    )
    .unwrap_or_default();

    let mut title = find_string_field(
        map,
        &[
            "title",
            "game_title",
            "gametitle",
            "display_name",
            "displayname",
            "app_name",
            "appname",
            "name",
        ],
    )
    .unwrap_or_default();

    if title.is_empty() && !exe_path.is_empty() {
        title = derive_title_from_exe(&exe_path);
    }

    if title.is_empty() && exe_path.is_empty() {
        return None;
    }

    let playtime_min = extract_playtime_minutes(map);
    let avg_fps = extract_avg_fps(map);
    let steam_app_id = extract_steam_app_id(map);

    Some(AmdGameRecord {
        title,
        exe_path,
        playtime_min,
        avg_fps,
        steam_app_id,
    })
}
