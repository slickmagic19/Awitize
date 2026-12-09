// The window owns the music-api sidecar: start it when the port is idle and
// stop it again on exit, like the Electron shell does.

use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

pub fn healthy(base: &str) -> bool {
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(800))
        .build()
    {
        Ok(client) => client,
        Err(_) => return false,
    };
    client
        .get(format!("{}/health", base))
        .send()
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(exe) = std::env::current_exe() else { return out };
    let Some(dir) = exe.parent() else { return out };
    let name = if cfg!(windows) {
        "music-api.exe"
    } else {
        "music-api"
    };
    out.push(dir.join(name));
    for up in ["../../..", "../../../.."] {
        out.push(dir.join(up).join("services/music-api/target/release").join(name));
    }
    out
}

/// Spawns the sidecar unless something already answers on `base`.
pub fn ensure(base: &str) -> Option<Child> {
    if healthy(base) {
        return None;
    }
    let exe = candidates().into_iter().find(|p| p.exists())?;
    let child = Command::new(&exe).spawn().ok()?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        if healthy(base) {
            return Some(child);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Some(child)
}
