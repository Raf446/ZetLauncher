//! Safe game launching. No shell is ever involved: every spawn uses
//! `std::process::Command` with discrete arguments.

use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct LaunchRow {
    pub id: String,
    pub title: String,
    pub platform: String,
    pub executable: String,
    pub launch_args: String,
    pub install_dir: String,
    pub steam_app_id: Option<String>,
}

/// What the tracker needs to recognize the running game.
pub struct LaunchOutcome {
    pub pid: Option<u32>,
    pub exe_path: Option<PathBuf>,
    pub watch_dir: Option<PathBuf>,
}

pub fn load_launch_row(conn: &Connection, id: &str) -> Result<LaunchRow, String> {
    conn.query_row(
        "SELECT id, title, platform, executable, launch_args, install_dir, steam_app_id
         FROM games WHERE id = ?1",
        params![id],
        |r| {
            Ok(LaunchRow {
                id: r.get(0)?,
                title: r.get(1)?,
                platform: r.get(2)?,
                executable: r.get(3)?,
                launch_args: r.get(4)?,
                install_dir: r.get(5)?,
                steam_app_id: r.get(6)?,
            })
        },
    )
    .map_err(|e| format!("Game {id} not found in library: {e}"))
}

/// Splits launch arguments into discrete argv entries. Supports double and single quotes;
/// never passes through a shell.
pub fn split_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    for ch in raw.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                has_token = true;
            }
            None if ch.is_whitespace() => {
                if has_token || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            None => cur.push(ch),
        }
    }
    if has_token || !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn valid_steam_app_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 12 && id.bytes().all(|b| b.is_ascii_digit())
}

fn valid_epic_app_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Hands a validated store URI to the OS protocol handler without a shell.
fn open_with_os_handler(uri: &str) -> Result<(), String> {
    if !(uri.starts_with("steam://rungameid/")
        || uri.starts_with("com.epicgames.launcher://apps/"))
    {
        return Err("Refusing to open unrecognized URI scheme.".to_string());
    }
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(uri);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to hand URI to OS handler: {e}"))
}

fn resolve_exe(exe: &str, install_dir: &str) -> Option<PathBuf> {
    let trimmed = exe.trim();
    if trimmed.is_empty() || trimmed.contains("://") {
        return None;
    }
    let direct = PathBuf::from(trimmed);
    if direct.is_absolute() {
        return direct.is_file().then_some(direct);
    }
    if install_dir.trim().is_empty() || trimmed.split(['/', '\\']).any(|s| s == "..") {
        return None;
    }
    let joined = Path::new(install_dir).join(trimmed);
    joined.is_file().then_some(joined)
}

fn spawn_executable(exe: &Path, args: &str) -> Result<u32, String> {
    if !exe.is_file() {
        return Err(format!("Executable not found on disk: {}", exe.display()));
    }
    let mut cmd = Command::new(exe);
    if let Some(dir) = exe.parent().filter(|p| p.is_dir()) {
        cmd.current_dir(dir);
    }
    cmd.args(split_args(args));
    cmd.spawn()
        .map(|c| c.id())
        .map_err(|e| format!("Failed launching {}: {e}", exe.display()))
}

pub fn launch(row: &LaunchRow) -> Result<LaunchOutcome, String> {
    let install_dir = Some(PathBuf::from(row.install_dir.trim()))
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir());

    match row.platform.trim() {
        "steam" | "STM" => {
            let app_id = row
                .steam_app_id
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| row.id.strip_prefix("stm-").map(str::to_string))
                .unwrap_or_default();
            if !valid_steam_app_id(&app_id) {
                return Err("Invalid Steam AppID.".to_string());
            }
            open_with_os_handler(&format!("steam://rungameid/{app_id}"))?;
            Ok(LaunchOutcome { pid: None, exe_path: None, watch_dir: install_dir })
        }
        "epic" | "EPC" => {
            let app_name = row.id.strip_prefix("epc-").unwrap_or(&row.id);
            let direct = resolve_exe(&row.executable, &row.install_dir);
            if valid_epic_app_name(app_name) {
                let uri = format!(
                    "com.epicgames.launcher://apps/{app_name}?action=launch&silent=true"
                );
                match open_with_os_handler(&uri) {
                    Ok(()) => {
                        return Ok(LaunchOutcome {
                            pid: None,
                            exe_path: direct,
                            watch_dir: install_dir,
                        })
                    }
                    Err(e) if direct.is_none() => return Err(e),
                    Err(_) => {}
                }
            }
            let exe = direct.ok_or("Epic launch failed and no valid executable path is set.")?;
            let pid = spawn_executable(&exe, &row.launch_args)?;
            Ok(LaunchOutcome { pid: Some(pid), exe_path: Some(exe), watch_dir: install_dir })
        }
        _ => {
            let exe = resolve_exe(&row.executable, &row.install_dir)
                .ok_or_else(|| format!("Executable not found on disk: {}", row.executable))?;
            let pid = spawn_executable(&exe, &row.launch_args)?;
            Ok(LaunchOutcome { pid: Some(pid), exe_path: Some(exe), watch_dir: install_dir })
        }
    }
}

/// Opens a validated directory in the OS file manager (no shell).
pub fn open_dir(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("Directory does not exist on disk: {}", dir.display()));
    }
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(dir);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open directory: {e}"))
}

#[cfg(test)]
mod tests {
    use super::split_args;

    #[test]
    fn splits_quotes() {
        assert_eq!(
            split_args(r#"-windowed "C:\my dir\a.cfg" --x=1"#),
            vec!["-windowed", r"C:\my dir\a.cfg", "--x=1"]
        );
        assert!(split_args("   ").is_empty());
    }
}
