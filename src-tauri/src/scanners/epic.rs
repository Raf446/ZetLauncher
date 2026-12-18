#[cfg(target_os = "windows")]
use super::{decode_text_lossy, read_bytes_readonly};
#[cfg(target_os = "windows")]
use std::fs;
#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
const MAX_ITEM_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct EpicInstalledManifest {
    pub app_name: String,
    pub title: String,
    pub executable: String,
    pub install_dir: String,
}

#[derive(Clone, Debug, Default)]
pub struct EpicScanOutcome {
    pub manifests: Vec<EpicInstalledManifest>,
    pub warnings: Vec<String>,
}

#[cfg(target_os = "windows")]
fn is_safe_epic_app_name(app_name: &str) -> bool {
    !app_name.is_empty()
        && app_name.len() <= 128
        && app_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(target_os = "windows")]
fn resolve_epic_manifests_dir() -> PathBuf {
    if let Ok(prog_data) = std::env::var("PROGRAMDATA") {
        let p = Path::new(&prog_data).join(r"Epic\EpicGamesLauncher\Data\Manifests");
        if p.is_dir() {
            return p;
        }
    }
    PathBuf::from(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests")
}

#[cfg(target_os = "windows")]
pub fn scan_epic() -> EpicScanOutcome {
    let mut outcome = EpicScanOutcome::default();
    let manifests_dir = resolve_epic_manifests_dir();
    if !manifests_dir.is_dir() {
        return outcome;
    }

    let entries = match fs::read_dir(&manifests_dir) {
        Ok(e) => e,
        Err(e) => {
            outcome.warnings.push(format!(
                "Cannot read Epic manifests {}: {e}",
                manifests_dir.display()
            ));
            return outcome;
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("item") {
            continue;
        }

        let bytes = match read_bytes_readonly(&path, MAX_ITEM_BYTES) {
            Ok(b) => b,
            Err(e) => {
                outcome.warnings.push(e);
                continue;
            }
        };

        let raw = decode_text_lossy(&bytes);
        let val: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                outcome.warnings.push(format!(
                    "Malformed Epic manifest {}: {e}",
                    path.display()
                ));
                continue;
            }
        };

        let title = val
            .get("DisplayName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let app_name = val
            .get("AppName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let install_loc = val
            .get("InstallLocation")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let launch_exe = val
            .get("LaunchExecutable")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        if title.is_empty() || !is_safe_epic_app_name(&app_name) {
            continue;
        }
        if launch_exe.contains("..") {
            outcome.warnings.push(format!(
                "Skipped Epic manifest {} due to unsafe LaunchExecutable traversal",
                app_name
            ));
            continue;
        }

        let executable = if !install_loc.is_empty() && !launch_exe.is_empty() {
            Path::new(&install_loc)
                .join(&launch_exe)
                .to_string_lossy()
                .to_string()
        } else {
            format!("com.epicgames.launcher://apps/{app_name}?action=launch&silent=true")
        };

        outcome.manifests.push(EpicInstalledManifest {
            app_name,
            title,
            executable,
            install_dir: install_loc,
        });
    }

    outcome
}

#[cfg(not(target_os = "windows"))]
pub fn scan_epic() -> EpicScanOutcome {
    EpicScanOutcome::default()
}
