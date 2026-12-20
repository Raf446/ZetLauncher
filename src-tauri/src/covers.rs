//! Internet-only cover art fetcher and local cache under `<app_data_dir>/covers/`.
//! Never reads Steam's local `appcache/librarycache`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const MAX_COVER_BYTES: u64 = 8 * 1024 * 1024;
const ALLOWED_EXT: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const CACHE_EXTS: [&str; 3] = ["jpg", "png", "webp"];
pub const MAX_HERO_SLOTS: usize = 4;
const MAX_FALLBACK_GRID_HERO_SLOTS: usize = 2;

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

/// Direct Steam widescreen `library_hero.jpg` URLs (clean unblurred hero art only).
pub fn steam_direct_hero_urls(app_id: &str) -> Vec<String> {
    if !valid_steam_app_id(app_id) {
        return Vec::new();
    }
    vec![
        format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{app_id}/library_hero.jpg"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_hero.jpg"),
        format!("https://steamcdn-a.akamaihd.net/steam/apps/{app_id}/library_hero.jpg"),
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

/// Detects animated WebP via the VP8X animation feature flag (bit 1 of byte 20).
fn is_animated_webp(b: &[u8]) -> bool {
    b.len() >= 21
        && &b[0..4] == b"RIFF"
        && &b[8..12] == b"WEBP"
        && &b[12..16] == b"VP8X"
        && (b[20] & 0x02) != 0
}

fn http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c);
    }
    let built = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .user_agent("ZetLauncher/1.0")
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
    hero_urls: Vec<String>,
    header_url: Option<String>,
}

/// Queries `IStoreBrowseService/GetItems/v1` for hashed store capsule & hero assets.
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

    // Only clean unblurred hero assets (explicitly skipping library_hero_blur).
    let mut hero_urls = Vec::new();
    for key in ["library_hero_2x", "library_hero"] {
        if let Some(file) = assets
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let url = build_store_asset_url(app_id, fmt, file);
            if !hero_urls.contains(&url) {
                hero_urls.push(url);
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
        hero_urls,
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

/// FNV-1a 64-bit byte fingerprint used to avoid caching duplicate widescreen hero images across sources.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn validate_cached_hero_file(candidate: &Path) -> bool {
    let Ok(meta) = fs::metadata(candidate) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_COVER_BYTES {
        let _ = fs::remove_file(candidate);
        return false;
    }
    let Ok(bytes) = fs::read(candidate) else {
        let _ = fs::remove_file(candidate);
        return false;
    };
    if has_image_magic(&bytes) && is_landscape_bytes(&bytes) && !is_animated_webp(&bytes) {
        return true;
    }
    let _ = fs::remove_file(candidate);
    false
}

fn find_legacy_cached_hero(dir: &Path, game_id: &str) -> Option<PathBuf> {
    if !safe_id(game_id) {
        return None;
    }
    for ext in CACHE_EXTS {
        let candidate = dir.join(format!("hero_{game_id}.{ext}"));
        if validate_cached_hero_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn find_indexed_cached_heroes(dir: &Path, game_id: &str) -> Vec<PathBuf> {
    if !safe_id(game_id) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for slot in 0..MAX_HERO_SLOTS {
        for ext in CACHE_EXTS {
            let candidate = dir.join(format!("hero_{game_id}_{slot}.{ext}"));
            if validate_cached_hero_file(&candidate) {
                out.push(candidate);
                break;
            }
        }
    }
    out
}

/// Returns all valid cached widescreen hero paths on disk (`hero_<game_id>_0..3.<ext>`,
/// falling back to legacy single `hero_<game_id>.<ext>` if present).
pub fn find_cached_heroes(dir: &Path, game_id: &str) -> Vec<PathBuf> {
    let indexed = find_indexed_cached_heroes(dir, game_id);
    if !indexed.is_empty() {
        return indexed;
    }
    find_legacy_cached_hero(dir, game_id).into_iter().collect()
}

/// Inspects `<app_data_dir>/covers/` and returns the primary cached hero path if available.
pub fn find_cached_hero(dir: &Path, game_id: &str) -> Option<PathBuf> {
    find_cached_heroes(dir, game_id).into_iter().next()
}

fn write_cached_hero_slot(
    dir: &Path,
    game_id: &str,
    slot: usize,
    ext: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    for old_ext in CACHE_EXTS {
        if old_ext != ext {
            let _ = fs::remove_file(dir.join(format!("hero_{game_id}_{slot}.{old_ext}")));
        }
    }
    let target = dir.join(format!("hero_{game_id}_{slot}.{ext}"));
    let tmp = dir.join(format!("hero_{game_id}_{slot}.{ext}.part"));
    fs::write(&tmp, bytes).map_err(|e| format!("Failed writing hero backdrop: {e}"))?;
    if let Err(e) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed finalizing hero backdrop: {e}"));
    }
    Ok(target)
}

/// Downloads up to `max_count` distinct highest-resolution static landscape images from a SteamGridDB endpoint.
async fn fetch_steamgriddb_widescreen_list_from_url(
    client: &reqwest::Client,
    endpoint_url: &str,
    api_key: &str,
    max_count: usize,
    seen_hashes: &mut Vec<u64>,
    seen_urls: &mut Vec<String>,
) -> Vec<FetchedCover> {
    if max_count == 0 {
        return Vec::new();
    }
    let Ok(resp) = client.get(endpoint_url).bearer_auth(api_key).send().await else {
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
    if items.is_empty() {
        return Vec::new();
    }

    let mut candidates: Vec<(usize, u64, &str)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let Some(img_url) = item
            .get("url")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|u| !u.is_empty())
        else {
            continue;
        };
        if let Some(mime) = item.get("mime").and_then(serde_json::Value::as_str) {
            if !matches!(mime, "image/png" | "image/jpeg" | "image/jpg" | "image/webp") {
                continue;
            }
        }
        let w = item.get("width").and_then(serde_json::Value::as_u64).unwrap_or(1920);
        let h = item.get("height").and_then(serde_json::Value::as_u64).unwrap_or(620);
        if w <= h {
            continue;
        }
        candidates.push((idx, w.saturating_mul(h), img_url));
    }

    // Prefer highest-resolution widescreen static art (e.g. 3840x1240 -> 1920x620, or 920x430 -> 460x215),
    // breaking ties by SteamGridDB's score/rank order.
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut results = Vec::new();
    for (_, _, img_url) in candidates.into_iter().take(12) {
        if results.len() >= max_count {
            break;
        }
        let url_key = img_url.to_ascii_lowercase();
        if seen_urls.contains(&url_key) {
            continue;
        }
        if let Ok(Some((bytes, ext))) = fetch_image(client, img_url).await {
            if is_landscape_bytes(&bytes) && !is_animated_webp(&bytes) {
                let hash = fnv1a_64(&bytes);
                if seen_hashes.contains(&hash) {
                    continue;
                }
                seen_urls.push(url_key);
                seen_hashes.push(hash);
                results.push(FetchedCover {
                    bytes,
                    ext,
                    source_url: img_url.to_string(),
                });
            }
        }
    }
    results
}

async fn resolve_steamgriddb_game_ids(
    client: &reqwest::Client,
    steam_app_id: Option<&str>,
    title: &str,
    api_key: &str,
) -> Vec<u64> {
    let mut ids = Vec::new();
    if let Some(app_id) = steam_app_id.map(str::trim).filter(|id| valid_steam_app_id(id)) {
        if let Some(sgdb_id) = fetch_steamgriddb_game_id_for_steam_app(client, app_id, api_key).await {
            ids.push(sgdb_id);
        }
    }
    let clean_title = title.trim();
    if !clean_title.is_empty() {
        let mut by_title = steamgriddb_autocomplete_ids(client, clean_title, api_key).await;
        if by_title.is_empty() {
            if let Some(stripped) = strip_trailing_parenthetical(clean_title) {
                by_title = steamgriddb_autocomplete_ids(client, stripped, api_key).await;
            }
        }
        for gid in by_title {
            if !ids.contains(&gid) {
                ids.push(gid);
            }
        }
    }
    ids.truncate(3);
    ids
}

async fn fetch_steamgriddb_heroes_for_ids(
    client: &reqwest::Client,
    sgdb_ids: &[u64],
    api_key: &str,
    max_heroes: usize,
    allow_grid_fallback: bool,
    seen_hashes: &mut Vec<u64>,
    seen_urls: &mut Vec<String>,
) -> Vec<FetchedCover> {
    let mut collected = Vec::new();

    // 1. Primary: /api/v2/heroes/game/{id} (up to max_heroes static widescreen 1920x620 / 3840x1240).
    for &gid in sgdb_ids {
        if collected.len() >= max_heroes {
            break;
        }
        let heroes_url = format!(
            "https://www.steamgriddb.com/api/v2/heroes/game/{gid}?types=static"
        );
        let mut batch = fetch_steamgriddb_widescreen_list_from_url(
            client,
            &heroes_url,
            api_key,
            max_heroes - collected.len(),
            seen_hashes,
            seen_urls,
        )
        .await;
        collected.append(&mut batch);
        if !collected.is_empty() {
            // Stick to the matched game entity once heroes are found so sequel/spin-off art never mixes in.
            break;
        }
    }

    // 2. Fallback (only if no widescreen heroes exist): up to 2 landscape grids (920x430, 460x215).
    if collected.is_empty() && allow_grid_fallback {
        let fallback_limit = max_heroes.min(MAX_FALLBACK_GRID_HERO_SLOTS);
        for &gid in sgdb_ids {
            let landscape_grids_url = format!(
                "https://www.steamgriddb.com/api/v2/grids/game/{gid}?dimensions=920x430,460x215&types=static"
            );
            let batch = fetch_steamgriddb_widescreen_list_from_url(
                client,
                &landscape_grids_url,
                api_key,
                fallback_limit,
                seen_hashes,
                seen_urls,
            )
            .await;
            if !batch.is_empty() {
                return batch;
            }
        }
    }

    collected
}

async fn fetch_steam_library_hero(
    client: &reqwest::Client,
    app_id: &str,
) -> Option<FetchedCover> {
    if !valid_steam_app_id(app_id) {
        return None;
    }

    // 1. Direct Steam CDN library_hero.jpg (clean unblurred hero).
    for url in steam_direct_hero_urls(app_id) {
        if let Ok(Some((bytes, ext))) = fetch_image(client, &url).await {
            if image_dimensions(&bytes).is_some_and(|(w, h)| w > h && w >= 600)
                && !is_animated_webp(&bytes)
            {
                return Some(FetchedCover {
                    bytes,
                    ext,
                    source_url: url,
                });
            }
        }
    }

    // 2. Hashed Steam store hero assets (library_hero_2x / library_hero, never library_hero_blur).
    if let Some(assets) = fetch_steam_store_browse_assets(client, app_id).await {
        for url in assets.hero_urls {
            if let Ok(Some((bytes, ext))) = fetch_image(client, &url).await {
                if image_dimensions(&bytes).is_some_and(|(w, h)| w > h && w >= 600)
                    && !is_animated_webp(&bytes)
                {
                    return Some(FetchedCover {
                        bytes,
                        ext,
                        source_url: url,
                    });
                }
            }
        }
    }

    None
}

/// Ensures up to 4 distinct static widescreen hero backdrops are cached in `<app_data_dir>/covers/`
/// (`hero_<game_id>_0.<ext>` .. `hero_<game_id>_3.<ext>`, preserving legacy `hero_<game_id>.<ext>` compatibility).
/// Never touches `600x900` portrait covers (`<game_id>.<ext>`) or user custom covers (`custom_<game_id>.*`).
/// Fails safely when offline so Sync and Console Mode never freeze.
pub async fn ensure_hero_backdrops(
    app_data: &Path,
    game_id: &str,
    steam_app_id: Option<&str>,
    title: &str,
    steamgriddb_api_key: &str,
) -> Result<Vec<PathBuf>, String> {
    if !safe_id(game_id) {
        return Err("Invalid game id.".to_string());
    }
    let dir = covers_dir(app_data)?;
    let indexed = find_indexed_cached_heroes(&dir, game_id);
    if !indexed.is_empty() {
        return Ok(indexed);
    }

    let sgdb_key = steamgriddb_api_key.trim();
    let legacy = find_legacy_cached_hero(&dir, game_id);
    if let Some(ref legacy_path) = legacy {
        if sgdb_key.is_empty() {
            return Ok(vec![legacy_path.clone()]);
        }
    }

    let Ok(client) = http_client() else {
        return Ok(legacy.into_iter().collect());
    };

    let valid_app_id = steam_app_id
        .map(str::trim)
        .filter(|id| valid_steam_app_id(id));

    let mut collected: Vec<FetchedCover> = Vec::new();
    let mut seen_hashes: Vec<u64> = Vec::new();
    let mut seen_urls: Vec<String> = Vec::new();

    // If a legacy single `hero_<game_id>.<ext>` exists on disk, preserve it as slot 0 without re-downloading it.
    if let Some(ref legacy_path) = legacy {
        if let Ok(bytes) = fs::read(legacy_path) {
            if let Some(ext) = detect_image_ext(&bytes) {
                seen_hashes.push(fnv1a_64(&bytes));
                collected.push(FetchedCover {
                    bytes,
                    ext,
                    source_url: "cache-legacy".to_string(),
                });
            }
        }
    }

    // Steam games: include clean Steam CDN library_hero.jpg as the first hero if not already seeded.
    if collected.is_empty() {
        if let Some(app_id) = valid_app_id {
            if let Some(hero) = fetch_steam_library_hero(client, app_id).await {
                seen_hashes.push(fnv1a_64(&hero.bytes));
                seen_urls.push(hero.source_url.to_ascii_lowercase());
                collected.push(hero);
            }
        }
    }

    // Fill remaining slots (up to 4 total) from SteamGridDB when `steamgriddb_api_key` is configured.
    if !sgdb_key.is_empty() && collected.len() < MAX_HERO_SLOTS {
        let sgdb_ids = resolve_steamgriddb_game_ids(client, valid_app_id, title, sgdb_key).await;
        if !sgdb_ids.is_empty() {
            let remaining = MAX_HERO_SLOTS - collected.len();
            let allow_grid_fallback = collected.is_empty();
            let mut extra = fetch_steamgriddb_heroes_for_ids(
                client,
                &sgdb_ids,
                sgdb_key,
                remaining,
                allow_grid_fallback,
                &mut seen_hashes,
                &mut seen_urls,
            )
            .await;
            collected.append(&mut extra);
        }
    }

    if collected.is_empty() {
        return Ok(legacy.into_iter().collect());
    }

    // If legacy existed and we are offline (no extra heroes fetched from SGDB), keep legacy intact without churning disk.
    if legacy.is_some() && collected.len() == 1 && collected[0].source_url == "cache-legacy" {
        return Ok(legacy.into_iter().collect());
    }

    let mut saved_paths = Vec::with_capacity(collected.len());
    for (slot, hero) in collected.into_iter().take(MAX_HERO_SLOTS).enumerate() {
        let saved = write_cached_hero_slot(&dir, game_id, slot, hero.ext, &hero.bytes)?;
        saved_paths.push(saved);
    }

    if let Some(legacy_path) = legacy {
        let _ = fs::remove_file(legacy_path);
    }

    Ok(saved_paths)
}

/// Single-hero convenience wrapper returning the primary widescreen hero path if available.
pub async fn ensure_hero_backdrop(
    app_data: &Path,
    game_id: &str,
    steam_app_id: Option<&str>,
    title: &str,
    steamgriddb_api_key: &str,
) -> Result<Option<PathBuf>, String> {
    Ok(ensure_hero_backdrops(
        app_data,
        game_id,
        steam_app_id,
        title,
        steamgriddb_api_key,
    )
    .await?
    .into_iter()
    .next())
}

/// Returns true if `custom_cover_url` is a remote/data URI or an existing local file on disk.
/// If a user-picked `custom_*` cover file was deleted from disk, returns `false` so auto-sync can self-heal.
pub fn is_valid_existing_custom_cover(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("data:") {
        return true;
    }
    Path::new(trimmed).is_file()
}

/// Removes any user-picked `custom_<game_id>.*` (and legacy `custom-<game_id>.*`) files from `<app_data_dir>/covers/`.
pub fn remove_custom_cover_files(app_data: &Path, game_id: &str) -> Result<(), String> {
    if !safe_id(game_id) {
        return Err("Invalid game id.".to_string());
    }
    let dir = covers_dir(app_data)?;
    for ext in ALLOWED_EXT {
        let _ = fs::remove_file(dir.join(format!("custom_{game_id}.{ext}")));
        let _ = fs::remove_file(dir.join(format!("custom-{game_id}.{ext}")));
    }
    Ok(())
}

/// Copies a user-chosen local image into `<app_data_dir>/covers/custom_<game_id>.<ext>` and returns the new path.
pub fn set_custom_cover(app_data: &Path, game_id: &str, source: &str) -> Result<PathBuf, String> {
    if !safe_id(game_id) {
        return Err("Invalid game id.".to_string());
    }
    let src = Path::new(source.trim());
    let _ = src
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| ALLOWED_EXT.contains(&e.as_str()))
        .ok_or("Cover must be a .png, .jpg, .jpeg, or .webp file.")?;
    let meta = fs::metadata(src).map_err(|e| format!("Cannot read cover file: {e}"))?;
    if !meta.is_file() || meta.len() > MAX_COVER_BYTES {
        return Err("Cover must be a regular file under 8 MB.".to_string());
    }
    let data = fs::read(src).map_err(|e| format!("Cannot read cover file: {e}"))?;
    let Some(real_ext) = detect_image_ext(&data) else {
        return Err("File content is not a valid PNG, JPEG, or WebP image.".to_string());
    };

    remove_custom_cover_files(app_data, game_id)?;
    let dir = covers_dir(app_data)?;
    let dest = dir.join(format!("custom_{game_id}.{real_ext}"));
    let tmp = dir.join(format!("custom_{game_id}.{real_ext}.tmp"));
    fs::write(&tmp, &data).map_err(|e| format!("Failed writing custom cover: {e}"))?;
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed finalizing custom cover: {e}"));
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_cover_uses_custom_prefix_and_cleans_stale_files() {
        let tmp = std::env::temp_dir().join(format!(
            "zetlauncher_custom_cover_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // Minimal 1x1 PNG header + IHDR bytes sufficient for magic check
        let png_src = tmp.join("sample.png");
        let fake_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0,
        ];
        fs::write(&png_src, &fake_png).unwrap();

        let jpg_src = tmp.join("sample.jpg");
        let fake_jpg: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F'];
        fs::write(&jpg_src, &fake_jpg).unwrap();

        let saved_png = set_custom_cover(&tmp, "stm-550", &png_src.to_string_lossy()).unwrap();
        assert_eq!(saved_png.file_name().unwrap().to_str(), Some("custom_stm-550.png"));
        assert!(is_valid_existing_custom_cover(&saved_png.to_string_lossy()));

        // Replacing with JPG must remove stale custom_stm-550.png
        let saved_jpg = set_custom_cover(&tmp, "stm-550", &jpg_src.to_string_lossy()).unwrap();
        assert_eq!(saved_jpg.file_name().unwrap().to_str(), Some("custom_stm-550.jpg"));
        assert!(!saved_png.exists());
        assert!(saved_jpg.exists());

        // Deleting from disk makes is_valid_existing_custom_cover return false so auto-sync can self-heal
        remove_custom_cover_files(&tmp, "stm-550").unwrap();
        assert!(!is_valid_existing_custom_cover(&saved_jpg.to_string_lossy()));

        let _ = fs::remove_dir_all(&tmp);
    }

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
    fn hero_cache_is_isolated_from_portrait_and_custom_covers_and_rejects_animated_webp() {
        let tmp = std::env::temp_dir().join(format!(
            "zetlauncher_hero_cache_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let dir = covers_dir(&tmp).unwrap();

        // 2x1 landscape PNG (w=2, h=1) vs 1x2 portrait PNG (w=1, h=2)
        let portrait_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 1, 0, 0, 0, 2, 8, 6, 0, 0, 0,
        ];
        let hero_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0, 0, 0,
        ];

        let portrait_path = write_cached_cover(&dir, "amd-arknights", "png", &portrait_png).unwrap();
        let src_custom = tmp.join("pick.png");
        fs::write(&src_custom, &portrait_png).unwrap();
        let custom_path = set_custom_cover(&tmp, "amd-arknights", &src_custom.to_string_lossy()).unwrap();

        // Legacy single `hero_<game_id>.<ext>` backward compatibility
        let legacy_hero = dir.join("hero_amd-arknights.png");
        fs::write(&legacy_hero, &hero_png).unwrap();
        assert_eq!(find_cached_heroes(&dir, "amd-arknights"), vec![legacy_hero.clone()]);

        // Multi-hero indexed slots `hero_<game_id>_0..3.<ext>`
        let _ = fs::remove_file(&legacy_hero);
        let hero_0 = write_cached_hero_slot(&dir, "amd-arknights", 0, "png", &hero_png).unwrap();
        let hero_1 = write_cached_hero_slot(&dir, "amd-arknights", 1, "png", &hero_png).unwrap();
        assert_eq!(hero_0.file_name().unwrap().to_str(), Some("hero_amd-arknights_0.png"));
        assert_eq!(hero_1.file_name().unwrap().to_str(), Some("hero_amd-arknights_1.png"));
        assert!(portrait_path.exists());
        assert!(custom_path.exists());
        assert_eq!(
            find_cached_heroes(&dir, "amd-arknights"),
            vec![hero_0.clone(), hero_1.clone()]
        );
        assert_eq!(find_cached_hero(&dir, "amd-arknights"), Some(hero_0.clone()));

        // Animated VP8X WebP (flag 0x02 at byte 20) must be rejected
        let anim_webp: Vec<u8> = vec![
            b'R', b'I', b'F', b'F', 24, 0, 0, 0, b'W', b'E', b'B', b'P',
            b'V', b'P', b'8', b'X', 10, 0, 0, 0, 0x02, 0, 0, 0, 1, 0, 0, 0, 0, 0,
        ];
        assert!(is_animated_webp(&anim_webp));

        // ensure_hero_backdrops skips network when indexed hero_<game_id>_* files already exist on disk
        let cached = tauri::async_runtime::block_on(ensure_hero_backdrops(
            &tmp,
            "amd-arknights",
            None,
            "Arknights",
            "",
        ))
        .unwrap();
        assert_eq!(cached, vec![hero_0, hero_1]);

        let _ = fs::remove_dir_all(&tmp);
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
