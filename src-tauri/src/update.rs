//! Update check against the GitHub Releases API, via curl.
//!
//! `check()` hits `/releases/latest`, compares semver, and picks the native
//! package for the current OS when the release ships one. `apply()` downloads
//! the asset to the temp dir with `fasttr://update-dl` progress events, opens
//! it with the OS handler, and the caller exits the app. Without an asset the
//! release page opens instead.
use serde::Serialize;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
pub const REPO: &str = "ysfemreAlbyrk/fasttr";
#[derive(Serialize, Clone)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub url: String,
    pub has_update: bool,
    pub asset_url: Option<String>,
    pub asset_name: Option<String>,
    pub notes: String,
    pub error: Option<String>,
}
fn empty_info(err: Option<String>) -> UpdateInfo {
    UpdateInfo {
        current: env!("CARGO_PKG_VERSION").to_string(),
        latest: String::new(),
        url: String::new(),
        has_update: false,
        asset_url: None,
        asset_name: None,
        notes: String::new(),
        error: err,
    }
}
/// Parse "v1.2.3" / "1.2.3-beta" into a comparable tuple.
fn semver(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches(['v', 'V']);
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.trim().parse::<u64>().ok());
    Some((
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
        parts.next().flatten().unwrap_or(0),
    ))
}
pub fn check() -> UpdateInfo {
    let api = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let out = crate::platform::quiet(
        Command::new(crate::platform::curl_cmd())
            .args(["-s", "-H", "Accept: application/vnd.github+json", &api]),
    )
    .output();
    let Ok(out) = out else {
        return empty_info(Some("ağ hatası".to_string()));
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return empty_info(Some("yanıt çözülemedi".to_string()));
    };
    let Some(tag) = json.get("tag_name").and_then(|t| t.as_str()) else {
        let msg = json.get("message").and_then(|m| m.as_str()).unwrap_or("");
        if msg == "Not Found" {
            // 404 on /releases/latest = the repo simply has no releases yet —
            // that's "up to date", not an error.
            let mut info = empty_info(None);
            info.latest = info.current.clone();
            return info;
        }
        return empty_info(Some(if msg.is_empty() {
            "sürüm bulunamadı".to_string()
        } else {
            msg.to_string()
        }));
    };
    let mut info = empty_info(None);
    info.latest = tag.to_string();
    info.url = json
        .get("html_url")
        .and_then(|u| u.as_str())
        .unwrap_or_default()
        .to_string();
    info.notes = json
        .get("body")
        .and_then(|b| b.as_str())
        .map(|b| b.chars().take(600).collect())
        .unwrap_or_default();
    // Pick the native package for the current OS when the release ships one.
    if let Some(assets) = json.get("assets").and_then(|a| a.as_array()) {
        let mut pick: Option<(String, String)> = None;
        for a in assets {
            let name = a
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or_default()
                .to_string();
            let dl = a
                .get("browser_download_url")
                .and_then(|u| u.as_str())
                .unwrap_or_default()
                .to_string();
            let low = name.to_lowercase();
            let matches_platform = if cfg!(target_os = "macos") {
                low.ends_with(".dmg")
            } else if cfg!(windows) {
                low.contains("setup")
                    || low.contains("nsis")
                    || low.ends_with(".msi")
                    || low.ends_with(".exe")
            } else {
                low.ends_with(".appimage") || low.ends_with(".deb") || low.ends_with(".rpm")
            };
            if matches_platform && dl.starts_with("https://") {
                pick = Some((dl, name));
                break;
            }
        }
        if let Some((dl, name)) = pick {
            info.asset_url = Some(dl);
            info.asset_name = Some(name);
        }
    }
    match (semver(tag), semver(&info.current)) {
        (Some(l), Some(c)) => info.has_update = l > c,
        _ => info.has_update = false,
    }
    info
}
/// Open an external URL in the default browser (https only, github domain).
pub fn open_url(url: &str) {
    if !url.starts_with("https://github.com/") && !url.starts_with("https://huggingface.co/") {
        return;
    }
    crate::platform::open_url(url);
}
fn emit_dl(app: &tauri::AppHandle, v: serde_json::Value) {
    use tauri::Emitter;
    let _ = app.emit("fasttr://update-dl", v);
}
/// Download the installer asset to %TEMP%, launch it, and signal the caller
/// to exit. Progress rides on `fasttr://update-dl`.
pub fn apply(app: tauri::AppHandle, url: String, name: String) -> Result<(), String> {
    if !url.starts_with("https://github.com/") && !url.contains("objects.githubusercontent.com") {
        return Err("geçersiz indirme adresi".to_string());
    }
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dest: PathBuf = std::env::temp_dir().join(format!("fasttr-update-{safe}"));
    std::thread::spawn(move || {
        let fail = |msg: String| {
            eprintln!("[update] {msg}");
            emit_dl(
                &app,
                serde_json::json!({"done": true, "ok": false, "error": msg}),
            );
        };
        emit_dl(
            &app,
            serde_json::json!({"done": false, "downloaded": 0, "total": 0}),
        );
        let child = crate::platform::quiet(
            Command::new(crate::platform::curl_cmd())
                .args(["-sL", "--fail", "-o"])
                .arg(&dest)
                .arg(&url),
        )
        .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return fail(format!("indirme başlatılamadı: {e}")),
        };
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let _ = fs::remove_file(&dest);
                        return fail("indirme hatası".to_string());
                    }
                    break;
                }
                Ok(None) => {
                    let got = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                    emit_dl(
                        &app,
                        serde_json::json!({"done": false, "downloaded": got, "total": 0}),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                Err(e) => return fail(format!("indirme izlenemedi: {e}")),
            }
        }
        emit_dl(&app, serde_json::json!({"done": true, "ok": true}));
        // Open the downloaded package with the OS handler; the app exits a
        // moment later. On macOS this mounts the DMG for the drag-install.
        #[cfg(windows)]
        let _ = crate::platform::quiet(
            Command::new("cmd").args(["/c", "start", ""]).arg(&dest),
        )
        .spawn();
        #[cfg(target_os = "macos")]
        let _ = Command::new("open").arg(&dest).spawn();
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = Command::new("xdg-open").arg(&dest).spawn();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        app.exit(0);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::semver;

    #[test]
    fn semver_accepts_v_prefix_and_prerelease() {
        assert_eq!(semver("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(semver("1.2.3-beta"), Some((1, 2, 3)));
        assert!(semver("not-a-version").is_none());
    }
}
