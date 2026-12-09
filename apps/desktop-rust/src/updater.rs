// Self-update: GitHub release check, download and two-step file replacement.
//
// Ported from the Electron build's electron/updater.js. Applying an update is
// two steps because a running exe cannot be overwritten on Windows:
//   1. download the new portable exe, spawn it, write a marker, quit;
//   2. on the next boot the old process is gone, so the marker is applied —
//      the downloaded exe replaces the original in place.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const REPO: &str = "slickmagic19/Awitize";
const MARKER: &str = "awitize-replace.json";
const MARKER_MAX_AGE: u64 = 30 * 60 * 1000;
const MIN_UPDATE_BYTES: u64 = 1_000_000;

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Clone, Debug, Default)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub url: String,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateInfo {
    pub update: bool,
    pub version: String,
    pub notes: String,
    pub asset: Option<Asset>,
    pub replace_target: Option<PathBuf>,
}

fn cmp_versions(a: &str, b: &str) -> i32 {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split('.')
            .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let x = *a.get(i).unwrap_or(&0);
        let y = *b.get(i).unwrap_or(&0);
        if x != y {
            return if x > y { 1 } else { -1 };
        }
    }
    0
}

/// Only ever replace the portable exe we shipped — never an arbitrary path.
fn acceptable_exe(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase();
    name.starts_with("awitize") && name.ends_with(".exe")
}

pub fn original_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if acceptable_exe(&exe) {
        Some(exe)
    } else {
        None
    }
}

pub fn check(force: bool) -> Result<UpdateInfo, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(9))
        .user_agent("awitize-updater")
        .build()
        .map_err(|e| e.to_string())?;
    let _ = force;
    let res = client
        .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .header("accept", "application/vnd.github+json")
        .send()
        .map_err(|e| e.to_string())?;
    if res.status().as_u16() == 404 {
        return Ok(UpdateInfo::default());
    }
    if !res.status().is_success() {
        return Err(format!("update check failed (HTTP {})", res.status().as_u16()));
    }
    let json: serde_json::Value = res.json().map_err(|e| e.to_string())?;
    let version = json["tag_name"]
        .as_str()
        .or_else(|| json["name"].as_str())
        .unwrap_or_default()
        .trim_start_matches('v')
        .to_string();
    let asset = json["assets"].as_array().and_then(|assets| {
        assets.iter().find_map(|a| {
            let name = a["name"].as_str().unwrap_or_default();
            let lower = name.to_lowercase();
            let ours = lower.starts_with("awitize")
                && (lower.ends_with("-win.exe") || lower.ends_with("-win.zip"));
            ours.then(|| Asset {
                name: name.to_string(),
                size: a["size"].as_u64().unwrap_or(0),
                url: a["browser_download_url"].as_str().unwrap_or_default().to_string(),
            })
        })
    });
    let update = !version.is_empty()
        && asset.is_some()
        && cmp_versions(&version, current_version()) > 0;
    Ok(UpdateInfo {
        update,
        version,
        notes: json["body"].as_str().unwrap_or_default().chars().take(2000).collect(),
        asset,
        replace_target: original_exe(),
    })
}

/// Streams the asset to the temp dir under its release name, reporting bytes.
pub fn download(info: &UpdateInfo, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let asset = info.asset.clone().ok_or_else(|| "no update available".to_string())?;
    let dest = std::env::temp_dir().join(&asset.name);
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .user_agent("awitize-updater")
        .build()
        .map_err(|e| e.to_string())?;
    let mut res = client.get(&asset.url).send().map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("download failed (HTTP {})", res.status().as_u16()));
    }
    let total = res.content_length().unwrap_or(asset.size);
    let mut file = fs::File::create(&dest).map_err(|e| e.to_string())?;
    let mut received = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut res, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| e.to_string())?;
        received += n as u64;
        progress(received, total);
    }
    drop(file);
    if received < MIN_UPDATE_BYTES {
        let _ = fs::remove_file(&dest);
        return Err("downloaded update looks truncated".to_string());
    }
    Ok(dest)
}

fn marker_path() -> PathBuf {
    std::env::temp_dir().join(MARKER)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn acceptable_source(path: &Path) -> bool {
    acceptable_exe(path)
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| {
                let lower = n.to_lowercase();
                lower.starts_with("awitize") && lower.ends_with("-win.zip")
            })
            .unwrap_or(false)
}

pub fn write_marker(source: &Path, target: &Path) -> Result<(), String> {
    if !acceptable_source(source) || !acceptable_exe(target) {
        return Err("update paths failed validation".to_string());
    }
    let body = serde_json::json!({
        "source": source.to_string_lossy(),
        "target": target.to_string_lossy(),
        "at": now_ms(),
    });
    fs::write(marker_path(), body.to_string()).map_err(|e| e.to_string())
}

pub fn read_marker() -> Option<(PathBuf, PathBuf)> {
    let raw = fs::read_to_string(marker_path()).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let at = json["at"].as_u64().unwrap_or(0);
    if now_ms().saturating_sub(at) > MARKER_MAX_AGE {
        return None;
    }
    let source = PathBuf::from(json["source"].as_str()?);
    let target = PathBuf::from(json["target"].as_str()?);
    if !acceptable_source(&source) || !acceptable_exe(&target) {
        return None;
    }
    Some((source, target))
}

pub fn clear_marker() {
    let _ = fs::remove_file(marker_path());
}

fn copy_with_retry(source: &Path, target: &Path) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..12 {
        match fs::copy(source, target) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last = e.to_string();
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    Err(last)
}

fn sidecar_name() -> &'static str {
    if cfg!(windows) {
        "music-api.exe"
    } else {
        "music-api"
    }
}

/// Unpacks awitize.exe and music-api.exe from the release zip, then swaps both
/// in. The sidecar ships beside the app, so an update must carry both or the
/// two halves drift apart.
fn apply_zip(zip_path: &Path, exe: &Path) -> Result<bool, String> {
    let file = fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let Some(dir) = exe.parent() else { return Err("update target has no directory".to_string()) };
    let staging = std::env::temp_dir().join("awitize-update-staging");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let wanted = ["awitize.exe", sidecar_name()];
    let mut unpacked = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let entry_name = entry.name().map_err(|e| e.to_string())?.to_string();
        let name = entry_name.rsplit('/').next().unwrap_or_default().to_lowercase();
        let Some(hit) = wanted.iter().find(|w| **w == name) else { continue };
        let dest = staging.join(hit);
        let mut out = fs::File::create(&dest).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        unpacked.push(dest);
    }
    if unpacked.is_empty() {
        return Err("update package did not contain the app".to_string());
    }
    for staged in unpacked {
        let name = staged.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let target = if name.eq_ignore_ascii_case(sidecar_name()) { dir.join(sidecar_name()) } else { exe.to_path_buf() };
        copy_with_retry(&staged, &target)?;
    }
    let _ = fs::remove_dir_all(&staging);
    Ok(true)
}

/// Runs at boot: the previous process has exited, so the swap can land.
pub fn apply_pending() -> Option<Result<bool, String>> {
    let (source, target) = read_marker()?;
    let result = (|| -> Result<bool, String> {
        if source == target {
            return Ok(false);
        }
        let size = fs::metadata(&source).map_err(|e| e.to_string())?.len();
        if size < MIN_UPDATE_BYTES {
            return Err("downloaded update looks truncated".to_string());
        }
        if source.extension().map(|e| e.eq_ignore_ascii_case("zip")).unwrap_or(false) {
            return apply_zip(&source, &target);
        }
        copy_with_retry(&source, &target).map(|_| true)
    })();
    clear_marker();
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order_is_semantic() {
        assert_eq!(cmp_versions("0.5.0", "0.4.9"), 1);
        assert_eq!(cmp_versions("v1.0.0", "1.0.0"), 0);
        assert_eq!(cmp_versions("0.4.0", "0.4.1"), -1);
        assert_eq!(cmp_versions("2.0", "1.9.9"), 1);
    }

    #[test]
    fn update_packages_are_recognised() {
        assert!(acceptable_source(Path::new("C:/t/Awitize-0.6.0-win.zip")));
        assert!(acceptable_source(Path::new("C:/t/Awitize-0.6.0-win.exe")));
        assert!(!acceptable_source(Path::new("C:/t/notes.zip")));
    }

    #[test]
    fn only_our_exe_may_be_replaced() {
        assert!(acceptable_exe(Path::new("C:/x/Awitize-0.5.0-win.exe")));
        assert!(acceptable_exe(Path::new("C:/x/awitize.exe")));
        assert!(!acceptable_exe(Path::new("C:/x/setup.exe")));
        assert!(!acceptable_exe(Path::new("C:/x/Awitize-0.5.0-win.exe.bak")));
    }
}
