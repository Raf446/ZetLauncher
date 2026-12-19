//! Internet-only cover art fetcher and local cache under `<app_data_dir>/covers/`.
//! Never reads Steam's local `appcache/librarycache`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const MAX_COVER_BYTES: u64 = 8 * 1024 * 1024;
const ALLOWED_EXT: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const CACHE_EXTS: [&str; 3] = ["jpg", "png", "webp"];

pub struct FetchedCover {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub source_url: String,
}

pub fn covers_dir(app_data: &Path) -> Result<PathBuf, String> {
    let dir = app_data.join("covers");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Game ids become file names, so only a conservative charset is accepted.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn valid_steam_app_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 12 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Direct Steam portrait poster URLs in fallback priority order.
pub fn steam_direct_poster_urls(app_id: &str) -> Vec<String> {
    if !valid_steam_app_id(app_id) {
        return Vec::new();
    }
    vec![
        format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/library_600x900.jpg"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_600x900.jpg"),
        format!("https://steamcdn-a.akamaihd.net/steam/apps/{app_id}/library_600x900.jpg"),
    ]
}

/// Direct Steam landscape `header.jpg` URLs as final fallback for unlisted AppIDs where `appdetails` returns `success: false`.
pub fn steam_direct_header_urls(app_id: &str) -> Vec<String> {
    if !valid_steam_app_id(app_id) {
        return Vec::new();
    }
    vec![
        format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/header.jpg"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/header.jpg"),
        format!("https://steamcdn-a.akamaihd.net/steam/apps/{app_id}/header.jpg"),
    ]
}

fn detect_image_ext(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("png")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn has_image_magic(b: &[u8]) -> bool {
    detect_image_ext(b).is_some()
}

/// Parses `(width, height)` from JPEG, PNG, or WebP headers without external image crates.
pub fn image_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        if b.len() < 24 || &b[12..16] != b"IHDR" {
            return None;
        }
        let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
        let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }

    if b.len() >= 30 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        let chunk = &b[12..16];
        if chunk == b"VP8 " && b[23..26] == [0x9D, 0x01, 0x2A] {
            let w = u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3FFF);
            return (w > 0 && h > 0).then_some((w, h));
        } else if chunk == b"VP8L" && b[20] == 0x2F {
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            return Some((w, h));
        } else if chunk == b"VP8X" {
            let w = (u32::from(b[24]) | (u32::from(b[25]) << 8) | (u32::from(b[26]) << 16)) + 1;
            let h = (u32::from(b[27]) | (u32::from(b[28]) << 8) | (u32::from(b[29]) << 16)) + 1;
            return Some((w, h));
        }
        return None;
    }

    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let mut i = 2usize;
        while i + 1 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            while i < b.len() && b[i] == 0xFF {
                i += 1;
            }
            if i >= b.len() {
                break;
            }
            let marker = b[i];
            i += 1;
            if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
                continue;
            }
            if i + 2 > b.len() {
                break;
            }
            let seg_len = usize::from(u16::from_be_bytes([b[i], b[i + 1]]));
            if seg_len < 2 || i + seg_len > b.len() {
                break;
            }
            if matches!(
                marker,
                0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
            ) && seg_len >= 7
            {
                let h = u32::from(u16::from_be_bytes([b[i + 3], b[i + 4]]));
                let w = u32::from(u16::from_be_bytes([b[i + 5], b[i + 6]]));
                return (w > 0 && h > 0).then_some((w, h));
            }
            i += seg_len;
        }
    }

    None
}

fn is_landscape_bytes(b: &[u8]) -> bool {
    image_dimensions(b).is_some_and(|(w, h)| w > h)
}

fn is_portrait_or_square_bytes(b: &[u8]) -> bool {
    image_dimensions(b).is_some_and(|(w, h)| w <= h)
}

fn http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c);
    }
    let built = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("ZetLauncher/0.1")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let _ = CLIENT.set(built);
    CLIENT
        .get()
        .ok_or_else(|| "HTTP client initialization failed".to_string())
}

fn encode_uri_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn normalize_for_match(raw: &str) -> String {
    let lower = raw
        .to_lowercase()
        .replace(['\'', '\u{2019}'], "")
        .replace(['\u{2122}', '\u{00ae}', '\u{00a9}'], " ")
        .replace("(tm)", " ")
        .replace("(r)", " ")
        .replace("(c)", " ");
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    if tokens.first().is_some_and(|t| t == "the") && tokens.len() > 1 {
        tokens.remove(0);
    }
    tokens.join(" ")
}

fn strip_edition_suffix(norm: &str) -> &str {
    const SUFFIXES: [&str; 9] = [
        " game of the year edition",
        " goty edition",
        " goty",
        " directors cut",
        " complete edition",
        " definitive edition",
        " ultimate edition",
        " deluxe edition",
        " enhanced edition",
    ];
    for s in SUFFIXES {
        if let Some(base) = norm.strip_suffix(s) {
            if base.len() >= 4 {
                return base;
            }
        }
    }
    norm
}

pub fn titles_match_closely(query: &str, candidate: &str) -> bool {
    let q = normalize_for_match(query);
    let c = normalize_for_match(candidate);
    if q.is_empty() || c.is_empty() {
        return false;
    }
    if q == c || q.replace(' ', "") == c.replace(' ', "") {
        return true;
    }
    let qb = strip_edition_suffix(&q);
    let cb = strip_edition_suffix(&c);
    qb == cb || qb.replace(' ', "") == cb.replace(' ', "")
}

fn strip_trailing_parenthetical(title: &str) -> Option<&str> {
    let trimmed = title.trim();
    if let Some(idx) = trimmed.rfind('(') {
        if trimmed.ends_with(')') && idx > 0 {
            let base = trimmed[..idx].trim();
            if !base.is_empty() {
                return Some(base);
            }
        }
    }
    None
}

async fn fetch_image(
    client: &reqwest::Client,
    url: &str,
) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("{url}: {e}"))?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(format!("{url}: HTTP {status}"));
    }
    if resp.content_length().is_some_and(|n| n > MAX_COVER_BYTES) {
        return Err(format!("{url}: image exceeds 8 MB limit"));
    }

    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("{url}: {e}"))? {
        if (buf.len() + chunk.len()) as u64 > MAX_COVER_BYTES {
            return Err(format!("{url}: image exceeds 8 MB limit"));
        }
        buf.extend_from_slice(&chunk);
    }
    let Some(ext) = detect_image_ext(&buf) else {
        return Err(format!("{url}: response is not a valid JPEG, PNG, or WebP image"));
    };
    Ok(Some((buf, ext)))
}

fn build_store_asset_url(app_id: &str, asset_url_format: &str, filename: &str) -> String {
    let clean_file = filename.trim().trim_start_matches('/');
    if asset_url_format.contains("${FILENAME}") {
        let replaced = asset_url_format.replace("${FILENAME}", clean_file);
        if replaced.starts_with("https://") || replaced.starts_with("http://") {
            return replaced;
        }
        let rel = replaced.trim_start_matches('/');
        if rel.starts_with("store_item_assets/") {
            return format!("https://shared.akamai.steamstatic.com/{rel}");
        }
        return format!("https://shared.akamai.steamstatic.com/store_item_assets/{rel}");
    }
    format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/{clean_file}")
}

struct StoreBrowseAssets {
    portrait_urls: Vec<String>,
    header_url: Option<String>,
}

/// Queries `IStoreBrowseService/GetItems/v1` for hashed store capsule assets (`library_capsule_2x` / `library_capsule`).
async fn fetch_steam_store_browse_assets(
    client: &reqwest::Client,
    app_id: &str,
) -> Option<StoreBrowseAssets> {
    let app_id_num: u64 = app_id.parse().ok()?;
    let input_json = format!(
        r#"{{"ids":[{{"appid":{app_id_num}}}],"context":{{"language":"english","country_code":"US"}},"data_request":{{"include_assets":true}}}}"#
    );
    let api_url = format!(
        "https://api.steampowered.com/IStoreBrowseService/GetItems/v1/?input_json={}",
        encode_uri_component(&input_json)
    );
    let resp = client.get(&api_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: serde_json::Value = resp.json().await.ok()?;
    let item = json
        .get("response")?
        .get("store_items")?
        .as_array()?
        .first()?;
    let assets = item.get("assets")?;
    let fmt = assets
        .get("asset_url_format")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");

    let mut portrait_urls = Vec::new();
    for key in ["library_capsule_2x", "library_capsule"] {
        if let Some(file) = assets
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let url = build_store_asset_url(app_id, fmt, file);
            if !portrait_urls.contains(&url) {
                portrait_urls.push(url);
            }
        }
    }

    let header_url = assets
        .get("header")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|file| build_store_asset_url(app_id, fmt, file));

    Some(StoreBrowseAssets {
        portrait_urls,
        header_url,
    })
}

async fn fetch_steam_appdetails_header_url(
    client: &reqwest::Client,
    app_id: &str,
) -> Option<String> {
    let api_url = format!("https://store.steampowered.com/api/appdetails?appids={app_id}");
    let resp = client.get(&api_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: serde_json::Value = resp.json().await.ok()?;
    let entry = json.get(app_id)?;
    if entry.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    entry
        .get("data")
        .and_then(|d| d.get("header_image"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn fetch_steamgriddb_grids_from_url(
    client: &reqwest::Client,
    grids_url: &str,
    api_key: &str,
) -> Option<FetchedCover> {
    let resp = client.get(grids_url).bearer_auth(api_key).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: serde_json::Value = resp.json().await.ok()?;
    if json.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    let grids = json.get("data").and_then(serde_json::Value::as_array)?;
    for grid in grids.iter().take(4) {
        let Some(img_url) = grid.get("url").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if let Ok(Some((bytes, ext))) = fetch_image(client, img_url).await {
            return Some(FetchedCover {
                bytes,
                ext,
                source_url: img_url.to_string(),
            });
        }
    }
    None
}

async fn fetch_steamgriddb_game_id_for_steam_app(
    client: &reqwest::Client,
    app_id: &str,
    api_key: &str,
) -> Option<u64> {
    let url = format!("https://www.steamgriddb.com/api/v2/games/steam/{app_id}");
    let resp = client.get(&url).bearer_auth(api_key).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: serde_json::Value = resp.json().await.ok()?;
    if json.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    json.get("data")
        .and_then(|d| d.get("id"))
        .and_then(serde_json::Value::as_u64)
}

async fn fetch_steamgriddb_by_steam_appid(
    client: &reqwest::Client,
    app_id: &str,
    title: &str,
    api_key: &str,
) -> Option<FetchedCover> {
    if let Some(sgdb_id) = fetch_steamgriddb_game_id_for_steam_app(client, app_id, api_key).await {
        let grids_url = format!(
            "https://www.steamgriddb.com/api/v2/grids/game/{sgdb_id}?dimensions=600x900"
        );
        if let Some(cover) = fetch_steamgriddb_grids_from_url(client, &grids_url, api_key).await {
            return Some(cover);
        }
    }
    let clean_title = title.trim();
    if !clean_title.is_empty() {
        return fetch_steamgriddb_cover(client, clean_title, api_key).await;
    }
    None
}

pub async fn fetch_steam_cover_online(app_id: &str) -> Result<Option<FetchedCover>, String> {
    let client = http_client()?;
    fetch_steam_cover_with_client(client, app_id, "", "", false).await
}

async fn fetch_steam_cover_with_client(
    client: &reqwest::Client,
    app_id: &str,
    title: &str,
    steamgriddb_api_key: &str,
    portrait_only: bool,
) -> Result<Option<FetchedCover>, String> {
    let app_id = app_id.trim();
    if !valid_steam_app_id(app_id) {
        return Ok(None);
    }

    // When steamgriddb_api_key is configured, prefer SteamGridDB 600x900 first (/games/steam/<appid>, else title autocomplete).
    let sgdb_key = steamgriddb_api_key.trim();
    if !sgdb_key.is_empty() {
        if let Some(cover) =
            fetch_steamgriddb_by_steam_appid(client, app_id, title, sgdb_key).await
        {
            if !portrait_only || is_portrait_or_square_bytes(&cover.bytes) {
                return Ok(Some(cover));
            }
        }
    }

    // 1. Direct library_600x900.jpg across Steam CDNs.
    for url in steam_direct_poster_urls(app_id) {
        if let Ok(Some((bytes, ext))) = fetch_image(client, &url).await {
            if !portrait_only || is_portrait_or_square_bytes(&bytes) {
                return Ok(Some(FetchedCover {
                    bytes,
                    ext,
                    source_url: url,
                }));
            }
        }
    }

    // 2. IStoreBrowseService/GetItems/v1 hashed portrait assets (library_capsule_2x / library_capsule).
    let browse_assets = fetch_steam_store_browse_assets(client, app_id).await;
    if let Some(ref assets) = browse_assets {
        for url in &assets.portrait_urls {
            if let Ok(Some((bytes, ext))) = fetch_image(client, url).await {
                if !portrait_only || is_portrait_or_square_bytes(&bytes) {
                    return Ok(Some(FetchedCover {
                        bytes,
                        ext,
                        source_url: url.clone(),
                    }));
                }
            }
        }
    }

    if portrait_only {
        return Ok(None);
    }

    // 4. Last resort: appdetails data.header_image (then IStoreBrowseService header / direct CDN header.jpg for unlisted AppIDs).
    if let Some(header_url) = fetch_steam_appdetails_header_url(client, app_id).await {
        if let Ok(Some((bytes, ext))) = fetch_image(client, &header_url).await {
            return Ok(Some(FetchedCover {
                bytes,
                ext,
                source_url: header_url,
            }));
        }
    }

    if let Some(header_url) = browse_assets.and_then(|a| a.header_url) {
        if let Ok(Some((bytes, ext))) = fetch_image(client, &header_url).await {
            return Ok(Some(FetchedCover {
                bytes,
                ext,
                source_url: header_url,
            }));
        }
    }

    for url in steam_direct_header_urls(app_id) {
        if let Ok(Some((bytes, ext))) = fetch_image(client, &url).await {
            return Ok(Some(FetchedCover {
                bytes,
                ext,
                source_url: url,
            }));
        }
    }

    Ok(None)
}

async fn steamgriddb_autocomplete_ids(
    client: &reqwest::Client,
    term: &str,
    api_key: &str,
) -> Vec<u64> {
    let url = format!(
        "https://www.steamgriddb.com/api/v2/search/autocomplete/{}",
        encode_uri_component(term)
    );
    let Ok(resp) = client.get(&url).bearer_auth(api_key).send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(json) = resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    if json.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
        return Vec::new();
    }
    let Some(items) = json.get("data").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };

    let mut ordered = Vec::new();
    for item in items {
        let id = item.get("id").and_then(serde_json::Value::as_u64);
        let name = item.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
        if let Some(id) = id {
            if titles_match_closely(term, name) && !ordered.contains(&id) {
                ordered.push(id);
            }
        }
    }
    if let Some(first_id) = items
        .first()
        .and_then(|i| i.get("id"))
        .and_then(serde_json::Value::as_u64)
    {
        if !ordered.contains(&first_id) {
            ordered.push(first_id);
        }
    }
    ordered.truncate(2);
    ordered
}

async fn fetch_steamgriddb_cover(
    client: &reqwest::Client,
    title: &str,
    api_key: &str,
) -> Option<FetchedCover> {
    let mut game_ids = steamgriddb_autocomplete_ids(client, title, api_key).await;
    if game_ids.is_empty() {
        if let Some(stripped) = strip_trailing_parenthetical(title) {
            game_ids = steamgriddb_autocomplete_ids(client, stripped, api_key).await;
        }
    }

    for game_id in game_ids {
        let grids_url = format!(
            "https://www.steamgriddb.com/api/v2/grids/game/{game_id}?dimensions=600x900"
        );
        if let Some(cover) = fetch_steamgriddb_grids_from_url(client, &grids_url, api_key).await {
            return Some(cover);
        }
    }
    None
}

async fn search_steam_store_app_id(client: &reqwest::Client, title: &str) -> Option<String> {
    let search_url = format!(
        "https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US",
        encode_uri_component(title)
    );
    let resp = client.get(&search_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: serde_json::Value = resp.json().await.ok()?;
    let items = json.get("items").and_then(serde_json::Value::as_array)?;

    let q_norm = normalize_for_match(title);
    for item in items.iter().take(8) {
        let name = item.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
        if !q_norm.is_empty() && normalize_for_match(name) == q_norm {
            if let Some(id) = extract_json_app_id(item.get("id")) {
                return Some(id);
            }
        }
    }
    for item in items.iter().take(8) {
        let name = item.get("name").and_then(serde_json::Value::as_str).unwrap_or("");
        if titles_match_closely(title, name) {
            if let Some(id) = extract_json_app_id(item.get("id")) {
                return Some(id);
            }
        }
    }
    None
}

fn extract_json_app_id(val: Option<&serde_json::Value>) -> Option<String> {
    let v = val?;
    if let Some(n) = v.as_u64() {
        let s = n.to_string();
        if valid_steam_app_id(&s) {
            return Some(s);
        }
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if valid_steam_app_id(trimmed) {
            return Some(trimmed.to_string());
        }
    }
    None
}

pub async fn fetch_non_steam_cover_online(
    title: &str,
    steamgriddb_api_key: &str,
) -> Result<Option<FetchedCover>, String> {
    let client = http_client()?;
    fetch_non_steam_cover_with_client(client, title, steamgriddb_api_key, false).await
}

async fn fetch_non_steam_cover_with_client(
    client: &reqwest::Client,
    title: &str,
    steamgriddb_api_key: &str,
    portrait_only: bool,
) -> Result<Option<FetchedCover>, String> {
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return Ok(None);
    }

    let sgdb_key = steamgriddb_api_key.trim();
    if !sgdb_key.is_empty() {
        if let Some(cover) = fetch_steamgriddb_cover(client, clean_title, sgdb_key).await {
            if !portrait_only || is_portrait_or_square_bytes(&cover.bytes) {
                return Ok(Some(cover));
            }
        }
    }

    if let Some(matched_app_id) = search_steam_store_app_id(client, clean_title).await {
        return fetch_steam_cover_with_client(
            client,
            &matched_app_id,
            clean_title,
            steamgriddb_api_key,
            portrait_only,
        )
        .await;
    }

    Ok(None)
}

/// Inspects `<app_data_dir>/covers/{game_id}.{ext}`; returns `(path, is_landscape)`.
fn find_cached_cover(dir: &Path, game_id: &str) -> Option<(PathBuf, bool)> {
    for ext in CACHE_EXTS {
        let candidate = dir.join(format!("{game_id}.{ext}"));
        let Ok(meta) = fs::metadata(&candidate) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_COVER_BYTES {
            let _ = fs::remove_file(&candidate);
            continue;
        }
        let Ok(bytes) = fs::read(&candidate) else {
            let _ = fs::remove_file(&candidate);
            continue;
        };
        if has_image_magic(&bytes) {
            return Some((candidate, is_landscape_bytes(&bytes)));
        }
        let _ = fs::remove_file(&candidate);
    }
    None
}

fn write_cached_cover(dir: &Path, game_id: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    for old_ext in CACHE_EXTS {
        if old_ext != ext {
            let _ = fs::remove_file(dir.join(format!("{game_id}.{old_ext}")));
        }
    }
    let target = dir.join(format!("{game_id}.{ext}"));
    let tmp = dir.join(format!("{game_id}.{ext}.part"));
    fs::write(&tmp, bytes).map_err(|e| format!("Failed writing cover: {e}"))?;
    fs::rename(&tmp, &target).map_err(|e| format!("Failed finalizing cover: {e}"))?;
    Ok(target)
}

/// Ensures an internet-fetched cover is cached in `<app_data_dir>/covers/`.
/// If an existing cached cover is landscape (`width > height`), attempts to upgrade it to a portrait cover.
pub async fn ensure_cover(
    app_data: &Path,
    game_id: &str,
    steam_app_id: Option<&str>,
    title: &str,
    steamgriddb_api_key: &str,
) -> Result<Option<PathBuf>, String> {
    let res = ensure_cover_with_source(
        app_data,
        game_id,
        steam_app_id,
        title,
        steamgriddb_api_key,
    )
    .await?;
    Ok(res.map(|(path, _)| path))
}

/// Same as [`ensure_cover`], also returning the winning source URL (`"cache"` if already cached).
pub async fn ensure_cover_with_source(
    app_data: &Path,
    game_id: &str,
    steam_app_id: Option<&str>,
    title: &str,
    steamgriddb_api_key: &str,
) -> Result<Option<(PathBuf, String)>, String> {
    if !safe_id(game_id) {
        return Err("Invalid game id.".to_string());
    }
    let dir = covers_dir(app_data)?;
    let cached = find_cached_cover(&dir, game_id);
    if let Some((ref existing, false)) = cached {
        return Ok(Some((existing.clone(), "cache".to_string())));
    }

    let portrait_upgrade_only = cached.is_some();
    let client = http_client()?;
    let fetched = if let Some(app_id) = steam_app_id.map(str::trim).filter(|id| valid_steam_app_id(id)) {
        fetch_steam_cover_with_client(
            client,
            app_id,
            title,
            steamgriddb_api_key,
            portrait_upgrade_only,
        )
        .await?
    } else {
        fetch_non_steam_cover_with_client(
            client,
            title,
            steamgriddb_api_key,
            portrait_upgrade_only,
        )
        .await?
    };

    if let Some(cover) = fetched {
        let saved = write_cached_cover(&dir, game_id, cover.ext, &cover.bytes)?;
        return Ok(Some((saved, cover.source_url)));
    }

    if let Some((existing, true)) = cached {
        return Ok(Some((existing, "cache-landscape".to_string())));
    }

    Ok(None)
}

/// Copies a user-chosen local image into the cache and returns the new path.
pub fn set_custom_cover(app_data: &Path, game_id: &str, source: &str) -> Result<PathBuf, String> {
    if !safe_id(game_id) {
        return Err("Invalid game id.".to_string());
    }
    let src = Path::new(source.trim());
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| ALLOWED_EXT.contains(&e.as_str()))
        .ok_or("Cover must be a .png, .jpg, or .webp file.")?;
    let meta = fs::metadata(src).map_err(|e| format!("Cannot read cover file: {e}"))?;
    if !meta.is_file() || meta.len() > MAX_COVER_BYTES {
        return Err("Cover must be a regular file under 8 MB.".to_string());
    }
    let data = fs::read(src).map_err(|e| format!("Cannot read cover file: {e}"))?;
    if !has_image_magic(&data) {
        return Err("File content is not a PNG, JPEG, or WebP image.".to_string());
    }

    let dir = covers_dir(app_data)?;
    for old in ALLOWED_EXT {
        let _ = fs::remove_file(dir.join(format!("custom-{game_id}.{old}")));
    }
    let dest = dir.join(format!("custom-{game_id}.{ext}"));
    fs::write(&dest, data).map_err(|e| format!("Failed writing cover: {e}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_matching_avoids_false_positives() {
        assert!(titles_match_closely("EA SPORTS FC 26", "EA SPORTS FC™ 26"));
        assert!(titles_match_closely(
            "GOD EATER RESURRECTION",
            "GOD EATER RESURRECTION"
        ));
        assert!(titles_match_closely(
            "Death Stranding",
            "DEATH STRANDING DIRECTOR'S CUT"
        ));
        assert!(!titles_match_closely("Arknights", "Arknights: Endfield"));
        assert!(!titles_match_closely("Roblox", "Robocraft"));
        assert!(!titles_match_closely("osu!(lazer)", "osu!"));
        assert!(!titles_match_closely("Alan Wake 2", "Alan Wake"));
    }

    #[test]
    #[ignore]
    fn verify_portrait_steam_covers() {
        let tmp_root = std::env::temp_dir().join(format!(
            "zetlauncher_portrait_verify_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_root);
        fs::create_dir_all(&tmp_root).unwrap();

        let mut sgdb_key = String::new();
        if let Ok(appdata) = std::env::var("APPDATA") {
            let app_dir = Path::new(&appdata).join("com.zetlauncher.desktop");
            let db_path = app_dir.join("zetlauncher.db");
            if let Ok(conn) = rusqlite::Connection::open_with_flags(
                &db_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            ) {
                if let Ok(k) = conn.query_row(
                    "SELECT value FROM settings WHERE key = 'steamgriddb_api_key'",
                    [],
                    |r| r.get::<_, String>(0),
                ) {
                    sgdb_key = k;
                }
            }
        }

        let targets = [
            ("stm-3405690", "3405690", "EA SPORTS FC 26"),
            ("stm-4150720", "4150720", "PUKEY GODDESS SHOT TRICK"),
            ("stm-460870", "460870", "GOD EATER RESURRECTION"),
        ];

        tauri::async_runtime::block_on(async {
            for (game_id, app_id, title) in targets {
                let res = ensure_cover_with_source(
                    &tmp_root,
                    game_id,
                    Some(app_id),
                    title,
                    &sgdb_key,
                )
                .await;
                match res {
                    Ok(Some((path, url))) => {
                        let bytes = fs::read(&path).unwrap_or_default();
                        let dims = image_dimensions(&bytes)
                            .map(|(w, h)| format!("{w}x{h}"))
                            .unwrap_or_else(|| "?x?".to_string());
                        println!(
                            "OK | appid={:<8} | {:<28} | {:<9} | {:>7} B | {}",
                            app_id,
                            title,
                            dims,
                            bytes.len(),
                            url
                        );
                    }
                    Ok(None) => println!("NONE | appid={app_id} | {title}"),
                    Err(e) => println!("ERR | appid={app_id} | {title}: {e}"),
                }
            }
        });

        let _ = fs::remove_dir_all(&tmp_root);
    }
}
