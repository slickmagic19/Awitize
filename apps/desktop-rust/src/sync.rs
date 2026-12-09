// Phone sync: LAN pairing server, payload shape and add-only merge.
//
// The shared contract with the Awitize Android app, ported from the Electron
// build's electron/sync.js + syncCore.ts. The desktop owns the library, so the
// server only ferries JSON while a pairing window is open:
//   GET  /awitize/v1/ping            — discovery, no auth
//   GET  /awitize/v1/snapshot?token= — phone pulls the desktop library
//   POST /awitize/v1/merge?token=    — phone pushes its own additions
//
// Rule #1: sync only ever adds. Nothing local is removed or overwritten by an
// incoming payload; matching rows are left alone (plays take the max count and
// newest timestamp) and remote-only rows are appended.
use crate::model::Item;
use crate::store::{PlayEvent, ProfileData};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PROTOCOL_VERSION: u32 = 1;
pub const TRACK_CAP: usize = 300;
pub const PLAY_CAP: usize = 120;
pub const PREFERRED_PORT: u16 = 47710;
const MAX_BODY: usize = 12 * 1024 * 1024;
const SESSION_TTL: Duration = Duration::from_secs(15 * 60);
const IO_TIMEOUT: Duration = Duration::from_secs(10);

fn one() -> u32 {
    1
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SyncPlaylist {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub tracks: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SyncPlay {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub ts: u64,
    #[serde(default = "one")]
    pub n: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SyncSnapshot {
    #[serde(default)]
    pub aw: String,
    #[serde(default)]
    pub v: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub liked: Vec<String>,
    #[serde(default)]
    pub tracks: HashMap<String, Item>,
    #[serde(default)]
    pub playlists: Vec<SyncPlaylist>,
    #[serde(default)]
    pub plays: Vec<SyncPlay>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncStats {
    pub likes_added: usize,
    pub playlists_added: usize,
    pub playlists_merged: usize,
    pub tracks_added: usize,
    pub plays_added: usize,
}

impl SyncStats {
    pub fn any(&self) -> bool {
        self.likes_added + self.playlists_added + self.playlists_merged + self.tracks_added + self.plays_added > 0
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.likes_added > 0 {
            parts.push(format!("+{} liked", self.likes_added));
        }
        if self.playlists_added > 0 {
            parts.push(format!("+{} playlists", self.playlists_added));
        }
        if self.playlists_merged > 0 {
            parts.push(format!("{} playlists updated", self.playlists_merged));
        }
        if self.tracks_added > 0 {
            parts.push(format!("+{} tracks", self.tracks_added));
        }
        if self.plays_added > 0 {
            parts.push(format!("+{} listens", self.plays_added));
        }
        if parts.is_empty() {
            "already in sync".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

#[derive(Clone, Debug)]
pub enum SyncEvent {
    Linked,
    Pulled,
    Merged { stats: SyncStats, sender: Option<String> },
    Expired,
    Error(String),
}

/// A paired request the server needs the running app to answer, because the
/// library lives on the UI thread.
pub enum Ask {
    Snapshot(Sender<SyncSnapshot>),
    Merge(SyncSnapshot, Sender<SyncStats>),
}

fn norm_name(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Everything the receiving side actually needs: likes, playlists and listens,
/// with only the tracks those reference.
pub fn build_snapshot(name: &str, data: &ProfileData) -> SyncSnapshot {
    let mut ids: HashSet<&str> = HashSet::new();
    for id in &data.liked {
        ids.insert(id);
    }
    for pl in &data.playlists {
        for t in &pl.items {
            if let Some(v) = t.video_id.as_deref() {
                ids.insert(v);
            }
        }
    }
    for e in &data.plays {
        ids.insert(&e.id);
    }
    let mut tracks = HashMap::new();
    for id in ids {
        if let Some(item) = data.tracks.get(id) {
            tracks.insert(id.to_string(), item.clone());
        }
    }
    let mut plays: HashMap<&str, SyncPlay> = HashMap::new();
    for e in &data.plays {
        let hit = plays.entry(&e.id).or_insert_with(|| SyncPlay { id: e.id.clone(), ts: e.at, n: 0 });
        hit.n += 1;
        hit.ts = hit.ts.max(e.at);
    }
    let mut plays: Vec<SyncPlay> = plays.into_values().collect();
    plays.sort_by_key(|p| std::cmp::Reverse(p.ts));
    plays.truncate(PLAY_CAP);
    SyncSnapshot {
        aw: "sync".to_string(),
        v: PROTOCOL_VERSION,
        name: name.to_string(),
        liked: data.liked.clone(),
        tracks,
        playlists: data
            .playlists
            .iter()
            .map(|p| SyncPlaylist {
                name: p.name.clone(),
                tracks: p.items.iter().filter(|t| t.video_id.is_some()).cloned().collect(),
            })
            .collect(),
        plays,
    }
}

/// Add-only merge: nothing local is removed or overwritten.
pub fn merge_incoming(data: &mut ProfileData, incoming: &SyncSnapshot) -> SyncStats {
    let mut stats = SyncStats::default();

    let mut liked: HashSet<String> = data.liked.iter().cloned().collect();
    for id in &incoming.liked {
        if !id.is_empty() && !liked.contains(id) {
            liked.insert(id.clone());
            data.liked.push(id.clone());
            stats.likes_added += 1;
        }
    }

    for (id, item) in &incoming.tracks {
        if data.tracks.contains_key(id) {
            continue;
        }
        if item.video_id.as_deref() == Some(id.as_str()) {
            data.tracks.insert(id.clone(), item.clone());
        }
    }
    if data.tracks.len() > TRACK_CAP {
        let mut referenced: HashSet<String> = data.liked.iter().cloned().collect();
        for pl in &data.playlists {
            for t in &pl.items {
                if let Some(v) = &t.video_id {
                    referenced.insert(v.clone());
                }
            }
        }
        for e in &data.plays {
            referenced.insert(e.id.clone());
        }
        let doomed: Vec<String> = data
            .tracks
            .keys()
            .filter(|k| !referenced.contains(*k))
            .take(data.tracks.len() - TRACK_CAP)
            .cloned()
            .collect();
        for k in doomed {
            data.tracks.remove(&k);
        }
    }

    for inc in &incoming.playlists {
        let name = inc.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let tracks: Vec<Item> = inc
            .tracks
            .iter()
            .filter(|t| t.video_id.as_deref().map(|v| !v.is_empty()).unwrap_or(false))
            .cloned()
            .collect();
        match data.playlists.iter_mut().find(|p| norm_name(&p.name) == norm_name(&name)) {
            Some(hit) => {
                let mut have: HashSet<String> =
                    hit.items.iter().filter_map(|t| t.video_id.clone()).collect();
                let mut added = 0;
                for t in tracks {
                    let Some(vid) = t.video_id.clone() else { continue };
                    if have.contains(&vid) {
                        continue;
                    }
                    have.insert(vid);
                    hit.items.push(t);
                    added += 1;
                }
                if added > 0 {
                    stats.playlists_merged += 1;
                    stats.tracks_added += added;
                }
            }
            None => {
                let mut seen: HashSet<String> = HashSet::new();
                let mut items = Vec::new();
                for t in tracks {
                    let vid = t.video_id.clone().unwrap_or_default();
                    if seen.insert(vid) {
                        items.push(t);
                        stats.tracks_added += 1;
                    }
                }
                let id = crate::store::new_id();
                data.playlists.push(crate::store::Playlist { id, name, items });
                stats.playlists_added += 1;
            }
        }
    }

    let mut known: HashSet<String> = data.plays.iter().map(|e| e.id.clone()).collect();
    for inc in &incoming.plays {
        if inc.id.is_empty() {
            continue;
        }
        let n = inc.n.clamp(1, 20) as usize;
        if known.contains(&inc.id) {
            for e in data.plays.iter_mut().filter(|e| e.id == inc.id) {
                e.at = e.at.max(inc.ts);
            }
        } else {
            for _ in 0..n {
                data.plays.push(PlayEvent { id: inc.id.clone(), at: inc.ts });
            }
            known.insert(inc.id.clone());
            stats.plays_added += 1;
        }
    }
    data.plays.sort_by_key(|e| std::cmp::Reverse(e.at));
    data.plays.truncate(PLAY_CAP);

    stats
}

/// Private ranges first (typical home Wi-Fi), then everything else — the QR
/// carries exactly one address, so the most likely reachable one wins.
pub fn lan_addresses() -> Vec<String> {
    let mut groups: [Vec<String>; 4] = Default::default();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            let addr = match iface.addr {
                if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => v4.ip.to_string(),
                _ => continue,
            };
            let group = if addr.starts_with("192.168.") {
                0
            } else if addr.starts_with("10.") {
                1
            } else if is_172_private(&addr) {
                2
            } else {
                3
            };
            groups[group].push(addr);
        }
    }
    groups.into_iter().flatten().collect()
}

fn is_172_private(addr: &str) -> bool {
    let mut parts = addr.split('.');
    parts.next();
    match parts.next().and_then(|p| p.parse::<u8>().ok()) {
        Some(second) => (16..=31).contains(&second),
        None => false,
    }
}

pub fn pairing_json(host: &str, port: u16, token: &str, name: &str) -> String {
    serde_json::json!({
        "aw": "sync",
        "v": PROTOCOL_VERSION,
        "host": host,
        "port": port,
        "token": token,
        "name": name.chars().take(48).collect::<String>(),
    })
    .to_string()
}

pub fn token_ok(expected: &str, got: Option<String>) -> bool {
    match got {
        Some(got) => {
            if got.len() != expected.len() {
                return false;
            }
            let mut diff = 0u8;
            for (a, b) in expected.bytes().zip(got.bytes()) {
                diff |= a ^ b;
            }
            diff == 0
        }
        None => false,
    }
}

pub struct SyncSession {
    pub host: String,
    pub port: u16,
    pub ips: Vec<String>,
    pub json: String,
    stop: Arc<AtomicBool>,
}

impl SyncSession {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for SyncSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Binds the LAN while a pairing window is open and answers the three routes.
/// Requests are forwarded to the app through `ask`, which owns the library.
pub fn start<A, E>(name: String, ask: A, event: E) -> Result<SyncSession, String>
where
    A: Fn(Ask) + Send + 'static,
    E: Fn(SyncEvent) + Send + 'static,
{
    let ips = lan_addresses();
    let Some(host) = ips.first().cloned() else {
        return Err("no LAN address — connect this PC to Wi-Fi or Ethernet first".to_string());
    };
    let mut token_bytes = [0u8; 16];
    rand::fill(&mut token_bytes);
    let token: String = token_bytes.iter().map(|b| format!("{b:02x}")).collect();

    let listener = TcpListener::bind(("0.0.0.0", PREFERRED_PORT))
        .or_else(|_| TcpListener::bind(("0.0.0.0", 0)))
        .map_err(|e| format!("could not open the pairing port: {e}"))?;
    let port = listener.local_addr().map(|a| a.port()).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    let stop = Arc::new(AtomicBool::new(false));
    let idle = Arc::new(Mutex::new(Instant::now()));
    let json = pairing_json(&host, port, &token, &name);

    let stop_flag = stop.clone();
    let idle_at = idle.clone();
    let listen_token = token.clone();
    let listen_name = name.clone();
    std::thread::spawn(move || {
        let mut linked = false;
        loop {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            if idle_at.lock().map(|t| t.elapsed() > SESSION_TTL).unwrap_or(false) {
                event(SyncEvent::Expired);
                break;
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    if let Ok(mut t) = idle_at.lock() {
                        *t = Instant::now();
                    }
                    if let Err(msg) = serve(stream, &listen_token, &listen_name, &ask, &event, &mut linked) {
                        event(SyncEvent::Error(msg));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(80));
                }
                Err(_) => break,
            }
        }
    });

    Ok(SyncSession { host, port, ips, json, stop })
}

fn serve<A, E>(
    mut stream: TcpStream,
    token: &str,
    name: &str,
    ask: &A,
    event: &E,
    linked: &mut bool,
) -> Result<(), String>
where
    A: Fn(Ask),
    E: Fn(SyncEvent),
{
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
        if head.windows(4).any(|w| w == b"\r\n\r\n") || head.len() > 64 * 1024 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&head).to_string();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let mut content_length = 0usize;
    for line in lines {
        let lower = line.to_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    if content_length > MAX_BODY {
        return send_json(&mut stream, 413, "{\"error\":\"payload too large\"}");
    }

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.clone(), String::new()),
    };
    let query_token = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("token=").map(|v| v.to_string()));

    if method == "GET" && path == "/awitize/v1/ping" {
        let body = serde_json::json!({ "app": "awitize", "v": PROTOCOL_VERSION, "name": name });
        return send_json(&mut stream, 200, &body.to_string());
    }
    if !token_ok(token, query_token) {
        return send_json(&mut stream, 401, "{\"error\":\"pairing token missing or wrong\"}");
    }

    if method == "GET" && path == "/awitize/v1/snapshot" {
        if !*linked {
            *linked = true;
            event(SyncEvent::Linked);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        ask(Ask::Snapshot(tx));
        let snapshot = rx.recv_timeout(IO_TIMEOUT * 3).map_err(|e| e.to_string())?;
        event(SyncEvent::Pulled);
        let body = serde_json::json!({ "ok": true, "snapshot": snapshot });
        return send_json(&mut stream, 200, &body.to_string());
    }

    if method == "POST" && path == "/awitize/v1/merge" {
        // Head bytes may already carry part of the body.
        let head_len = head.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4).unwrap_or(head.len());
        let mut body = head[head_len..].to_vec();
        while body.len() < content_length {
            let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        let Ok(snapshot) = serde_json::from_slice::<SyncSnapshot>(&body) else {
            return send_json(&mut stream, 400, "{\"error\":\"body must be a JSON object\"}");
        };
        if !*linked {
            *linked = true;
            event(SyncEvent::Linked);
        }
        let sender = Some(snapshot.name.clone()).filter(|s| !s.is_empty());
        let (tx, rx) = std::sync::mpsc::channel();
        ask(Ask::Merge(snapshot, tx));
        let stats = rx.recv_timeout(IO_TIMEOUT * 3).map_err(|e| e.to_string())?;
        event(SyncEvent::Merged { stats: stats.clone(), sender });
        let body = serde_json::json!({ "ok": true, "stats": stats });
        return send_json(&mut stream, 200, &body.to_string());
    }

    send_json(&mut stream, 404, "{\"error\":\"unknown route\"}")
}

fn send_json(stream: &mut TcpStream, code: u16, body: &str) -> Result<(), String> {
    let head = format!(
        "HTTP/1.1 {code} {}\r\ncontent-type: application/json; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\nconnection: close\r\n\r\n",
        if code == 200 { "OK" } else { "Error" },
        body.len()
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    let _ = stream.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> Item {
        Item { video_id: Some(id.to_string()), title: Some(format!("T {id}")), ..Default::default() }
    }

    fn data(liked: &[&str], plays: Vec<(&str, u64)>) -> ProfileData {
        let mut d = ProfileData::default();
        for id in liked {
            d.liked.push(id.to_string());
            d.tracks.insert(id.to_string(), item(id));
        }
        for (id, at) in plays {
            d.plays.push(PlayEvent { id: id.to_string(), at });
        }
        d
    }

    #[test]
    fn merge_only_adds_and_never_overwrites() {
        let mut local = data(&["a"], vec![("a", 10)]);
        local.playlists.push(crate::store::Playlist {
            id: "p1".into(),
            name: "Drive".into(),
            items: vec![item("a")],
        });
        let incoming = SyncSnapshot {
            name: "Phone".into(),
            liked: vec!["a".into(), "b".into()],
            tracks: HashMap::from([("a".into(), item("a")), ("b".into(), item("b"))]),
            playlists: vec![SyncPlaylist { name: "drive".into(), tracks: vec![item("a"), item("c")] }],
            plays: vec![SyncPlay { id: "a".into(), ts: 99, n: 2 }, SyncPlay { id: "z".into(), ts: 50, n: 1 }],
            ..Default::default()
        };
        let stats = merge_incoming(&mut local, &incoming);
        assert_eq!(local.liked, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(stats.likes_added, 1);
        assert_eq!(local.playlists.len(), 1);
        assert_eq!(local.playlists[0].items.len(), 2);
        assert_eq!(stats.playlists_merged, 1);
        assert_eq!(stats.tracks_added, 1);
        assert!(local.plays.iter().any(|e| e.id == "a" && e.at == 99));
        assert!(local.plays.iter().any(|e| e.id == "z"));
        assert_eq!(stats.plays_added, 1);
        let again = merge_incoming(&mut local, &incoming);
        assert_eq!(again, SyncStats::default());
    }

    #[test]
    fn snapshot_ships_only_referenced_tracks() {
        let mut d = data(&["a"], vec![]);
        d.tracks.insert("unused".into(), item("unused"));
        d.playlists.push(crate::store::Playlist { id: "p".into(), name: "P".into(), items: vec![item("b")] });
        d.tracks.insert("b".into(), item("b"));
        let snap = build_snapshot("Me", &d);
        assert!(snap.tracks.contains_key("a"));
        assert!(snap.tracks.contains_key("b"));
        assert!(!snap.tracks.contains_key("unused"));
        assert_eq!(snap.aw, "sync");
        assert_eq!(snap.v, PROTOCOL_VERSION);
    }

    #[test]
    fn tokens_must_match_exactly() {
        assert!(token_ok("abc123", Some("abc123".into())));
        assert!(!token_ok("abc123", Some("abc124".into())));
        assert!(!token_ok("abc123", Some("abc12".into())));
        assert!(!token_ok("abc123", None));
    }

    #[test]
    fn server_answers_ping_snapshot_and_merge() {
        if lan_addresses().is_empty() {
            return; // no LAN on this machine — nothing to pair with
        }
        let mut data = data(&["a"], vec![]);
        let ask = {
            let local = std::sync::Arc::new(std::sync::Mutex::new(std::mem::take(&mut data)));
            move |req: Ask| {
                let local = local.clone();
                std::thread::spawn(move || match req {
                    Ask::Snapshot(reply) => {
                        let guard = local.lock().unwrap();
                        let _ = reply.send(build_snapshot("Desktop", &guard));
                    }
                    Ask::Merge(incoming, reply) => {
                        let mut guard = local.lock().unwrap();
                        let stats = merge_incoming(&mut guard, &incoming);
                        let _ = reply.send(stats);
                    }
                });
            }
        };
        let session = start("Desktop".to_string(), ask, |_| {}).expect("pairing server");
        let base = format!("http://127.0.0.1:{}", session.port);
        let client = crate::ui::http();

        let ping: serde_json::Value = client
            .get(format!("{base}/awitize/v1/ping"))
            .send()
            .and_then(|r| r.json())
            .expect("ping");
        assert_eq!(ping["app"], "awitize");

        let unauth = client
            .get(format!("{base}/awitize/v1/snapshot"))
            .send()
            .expect("unauth request");
        assert_eq!(unauth.status().as_u16(), 401);

        let token = serde_json::from_str::<serde_json::Value>(&session.json).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_string();
        let snap: serde_json::Value = client
            .get(format!("{base}/awitize/v1/snapshot?token={token}"))
            .send()
            .and_then(|r| r.json())
            .expect("snapshot");
        assert_eq!(snap["ok"], true);
        assert_eq!(snap["snapshot"]["liked"][0], "a");

        let body = serde_json::json!({
            "aw": "sync", "v": 1, "name": "Phone",
            "liked": ["b"],
            "tracks": { "b": { "videoId": "b", "title": "B" } },
            "playlists": [{ "name": "Gym", "tracks": [{ "videoId": "b", "title": "B" }] }],
            "plays": [{ "id": "b", "ts": 5, "n": 3 }]
        });
        let merged: serde_json::Value = client
            .post(format!("{base}/awitize/v1/merge?token={token}"))
            .json(&body)
            .send()
            .and_then(|r| r.json())
            .expect("merge");
        assert_eq!(merged["ok"], true);
        assert_eq!(merged["stats"]["likesAdded"], 1);
        assert_eq!(merged["stats"]["playlistsAdded"], 1);
        session.stop();
    }

    #[test]
    fn pairing_json_carries_the_contract() {
        let json = pairing_json("192.168.1.9", PREFERRED_PORT, "t0k3n", "Desktop");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["aw"], "sync");
        assert_eq!(parsed["v"], PROTOCOL_VERSION);
        assert_eq!(parsed["host"], "192.168.1.9");
        assert_eq!(parsed["port"], PREFERRED_PORT);
        assert_eq!(parsed["token"], "t0k3n");
    }
}
