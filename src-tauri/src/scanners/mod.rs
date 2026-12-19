pub mod amd;
pub mod epic;
pub mod steam;

use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

pub const DEFAULT_BLACKLIST_EXES: &[&str] = &[
    "onenote.exe",
    "excel.exe",
    "winword.exe",
    "powerpnt.exe",
    "outlook.exe",
    "msaccess.exe",
    "spotify.exe",
    "vlc.exe",
    "wmplayer.exe",
    "code.exe",
    "obs64.exe",
    "brave.exe",
    "chrome.exe",
    "wallpaper32.exe",
    "wallpaper64.exe",
    "discord.exe",
    "msedge.exe",
    "firefox.exe",
    "steamwebhelper.exe",
    "epicgameslauncher.exe",
    "radeonsoftware.exe",
    "explorer.exe",
];

// Opens a file strictly read-only with a hard byte cap, closing the handle before parsing.
pub fn read_bytes_readonly(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(false)
        .create(false)
        .open(path)
        .map_err(|e| format!("Cannot open {} read-only: {e}", path.display()))?;

    if let Ok(meta) = file.metadata() {
        if !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        if meta.len() > max_bytes {
            return Err(format!(
                "{} exceeds read limit ({} > {} bytes)",
                path.display(),
                meta.len(),
                max_bytes
            ));
        }
    }

    let mut buf = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading {}: {e}", path.display()))?;

    if (buf.len() as u64) > max_bytes {
        return Err(format!("{} exceeded {} byte limit", path.display(), max_bytes));
    }
    Ok(buf)
}

pub fn decode_text_lossy(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16_words: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16_words);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let u16_words: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16_words);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

// Normalizes titles for duplicate detection: lowercase, strip trademark marks, punctuation, whitespace, and leading "ea sports".
pub fn normalize_game_title(raw: &str) -> String {
    let mut cleaned = raw
        .to_lowercase()
        .replace(['\u{2122}', '\u{00ae}', '\u{00a9}'], " ")
        .replace("(tm)", " ")
        .replace("(r)", " ")
        .replace("(c)", " ");

    cleaned = cleaned
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c.is_alphanumeric() { c } else { ' ' })
        .collect();

    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    let stripped: &[&str] = if tokens.len() > 2 && tokens[0] == "ea" && tokens[1] == "sports" {
        &tokens[2..]
    } else if tokens.len() > 1 && tokens[0] == "easports" {
        &tokens[1..]
    } else {
        &tokens[..]
    };

    stripped.concat()
}

pub fn normalize_exe_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    trimmed.replace('/', "\\").to_lowercase()
}

pub fn exe_basename(raw: &str) -> String {
    let norm = normalize_exe_path(raw);
    norm.rsplit('\\')
        .next()
        .unwrap_or("")
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string()
}

/// Title keywords for non-game apps, used when the exe path is empty or unresolvable.
pub fn is_non_game_title(title: &str) -> bool {
    let t = normalize_game_title(title);
    if t.is_empty() {
        return false;
    }
    t == "vlc"
        || t == "vlcmediaplayer"
        || [
            "onenote",
            "spotify",
            "windowsmediaplayer",
            "wallpaperengine",
            "microsoftexcel",
            "microsoftword",
            "microsoftpowerpoint",
        ]
        .iter()
        .any(|k| t.contains(k))
}

pub fn matches_blacklist(exe_path: &str, title: &str, blacklist_patterns: &[String]) -> bool {
    let unresolved = {
        let p = exe_path.trim().trim_matches('"');
        p.is_empty() || !Path::new(p).exists()
    };
    if unresolved && is_non_game_title(title) {
        return true;
    }
    let norm_path = normalize_exe_path(exe_path);
    let base = exe_basename(exe_path);
    let norm_title = normalize_game_title(title);

    for pat in blacklist_patterns {
        let p = pat.trim().to_lowercase();
        if p.is_empty() {
            continue;
        }
        let p_norm_path = p.replace('/', "\\");
        if (!base.is_empty() && base == p_norm_path)
            || (!norm_path.is_empty() && norm_path.ends_with(&format!("\\{p_norm_path}")))
            || (!norm_path.is_empty() && norm_path == p_norm_path)
        {
            return true;
        }
        let p_title = normalize_game_title(&p);
        if !p_title.is_empty() && !p.ends_with(".exe") && norm_title == p_title {
            return true;
        }
    }
    false
}

pub fn default_palette_and_motif(platform: &str, seed: usize) -> ([String; 3], String) {
    let palette = match platform {
        "epic" | "EPC" => ["#1b1a18".into(), "#2d2b26".into(), "#b8b8b2".into()],
        "non_steam" | "EXT" => ["#1d1615".into(), "#322320".into(), "#b86b5e".into()],
        _ => ["#161b20".into(), "#24303c".into(), "#6c8ea8".into()],
    };
    let motifs = ["topo", "arch", "strata", "horizon", "radial", "monolith"];
    (palette, motifs[seed % motifs.len()].to_string())
}
