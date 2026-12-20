use super::{decode_text_lossy, read_bytes_readonly};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_ACF_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LOCALCONFIG_BYTES: u64 = 64 * 1024 * 1024;
const MAX_VDF_DEPTH: usize = 64;

#[derive(Clone, Debug)]
pub struct SteamInstalledManifest {
    pub app_id: String,
    pub title: String,
    pub install_dir: String,
    pub is_redist: bool,
}

#[derive(Clone, Debug, Default)]
pub struct LocalAppTelemetry {
    pub playtime_min: i64,
    pub last_played_epoch: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct SteamScanOutcome {
    pub manifests: Vec<SteamInstalledManifest>,
    pub local_playtime_by_app: HashMap<String, LocalAppTelemetry>,
    pub web_owned_games: Vec<WebOwnedGame>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct WebOwnedGame {
    pub app_id: String,
    pub name: Option<String>,
    pub playtime_min: i64,
}

fn is_valid_app_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn discover_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    #[cfg(target_os = "windows")]
    {
        for candidate in [
            r"C:\Program Files (x86)\Steam",
            r"C:\Program Files\Steam",
        ] {
            let p = PathBuf::from(candidate);
            if p.is_dir() && !roots.contains(&p) {
                roots.push(p);
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(home) = std::env::var("HOME") {
            for rel in [".local/share/Steam", ".steam/steam"] {
                let p = Path::new(&home).join(rel);
                if p.is_dir() && !roots.contains(&p) {
                    roots.push(p);
                }
            }
        }
    }

    roots
}

fn extract_vdf_quoted_value(line: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let trimmed = line.trim();
    if !trimmed.eq_ignore_ascii_case(&needle)
        && !trimmed
            .get(..needle.len())
            .map(|p| p.eq_ignore_ascii_case(&needle))
            .unwrap_or(false)
    {
        return None;
    }
    let rest = trimmed[needle.len()..].trim();
    let stripped = rest.strip_prefix('"')?;
    let end_idx = stripped.find('"')?;
    Some(stripped[..end_idx].replace("\\\\", "\\"))
}

fn extract_acf_field(contents: &str, key: &str) -> Option<String> {
    for line in contents.lines() {
        if let Some(val) = extract_vdf_quoted_value(line, key) {
            return Some(val);
        }
    }
    None
}

fn discover_steam_library_dirs(steam_roots: &[PathBuf], warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in steam_roots {
        let default_apps = root.join("steamapps");
        if default_apps.is_dir() {
            let vdf_path = default_apps.join("libraryfolders.vdf");
            if vdf_path.is_file() {
                match read_bytes_readonly(&vdf_path, MAX_ACF_BYTES) {
                    Ok(bytes) => {
                        let vdf_raw = decode_text_lossy(&bytes);
                        for line in vdf_raw.lines() {
                            if let Some(folder) = extract_vdf_quoted_value(line, "path") {
                                let apps_dir = Path::new(&folder).join("steamapps");
                                if apps_dir.is_dir() && !dirs.contains(&apps_dir) {
                                    dirs.push(apps_dir);
                                }
                            }
                        }
                    }
                    Err(e) => warnings.push(e),
                }
            }
            if !dirs.contains(&default_apps) {
                dirs.push(default_apps);
            }
        }
    }
    dirs
}

#[derive(Debug)]
enum VdfToken {
    Str(String),
    LBrace,
    RBrace,
}

fn tokenize_vdf(input: &str) -> Vec<VdfToken> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'{' {
            tokens.push(VdfToken::LBrace);
            i += 1;
            continue;
        }
        if b == b'}' {
            tokens.push(VdfToken::RBrace);
            i += 1;
            continue;
        }
        if b == b'"' {
            i += 1;
            let mut s = String::new();
            while i < len {
                let ch = bytes[i];
                if ch == b'\\' && i + 1 < len {
                    let next = bytes[i + 1];
                    match next {
                        b'"' | b'\\' => s.push(next as char),
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        other => {
                            s.push('\\');
                            s.push(other as char);
                        }
                    }
                    i += 2;
                    continue;
                }
                if ch == b'"' {
                    i += 1;
                    break;
                }
                // Preserve full UTF-8 slice for non-ASCII characters if needed, though keys/numbers are ASCII.
                let rest = &input[i..];
                if let Some(c) = rest.chars().next() {
                    s.push(c);
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(VdfToken::Str(s));
            continue;
        }
        // Unquoted token fallback
        let start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'{' && bytes[i] != b'}' && bytes[i] != b'"' {
            i += 1;
        }
        if i > start {
            tokens.push(VdfToken::Str(input[start..i].to_string()));
        }
    }
    tokens
}

// Parses Steam's localconfig.vdf KeyValues tree and extracts Playtime (minutes) and LastPlayed per AppID.
pub fn parse_localconfig_playtime(vdf_text: &str) -> HashMap<String, LocalAppTelemetry> {
    let tokens = tokenize_vdf(vdf_text);
    let mut out: HashMap<String, LocalAppTelemetry> = HashMap::new();
    let mut path_stack: Vec<String> = Vec::new();
    let mut pending_key: Option<String> = None;

    let mut idx = 0;
    while idx < tokens.len() {
        match &tokens[idx] {
            VdfToken::Str(val) => {
                if let Some(key) = pending_key.take() {
                    // Key-Value leaf inside current path_stack
                    if let Some(app_id) = active_steam_apps_appid(&path_stack) {
                        if key.eq_ignore_ascii_case("Playtime") {
                            if let Ok(mins) = val.trim().parse::<i64>() {
                                if mins >= 0 {
                                    let entry = out.entry(app_id).or_default();
                                    if mins > entry.playtime_min {
                                        entry.playtime_min = mins;
                                    }
                                }
                            }
                        } else if key.eq_ignore_ascii_case("LastPlayed") {
                            if let Ok(ts) = val.trim().parse::<i64>() {
                                if ts > 0 {
                                    let entry = out.entry(app_id).or_default();
                                    entry.last_played_epoch = Some(
                                        entry.last_played_epoch.map_or(ts, |prev| prev.max(ts)),
                                    );
                                }
                            }
                        }
                    }
                } else {
                    pending_key = Some(val.clone());
                }
            }
            VdfToken::LBrace => {
                if path_stack.len() < MAX_VDF_DEPTH {
                    let section = pending_key.take().unwrap_or_default();
                    path_stack.push(section);
                } else {
                    pending_key = None;
                }
            }
            VdfToken::RBrace => {
                pending_key = None;
                path_stack.pop();
            }
        }
        idx += 1;
    }

    out
}

fn active_steam_apps_appid(stack: &[String]) -> Option<String> {
    // Matches .../Software/Valve/Steam/apps/<appid> (case-insensitive)
    let n = stack.len();
    if n < 2 {
        return None;
    }
    for pos in 0..(n - 1) {
        if stack[pos].eq_ignore_ascii_case("apps") {
            let candidate = &stack[pos + 1];
            // Verify ancestor contains "steam" to avoid unrelated "apps" blocks
            let has_steam_ancestor = stack[..pos]
                .iter()
                .any(|seg| seg.eq_ignore_ascii_case("steam"));
            if has_steam_ancestor && is_valid_app_id(candidate) && pos + 2 == n {
                return Some(candidate.clone());
            }
        }
    }
    None
}

fn scan_userdata_localconfigs(
    steam_roots: &[PathBuf],
    preferred_steam_id_64: Option<&str>,
    warnings: &mut Vec<String>,
) -> HashMap<String, LocalAppTelemetry> {
    let mut merged: HashMap<String, LocalAppTelemetry> = HashMap::new();

    let preferred_account_id: Option<String> = preferred_steam_id_64
        .and_then(|s| s.trim().parse::<u64>().ok())
        .and_then(|id64| id64.checked_sub(76_561_197_960_265_728))
        .map(|acc| acc.to_string());

    for root in steam_roots {
        let userdata = root.join("userdata");
        if !userdata.is_dir() {
            continue;
        }
        let entries = match fs::read_dir(&userdata) {
            Ok(e) => e,
            Err(e) => {
                warnings.push(format!("Cannot read Steam userdata {}: {e}", userdata.display()));
                continue;
            }
        };

        for entry in entries.flatten() {
            let folder_path = entry.path();
            if !folder_path.is_dir() {
                continue;
            }
            let folder_name = folder_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !folder_name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if let Some(pref) = &preferred_account_id {
                if folder_name != pref {
                    continue;
                }
            }

            let vdf_path = folder_path.join("config").join("localconfig.vdf");
            if !vdf_path.is_file() {
                continue;
            }

            match read_bytes_readonly(&vdf_path, MAX_LOCALCONFIG_BYTES) {
                Ok(bytes) => {
                    let text = decode_text_lossy(&bytes);
                    let parsed = parse_localconfig_playtime(&text);
                    for (app_id, telem) in parsed {
                        let target = merged.entry(app_id).or_default();
                        if telem.playtime_min > target.playtime_min {
                            target.playtime_min = telem.playtime_min;
                        }
                        if let Some(ts) = telem.last_played_epoch {
                            target.last_played_epoch =
                                Some(target.last_played_epoch.map_or(ts, |p| p.max(ts)));
                        }
                    }
                }
                Err(e) => warnings.push(e),
            }
        }
    }

    merged
}

#[derive(Deserialize)]
struct GetOwnedGamesEnvelope {
    response: Option<GetOwnedGamesBody>,
}

#[derive(Deserialize)]
struct GetOwnedGamesBody {
    games: Option<Vec<RawSteamApiGame>>,
}

#[derive(Deserialize)]
struct RawSteamApiGame {
    appid: u64,
    name: Option<String>,
    #[serde(default)]
    playtime_forever: i64,
}

async fn fetch_steam_web_api_playtime(
    api_key: &str,
    steam_id_64: &str,
) -> Result<Vec<WebOwnedGame>, String> {
    let key = api_key.trim();
    let sid = steam_id_64.trim();
    if !sid.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Steam Web API skipped: steam_id_64 must contain only digits.".to_string());
    }

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("Failed building HTTP client: {e}"))?;

    let url = reqwest::Url::parse_with_params(
        "https://api.steampowered.com/IPlayerService/GetOwnedGames/v1/",
        &[
            ("key", key),
            ("steamid", sid),
            ("include_appinfo", "1"),
            ("include_played_free_games", "1"),
            ("format", "json"),
        ],
    )
    .map_err(|_| "Failed building Steam Web API URL.".to_string())?;

    let resp = client.get(url).send().await.map_err(|e| {
        if e.is_timeout() || e.is_connect() {
            "Steam Web API unreachable (offline or timed out); using local Steam playtime.".to_string()
        } else {
            let sanitized = e.without_url().to_string().replace(key, "[REDACTED]");
            format!("Steam Web API request failed: {sanitized}")
        }
    })?;

    if !resp.status().is_success() {
        return Err(format!("Steam Web API returned HTTP {}", resp.status()));
    }

    let payload: GetOwnedGamesEnvelope = resp.json().await.map_err(|e| {
        let sanitized = e.to_string().replace(key, "[REDACTED]");
        format!("Steam Web API JSON parse failed: {sanitized}")
    })?;

    let list = payload
        .response
        .and_then(|r| r.games)
        .unwrap_or_default()
        .into_iter()
        .map(|g| WebOwnedGame {
            app_id: g.appid.to_string(),
            name: g.name,
            playtime_min: g.playtime_forever.max(0),
        })
        .collect();

    Ok(list)
}

pub async fn scan_steam(
    steam_api_key: Option<&str>,
    steam_id_64: Option<&str>,
) -> SteamScanOutcome {
    let mut outcome = SteamScanOutcome::default();
    let roots = discover_steam_roots();
    let lib_dirs = discover_steam_library_dirs(&roots, &mut outcome.warnings);

    for steam_apps in lib_dirs {
        let entries = match fs::read_dir(&steam_apps) {
            Ok(e) => e,
            Err(e) => {
                outcome
                    .warnings
                    .push(format!("Cannot read {}: {e}", steam_apps.display()));
                continue;
            }
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
                continue;
            }
            let bytes = match read_bytes_readonly(&path, MAX_ACF_BYTES) {
                Ok(b) => b,
                Err(e) => {
                    outcome.warnings.push(e);
                    continue;
                }
            };
            let raw = decode_text_lossy(&bytes);
            let app_id = extract_acf_field(&raw, "appid").unwrap_or_default();
            let title = extract_acf_field(&raw, "name").unwrap_or_default();
            let install_sub = extract_acf_field(&raw, "installdir").unwrap_or_default();

            if !is_valid_app_id(&app_id) || title.trim().is_empty() {
                continue;
            }
            if install_sub.contains("..") {
                outcome.warnings.push(format!(
                    "Skipped Steam manifest {} due to unsafe installdir traversal",
                    app_id
                ));
                continue;
            }

            let is_redist = title.contains("Steamworks Common Redistributables");
            let install_dir = steam_apps
                .join("common")
                .join(&install_sub)
                .to_string_lossy()
                .to_string();

            outcome.manifests.push(SteamInstalledManifest {
                app_id,
                title,
                install_dir,
                is_redist,
            });
        }
    }

    let non_empty_id64 = steam_id_64.filter(|s| !s.trim().is_empty());
    let mut local_map = scan_userdata_localconfigs(&roots, non_empty_id64, &mut outcome.warnings);
    if local_map.is_empty() && non_empty_id64.is_some() {
        // Fall back to scanning all local userdata folders if the configured SteamID64 had no local folder.
        local_map = scan_userdata_localconfigs(&roots, None, &mut outcome.warnings);
    }
    outcome.local_playtime_by_app = local_map;

    if let (Some(key), Some(sid)) = (
        steam_api_key.filter(|k| !k.trim().is_empty()),
        non_empty_id64,
    ) {
        match fetch_steam_web_api_playtime(key, sid).await {
            Ok(web_games) => outcome.web_owned_games = web_games,
            Err(warn) => outcome.warnings.push(warn),
        }
    }

    outcome
}
