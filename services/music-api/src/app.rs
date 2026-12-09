use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::Mutex;
use tower_http::cors::{Any, CorsLayer};

use crate::errors::{validation_missing, ApiError};
use crate::innertube::{explore_payload, InnerTube, ALL_FILTERS};
use crate::lyrics::Lrclib;
use crate::model::{
    Explore, MoodPlaylists, OfflineList, OfflineRemoved, SearchAll, SearchPayload, Sections,
    StreamPayload,
};
use crate::offline::{mime_for, parse_range, Offline};
use crate::resolver::Resolver;

const STREAM_TTL: Duration = Duration::from_secs(4 * 3600); // URLs expire ~6h
const SEARCH_TTL: Duration = Duration::from_secs(10 * 60);
const EXPLORE_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug)]
pub struct Config {
    pub yt_base: String,
    pub player_base: String,
    pub lrclib_base: String,
    pub data_dir: PathBuf,
    pub hl: String,
    pub gl: String,
    pub bind: String,
}

impl Config {
    pub fn from_env() -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let data_dir = env("AWITIZE_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| here.join("offline"));
        Self {
            yt_base: env("AWITIZE_YT_BASE").unwrap_or_else(|| "https://music.youtube.com".into()),
            player_base: env("AWITIZE_PLAYER_BASE")
                .unwrap_or_else(|| "https://www.youtube.com".into()),
            lrclib_base: env("AWITIZE_LRCLIB_BASE").unwrap_or_else(|| "https://lrclib.net".into()),
            data_dir,
            hl: env("AWITIZE_LANG").unwrap_or_else(|| "en".into()),
            gl: env("AWITIZE_COUNTRY").unwrap_or_else(|| "US".into()),
            bind: env("AWITIZE_BIND").unwrap_or_else(|| "127.0.0.1:8765".into()),
        }
    }
}

type Cache<T> = Mutex<HashMap<String, (Instant, T)>>;

pub struct App {
    pub cfg: Config,
    pub inner: InnerTube,
    pub resolver: Resolver,
    pub lrclib: Lrclib,
    pub offline: Offline,
    stream_cache: Cache<StreamPayload>,
    search_cache: Cache<Value>,
    all_cache: Cache<Value>,
    explore_cache: Cache<Value>,
}

pub type Shared = Arc<App>;

impl App {
    pub fn new(cfg: Config) -> std::io::Result<Self> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .map_err(std::io::Error::other)?;
        let inner = InnerTube::new(http.clone(), cfg.yt_base.clone(), &cfg.hl, &cfg.gl);
        let resolver = Resolver::new(http.clone(), cfg.player_base.clone(), &cfg.gl, &cfg.hl);
        let lrclib = Lrclib::new(http, cfg.lrclib_base.clone());
        let offline = Offline::new(&cfg.data_dir)?;
        Ok(Self {
            cfg,
            inner,
            resolver,
            lrclib,
            offline,
            stream_cache: Mutex::new(HashMap::new()),
            search_cache: Mutex::new(HashMap::new()),
            all_cache: Mutex::new(HashMap::new()),
            explore_cache: Mutex::new(HashMap::new()),
        })
    }
}

pub fn router(app: Shared) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);
    Router::new()
        .route("/health", get(health))
        .route("/connectivity", get(connectivity))
        .route("/search", get(search))
        .route("/search/all", get(search_all))
        .route("/album/{browse_id}", get(album))
        .route("/artist/{browse_id}", get(artist))
        .route("/stream/{video_id}", get(stream))
        .route("/audio/{video_id}", get(audio))
        .route("/lyrics/full", get(lyrics_full))
        .route("/explore", get(explore))
        .route("/mood", get(mood))
        .route("/playlist/{pid}", get(playlist))
        .route("/offline/save/{video_id}", post(offline_save))
        .route("/offline/list", get(offline_list))
        .route(
            "/offline/{video_id}",
            get(offline_get).delete(offline_delete),
        )
        .route("/cache", delete(clear_cache))
        .layer(cors)
        .with_state(app)
}

async fn health() -> Json<Value> {
    Json(json!({ "ok": true, "ytmusic": true }))
}

// Real reachability probe — never errors, so the shell can tell "no internet"
// apart from "backend down".
async fn connectivity() -> Json<Value> {
    let ok = tokio::time::timeout(
        Duration::from_millis(2500),
        tokio::net::TcpStream::connect(("www.youtube.com", 443)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);
    Json(json!({ "online": ok }))
}

fn int_param(params: &HashMap<String, String>, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.trim().parse::<i64>().ok())
}

async fn search(
    State(app): State<Shared>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let q = params
        .get("q")
        .cloned()
        .ok_or_else(|| validation_missing("q"))?;
    let filter = params.get("filter").cloned().filter(|f| !f.is_empty());
    let limit = int_param(&params, "limit").unwrap_or(25).clamp(1, 100) as usize;
    let key = format!(
        "{}|{}|{}",
        q.trim().to_lowercase(),
        filter.clone().unwrap_or_else(|| "None".to_string()),
        limit
    );
    if let Some((at, cached)) = app.search_cache.lock().await.get(&key).cloned() {
        if at.elapsed() < SEARCH_TTL {
            return Ok(Json(cached));
        }
    }

    let mut last_err = String::new();
    let mut items = None;
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        // one retry — YouTube throttles burst searches
        match app.inner.search(&q, filter.as_deref(), limit).await {
            Ok(v) => {
                items = Some(v);
                break;
            }
            Err(e) => last_err = e,
        }
    }
    let items = items.ok_or_else(|| {
        ApiError::msg(
            StatusCode::BAD_GATEWAY,
            format!("YouTube throttled the search. Wait a few seconds and retry. ({last_err})"),
        )
    })?;
    let payload = serde_json::to_value(SearchPayload {
        q: q.clone(),
        items,
    })
    .unwrap_or(Value::Null);
    app.search_cache
        .lock()
        .await
        .insert(key, (Instant::now(), payload.clone()));
    Ok(Json(payload))
}

async fn search_all(
    State(app): State<Shared>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let q = params
        .get("q")
        .cloned()
        .ok_or_else(|| validation_missing("q"))?;
    let limit = int_param(&params, "limit").unwrap_or(12).clamp(1, 30) as usize;
    let key = q.trim().to_lowercase();
    if let Some((at, cached)) = app.all_cache.lock().await.get(&key).cloned() {
        if at.elapsed() < SEARCH_TTL {
            return Ok(Json(cached));
        }
    }

    let futs: Vec<_> = ALL_FILTERS
        .iter()
        .map(|f| {
            let f = *f;
            let inner = app.inner.clone();
            let q = q.clone();
            async move { inner.search(&q, Some(f), limit).await.unwrap_or_default() }
        })
        .collect();
    let mut results = futures_util::future::join_all(futs).await.into_iter();
    let sections = Sections {
        songs: results.next().unwrap_or_default(),
        albums: results.next().unwrap_or_default(),
        videos: results.next().unwrap_or_default(),
        artists: results.next().unwrap_or_default(),
    };
    let payload = serde_json::to_value(SearchAll {
        q: q.clone(),
        sections,
    })
    .unwrap_or(Value::Null);
    app.all_cache
        .lock()
        .await
        .insert(key, (Instant::now(), payload.clone()));
    Ok(Json(payload))
}

async fn album(
    State(app): State<Shared>,
    AxumPath(browse_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    match app.inner.album(&browse_id).await {
        Ok(a) => Ok(Json(serde_json::to_value(a).unwrap_or(Value::Null))),
        Err(e) => Err(ApiError::msg(
            StatusCode::BAD_GATEWAY,
            format!("Album fetch failed. Retry in a bit. ({e})"),
        )),
    }
}

async fn artist(
    State(app): State<Shared>,
    AxumPath(browse_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    match app.inner.artist(&browse_id).await {
        Ok(a) => Ok(Json(serde_json::to_value(a).unwrap_or(Value::Null))),
        Err(e) => Err(ApiError::msg(
            StatusCode::BAD_GATEWAY,
            format!("Artist fetch failed. Retry in a bit. ({e})"),
        )),
    }
}

async fn playlist(
    State(app): State<Shared>,
    AxumPath(pid): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    match app.inner.playlist(&pid).await {
        Ok(p) => Ok(Json(serde_json::to_value(p).unwrap_or(Value::Null))),
        Err(e) => Err(ApiError::msg(
            StatusCode::BAD_GATEWAY,
            format!("Playlist fetch failed. Retry in a bit. ({e})"),
        )),
    }
}

async fn stream(
    State(app): State<Shared>,
    AxumPath(video_id): AxumPath<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let fresh = params
        .get("fresh")
        .map(|v| {
            let v = v.trim().to_lowercase();
            !(v.is_empty() || v == "0" || v == "false")
        })
        .unwrap_or(false);
    if !fresh {
        if let Some((at, cached)) = app.stream_cache.lock().await.get(&video_id).cloned() {
            if at.elapsed() < STREAM_TTL {
                return Ok(Json(serde_json::to_value(cached).unwrap_or(Value::Null)));
            }
        }
    }
    let payload = app.resolver.resolve(&video_id).await?;
    app.stream_cache
        .lock()
        .await
        .insert(video_id, (Instant::now(), payload.clone()));
    Ok(Json(serde_json::to_value(payload).unwrap_or(Value::Null)))
}

async fn lyrics_full(
    State(app): State<Shared>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let get = |k: &str| params.get(k).cloned().unwrap_or_default();
    let out = app
        .lrclib
        .fetch(
            &get("videoId"),
            &get("title"),
            &get("artists"),
            &get("album"),
            &get("duration"),
            Some(&app.inner),
        )
        .await;
    Json(serde_json::to_value(out).unwrap_or(Value::Null))
}

async fn explore(
    State(app): State<Shared>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let country = params
        .get("country")
        .map(|c| c.trim().to_uppercase())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| "PH".to_string());
    if let Some((at, cached)) = app.explore_cache.lock().await.get(&country).cloned() {
        if at.elapsed() < EXPLORE_TTL {
            return Json(cached);
        }
    }
    let (raw, charts) = tokio::join!(app.inner.explore_root(), app.inner.chart_artists(&country));
    let payload: Explore = explore_payload(&raw, charts);
    let value = serde_json::to_value(payload).unwrap_or(Value::Null);
    app.explore_cache
        .lock()
        .await
        .insert(country, (Instant::now(), value.clone()));
    Json(value)
}

async fn mood(
    State(app): State<Shared>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let p = params
        .get("params")
        .cloned()
        .ok_or_else(|| validation_missing("params"))?;
    match app.inner.mood(&p).await {
        Ok(items) => Ok(Json(
            serde_json::to_value(MoodPlaylists { playlists: items }).unwrap_or(Value::Null),
        )),
        Err(e) => Err(ApiError::msg(
            StatusCode::BAD_GATEWAY,
            format!("Mood fetch failed. Retry in a bit. ({e})"),
        )),
    }
}

// Playback bytes, straight from the sidecar so the client never talks to
// googlevideo and saved tracks start instantly.
async fn audio(
    State(app): State<Shared>,
    AxumPath(video_id): AxumPath<String>,
) -> Result<Response, ApiError> {
    let bytes = app.offline.bytes_for(&app.resolver, &video_id).await?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "audio/mp4")
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
}

async fn offline_save(
    State(app): State<Shared>,
    AxumPath(video_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let saved = app.offline.save(&app.resolver, &video_id).await?;
    Ok(Json(serde_json::to_value(saved).unwrap_or(Value::Null)))
}

async fn offline_list(State(app): State<Shared>) -> Json<Value> {
    Json(
        serde_json::to_value(OfflineList {
            items: app.offline.list(),
        })
        .unwrap_or(Value::Null),
    )
}

async fn offline_get(
    State(app): State<Shared>,
    AxumPath(video_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let path = app
        .offline
        .file_for(&video_id)
        .ok_or_else(|| ApiError::msg(StatusCode::NOT_FOUND, "Not saved offline."))?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mime = mime_for(ext);
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if let Some(parsed) = parse_range(range, size) {
        match parsed {
            Err(()) => {
                return Ok(Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .body(Body::empty())
                    .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response()));
            }
            Ok((start, end)) if size > 0 => {
                let body = file_body(&path, start, end - start + 1).await?;
                return Ok(Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::CONTENT_LENGTH, (end - start + 1).to_string())
                    .body(body)
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()));
            }
            Ok(_) => {}
        }
    }

    let body = file_body(&path, 0, size).await?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, size.to_string())
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()))
}

async fn file_body(path: &std::path::Path, start: u64, len: u64) -> Result<Body, ApiError> {
    let mut file = tokio::fs::File::open(path).await?;
    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start)).await?;
    }
    let reader = file.take(len);
    let stream = futures_util::stream::unfold(reader, |mut r| async move {
        let mut buf = vec![0u8; 65536];
        match r.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)), r))
            }
            Err(e) => Some((Err(e), r)),
        }
    });
    Ok(Body::from_stream(stream))
}

async fn offline_delete(
    State(app): State<Shared>,
    AxumPath(video_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let removed = app.offline.delete(&video_id)?;
    Ok(Json(
        serde_json::to_value(OfflineRemoved { removed }).unwrap_or(Value::Null),
    ))
}

async fn clear_cache(State(app): State<Shared>) -> Json<Value> {
    app.stream_cache.lock().await.clear();
    app.search_cache.lock().await.clear();
    app.all_cache.lock().await.clear();
    app.explore_cache.lock().await.clear();
    Json(json!({ "ok": true }))
}
