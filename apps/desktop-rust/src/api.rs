// Client for the local Awitize music-api (the Rust sidecar). Blocking on
// purpose: every call runs on its own worker thread and reports back through a
// channel, which keeps the UI frame loop free of async plumbing.

use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::model::*;


#[derive(Clone)]
pub struct Api {
    pub base: String,
    http: Client,
}

pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// FastAPI answers `{"detail": "..."}` or `{"detail": {"code","message"}}`.
fn error_for(status: StatusCode, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(detail) = v.get("detail") {
            if let Some(msg) = detail.get("message").and_then(|m| m.as_str()) {
                return msg.to_string();
            }
            if let Some(msg) = detail.as_str() {
                return msg.to_string();
            }
        }
    }
    format!("Request failed ({})", status.as_u16())
}

impl Api {
    pub fn new(base: impl Into<String>) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .expect("http client");
        Self { base: base.into().trim_end_matches('/').to_string(), http }
    }

    pub fn from_env() -> Self {
        let base = std::env::var("AWITIZE_API").unwrap_or_else(|_| "http://127.0.0.1:8765".to_string());
        Self::new(base)
    }

    fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let url = format!("{}{}", self.base, path);
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(45))
            .send()
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let body = resp.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(error_for(status, &body));
        }
        serde_json::from_str(&body).map_err(|e| format!("Bad response: {e}"))
    }

    pub fn online(&self) -> bool {
        self.get_json::<Value>("/connectivity")
            .ok()
            .and_then(|v| v.get("online").and_then(|o| o.as_bool()))
            .unwrap_or(false)
    }

    pub fn search(&self, q: &str, filter: &str, limit: usize) -> Result<Vec<Item>, String> {
        let path = format!("/search?q={}&filter={}&limit={}", enc(q), enc(filter), limit);
        Ok(self.get_json::<SearchPayload>(&path)?.items)
    }

    pub fn search_all(&self, q: &str) -> Result<std::collections::BTreeMap<String, Vec<Item>>, String> {
        let path = format!("/search/all?q={}", enc(q));
        Ok(self.get_json::<SearchAll>(&path)?.sections)
    }

    pub fn explore(&self, country: &str) -> Result<Explore, String> {
        self.get_json(&format!("/explore?country={}", enc(country)))
    }

    pub fn album(&self, browse_id: &str) -> Result<AlbumDetail, String> {
        self.get_json(&format!("/album/{}", enc(browse_id)))
    }

    pub fn artist(&self, browse_id: &str) -> Result<ArtistDetail, String> {
        self.get_json(&format!("/artist/{}", enc(browse_id)))
    }

    pub fn playlist(&self, id: &str) -> Result<PlaylistDetail, String> {
        self.get_json(&format!("/playlist/{}", enc(id)))
    }

    pub fn mood(&self, params: &str) -> Result<Vec<Item>, String> {
        Ok(self.get_json::<MoodPlaylists>(&format!("/mood?params={}", enc(params)))?.playlists)
    }

    pub fn lyrics(&self, item: &Item, duration_secs: f64) -> Result<Lyrics, String> {
        let path = format!(
            "/lyrics/full?videoId={}&title={}&artists={}&album={}&duration={}",
            enc(item.video_id.as_deref().unwrap_or("")),
            enc(item.title.as_deref().unwrap_or("")),
            enc(&item.artists.join(", ")),
            enc(item.album.as_deref().unwrap_or("")),
            duration_secs.round() as i64
        );
        self.get_json(&path)
    }

    pub fn stream(&self, video_id: &str, fresh: bool) -> Result<StreamInfo, String> {
        let path = if fresh {
            format!("/stream/{}?fresh=1", enc(video_id))
        } else {
            format!("/stream/{}", enc(video_id))
        };
        self.get_json(&path)
    }

    /// `Ok(true)` when the sidecar reports itself healthy, `Ok(false)` when it
    /// answers but is unhappy, `Err` when it cannot be reached at all.
    pub fn health(&self) -> Result<bool, String> {
        let res = self.http.get(format!("{}/health", self.base)).send().map_err(|e| e.to_string())?;
        let body: serde_json::Value = res.json().map_err(|e| e.to_string())?;
        Ok(body.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
    }

    pub fn offline_list(&self) -> Result<Vec<OfflineItem>, String> {
        Ok(self.get_json::<OfflineList>("/offline/list")?.items)
    }

    pub fn offline_save(&self, video_id: &str) -> Result<u64, String> {
        let url = format!("{}/offline/save/{}", self.base, enc(video_id));
        let resp = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(180))
            .send()
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let body = resp.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(error_for(status, &body));
        }
        let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        Ok(v.get("bytes").and_then(|b| b.as_u64()).unwrap_or(0))
    }

    pub fn offline_delete(&self, video_id: &str) -> Result<bool, String> {
        let url = format!("{}/offline/{}", self.base, enc(video_id));
        let resp = self.http.delete(&url).timeout(Duration::from_secs(30)).send().map_err(|e| e.to_string())?;
        let status = resp.status();
        let body = resp.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(error_for(status, &body));
        }
        let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        Ok(v.get("removed").and_then(|r| r.as_bool()).unwrap_or(false))
    }

    // Audio bytes for playback, served by the sidecar: it reuses the offline
    // copy when there is one and otherwise pulls the track itself.
    pub fn fetch_audio(&self, video_id: &str) -> Result<Vec<u8>, String> {
        let url = format!("{}/audio/{}", self.base, enc(video_id));
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(180))
            .send()
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().unwrap_or_default();
            return Err(error_for(status, &body));
        }
        let bytes = resp.bytes().map_err(|e| e.to_string())?.to_vec();
        if bytes.is_empty() {
            return Err("Empty audio response.".to_string());
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;
    use axum::extract::{Path, State};
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{delete, get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Default)]
    struct Hits {
        search: AtomicUsize,
        save: AtomicUsize,
    }

    async fn search(State(h): State<Arc<Hits>>, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Json<Value> {
        h.search.fetch_add(1, Ordering::SeqCst);
        Json(json!({"q": q.get("q"), "items": [
            {"title": "Creep", "artists": ["Radiohead"], "videoId": "vid1", "duration": "3:58", "type": "song"}
        ]}))
    }

    async fn fail() -> Response {
        (StatusCode::NOT_FOUND, Json(json!({"detail": {"code": "UNPLAYABLE", "message": "YouTube won't stream this track here."}}))).into_response()
    }

    async fn fail_string() -> Response {
        (StatusCode::NOT_FOUND, Json(json!({"detail": "Not saved offline."}))).into_response()
    }

    async fn save(State(h): State<Arc<Hits>>, Path(id): Path<String>) -> Response {
        h.save.fetch_add(1, Ordering::SeqCst);
        if id == "badid" {
            return fail_string().await;
        }
        Json(json!({"videoId": id, "saved": true, "bytes": 4096})).into_response()
    }

    async fn remove(Path(id): Path<String>) -> Json<Value> {
        Json(json!({"removed": id == "vid1"}))
    }

    async fn offline_list() -> Json<Value> {
        Json(json!({"items": [{"videoId": "vid1", "bytes": 3864998}]}))
    }

    const AUDIO: &[u8] = b"0123456789abcdef";

    async fn audio_bytes(Path(id): Path<String>) -> Response {
        if id == "badid" {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"detail": "Download failed: HTTP 403"}))).into_response();
        }
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "audio/mp4")
            .body(axum::body::Body::from(AUDIO.to_vec()))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }

    #[allow(dead_code)]
    async fn media(headers: HeaderMap) -> Response {
        let size = AUDIO.len();
        if let Some(range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
            if let Some(spec) = range.strip_prefix("bytes=") {
                let (a, b) = spec.split_once('-').unwrap_or(("0", ""));
                let start: usize = a.parse().unwrap_or(0);
                let end: usize = if b.is_empty() { size - 1 } else { b.parse().unwrap_or(size - 1) };
                let end = end.min(size - 1);
                if start > end {
                    return (StatusCode::RANGE_NOT_SATISFIABLE, "").into_response();
                }
                return Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
                    .body(axum::body::Body::from(Bytes::copy_from_slice(&AUDIO[start..=end])))
                    .unwrap();
            }
        }
        Response::builder()
            .status(StatusCode::OK)
            .body(axum::body::Body::from(AUDIO.to_vec()))
            .unwrap()
    }

    fn serve() -> (String, Arc<Hits>) {
        let hits = Arc::new(Hits::default());
        let app = Router::new()
            .route("/search", get(search))
            .route("/stream/{id}", get(fail))
            .route("/offline/save/{id}", post(save))
            .route("/offline/list", get(offline_list))
            .route("/offline/{id}", delete(remove))
            .route("/audio/{id}", get(audio_bytes))
            .route("/media", get(media))
            .with_state(hits.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(format!("http://{}", listener.local_addr().unwrap())).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        (rx.recv().unwrap(), hits)
    }

    #[test]
    fn search_decodes_items() {
        let (base, hits) = serve();
        let api = Api::new(base);
        let items = api.search("radio head", "songs", 5).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title(), "Creep");
        assert_eq!(items[0].video_id.as_deref(), Some("vid1"));
        assert_eq!(hits.search.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn errors_surface_the_sidecar_message() {
        let (base, _) = serve();
        let api = Api::new(base);
        let err = api.stream("nope", false).err().unwrap();
        assert_eq!(err, "YouTube won't stream this track here.");
        assert!(api.offline_list().is_ok());
        let err = api.offline_save("badid").unwrap_err();
        assert_eq!(err, "Not saved offline.");
        // object and string detail shapes
        assert_eq!(
            error_for(StatusCode::BAD_GATEWAY, r#"{"detail":{"code":"X","message":"boom"}}"#),
            "boom"
        );
        assert_eq!(error_for(StatusCode::NOT_FOUND, r#"{"detail":"plain"}"#), "plain");
        assert_eq!(error_for(StatusCode::INTERNAL_SERVER_ERROR, "not json"), "Request failed (500)");
    }

    #[test]
    fn offline_calls_round_trip() {
        let (base, hits) = serve();
        let api = Api::new(base);
        assert_eq!(api.offline_save("vid1").unwrap(), 4096);
        assert_eq!(hits.save.load(Ordering::SeqCst), 1);
        let items = api.offline_list().unwrap();
        assert_eq!(items[0].video_id, "vid1");
        assert!(api.offline_delete("vid1").unwrap());
        assert!(!api.offline_delete("other").unwrap());
    }

    #[test]
    fn audio_bytes_come_from_the_sidecar() {
        let (base, _) = serve();
        let api = Api::new(base);
        assert_eq!(api.fetch_audio("vid1").unwrap(), AUDIO);
        assert!(api.fetch_audio("badid").unwrap_err().contains("HTTP 403"));
    }
}
