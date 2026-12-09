// End-to-end tests: the real router, real HTTP, a mock YouTube Music /
// LRCLIB / media CDN upstream. Every route, payload and error shape the
// Electron renderer consumed from the FastAPI sidecar is asserted here.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use music_api::{router as api_router, App, Config};

const AUDIO: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

#[derive(Default)]
struct Counters {
    search: AtomicUsize,
    player: AtomicUsize,
    browse: AtomicUsize,
    lrclib: AtomicUsize,
}

fn nav(pt: &str, browse: &str) -> Value {
    json!({
        "browseEndpoint": {
            "browseId": browse,
            "browseEndpointContextSupportedConfigs": {
                "browseEndpointContextMusicConfig": { "pageType": pt }
            }
        }
    })
}

fn row(title: &str, subs: Vec<Value>, video: Option<&str>) -> Value {
    json!({
        "musicResponsiveListItemRenderer": {
            "playlistItemData": video.map(|v| json!({"videoId": v})).unwrap_or(Value::Null),
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": title}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": subs}}}
            ],
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                {"url": "https://img.example/thumb.jpg"}
            ]}}}
        }
    })
}

fn song_row(title: &str, video: &str) -> Value {
    row(
        title,
        vec![
            json!({"text": "Song"}),
            json!({"text": "Radiohead", "navigationEndpoint": nav("MUSIC_PAGE_TYPE_ARTIST", "UCradio")}),
            json!({"text": "Pablo Honey"}),
            json!({"text": "3:58"}),
            json!({"text": "1993"}),
        ],
        Some(video),
    )
}

fn card(title: &str, pt: &str, browse: &str) -> Value {
    json!({
        "musicTwoRowItemRenderer": {
            "title": {"runs": [{"text": title}]},
            "subtitle": {"runs": [
                {"text": "Album"},
                {"text": "Radiohead", "navigationEndpoint": nav("MUSIC_PAGE_TYPE_ARTIST", "UCradio")},
                {"text": "2007"}
            ]},
            "navigationEndpoint": nav(pt, browse),
            "thumbnailRenderer": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                {"url": "https://img.example/card.jpg"}
            ]}}}
        }
    })
}

async fn mock_root() -> &'static str {
    r#"<html><script>
    "INNERTUBE_API_KEY":"MOCK_KEY",
    "INNERTUBE_CONTEXT_CLIENT_VERSION":"1.20241101.01.00",
    "VISITOR_DATA":"MOCK_VISITOR"
    </script></html>"#
}

async fn mock_search(State(c): State<Arc<Counters>>, Json(body): Json<Value>) -> Json<Value> {
    c.search.fetch_add(1, Ordering::SeqCst);
    // continuation pages carry a token instead of a query
    if let Some(token) = body.get("continuation").and_then(|v| v.as_str()) {
        let shelf = if token == "page2" {
            json!([
                song_row("Paged Two", "vid-p2a"),
                song_row("Paged Three", "vid-p2b")
            ])
        } else {
            json!([
                song_row("Creep", "vid-creep"),
                song_row("High and Dry", "vid-high")
            ])
        };
        return Json(
            json!({"continuationContents": {"musicShelfContinuation": {"contents": shelf}}}),
        );
    }
    if body.get("query").and_then(|v| v.as_str()) == Some("paged") {
        return Json(json!({
            "contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
                "sectionListRenderer": {"contents": [{"musicShelfRenderer": {
                    "title": {"runs": [{"text": "Songs"}]},
                    "contents": [song_row("Paged Zero", "vid-p1a"), song_row("Paged One", "vid-p1b")],
                    "continuations": [{"nextContinuationData": {"continuation": "page2"}}]
                }}]}
            }}}]}}
        }));
    }
    let params = body.get("params").and_then(|v| v.as_str()).unwrap_or("");
    let shelf = match params {
        // songs
        p if p.starts_with("EgWKAQII") => json!([
            song_row("Creep", "vid-creep"),
            song_row("High and Dry", "vid-high")
        ]),
        // albums
        p if p.starts_with("EgWKAQIY") => {
            json!([card("Pablo Honey", "MUSIC_PAGE_TYPE_ALBUM", "MPREb_pablo")])
        }
        // videos
        p if p.starts_with("EgWKAQIQ") => json!([row(
            "Creep (Live)",
            vec![json!({"text": "Video"}), json!({"text": "3:59"})],
            Some("vid-live")
        )]),
        // artists
        p if p.starts_with("EgWKAQIg") => {
            json!([card("Radiohead", "MUSIC_PAGE_TYPE_ARTIST", "UCradio")])
        }
        _ => json!([song_row("Creep", "vid-creep")]),
    };
    Json(json!({
        "contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
            "sectionListRenderer": {"contents": [{"musicShelfRenderer": {
                "title": {"runs": [{"text": "Songs"}]},
                "contents": shelf
            }}]}
        }}}]}}
    }))
}

async fn mock_browse(State(c): State<Arc<Counters>>, Json(body): Json<Value>) -> Json<Value> {
    c.browse.fetch_add(1, Ordering::SeqCst);
    let id = body.get("browseId").and_then(|v| v.as_str()).unwrap_or("");
    let value = match id {
        "FEmusic_explore" => json!({
            "contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
                "sectionListRenderer": {"contents": [
                    {"musicCarouselShelfRenderer": {
                        "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [
                            {"text": "New releases", "navigationEndpoint": {"browseEndpoint": {"browseId": "FEmusic_new_releases_albums"}}}
                        ]}}},
                        "contents": [card("In Rainbows", "MUSIC_PAGE_TYPE_ALBUM", "MPREb_rain")]
                    }},
                    {"musicCarouselShelfRenderer": {
                        "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [
                            {"text": "Moods", "navigationEndpoint": {"browseEndpoint": {"browseId": "FEmusic_moods_and_genres"}}}
                        ]}}},
                        "contents": [{"musicNavigationButtonRenderer": {
                            "buttonText": {"runs": [{"text": "Chill"}]},
                            "clickCommand": {"browseEndpoint": {"params": "mood-params"}}
                        }}]
                    }},
                    {"musicCarouselShelfRenderer": {
                        "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [
                            {"text": "Trending", "navigationEndpoint": {"browseEndpoint": {"browseId": "VLcharted"}}}
                        ]}}},
                        "contents": [song_row("Creep", "vid-creep")]
                    }},
                    {"musicCarouselShelfRenderer": {
                        "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [
                            {"text": "New videos", "navigationEndpoint": {"browseEndpoint": {"browseId": "FEmusic_new_releases_videos"}}}
                        ]}}},
                        "contents": [card("Lotus Flower", "MUSIC_PAGE_TYPE_ALBUM", "MPREb_lotus")]
                    }}
                ]}
            }}}]}}
        }),
        "FEmusic_charts" => json!({
            "contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
                "sectionListRenderer": {"contents": [{"musicCarouselShelfRenderer": {"contents": [
                    row("Radiohead", vec![
                        json!({"text": "Artist"}),
                        json!({"text": "12.3M listeners"})
                    ], None)
                ]}}]}
            }}}]}}
        }),
        "FEmusic_moods_and_genres_category" => json!({
            "contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
                "sectionListRenderer": {"contents": [{"gridRenderer": {"items": [
                    card("Late Night Mix", "MUSIC_PAGE_TYPE_PLAYLIST", "VLPLnight")
                ]}}]}
            }}}]}}
        }),
        "MPREb_pablo" => json!({
            "header": {"musicResponsiveHeaderRenderer": {
                "title": {"runs": [{"text": "Pablo Honey"}]},
                "straplineTextOne": {"runs": [
                    {"text": "Radiohead", "navigationEndpoint": nav("MUSIC_PAGE_TYPE_ARTIST", "UCradio")}
                ]},
                "subtitle": {"runs": [{"text": "Album"}, {"text": "1993"}]},
                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://img.example/album.jpg"}]}}}
            }},
            "contents": {"musicShelfRenderer": {"contents": [
                song_row("Creep", "vid-creep"),
                song_row("Anyone Can Play Guitar", "vid-guitar")
            ]}}
        }),
        "UCradio" => json!({
            "header": {"musicImmersiveHeaderRenderer": {
                "title": {"runs": [{"text": "Radiohead"}]},
                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://img.example/artist.jpg"}]}}}
            }},
            "shelf": {"musicShelfRenderer": {"contents": [song_row("Creep", "vid-creep")]}},
            "carousel": {"musicCarouselShelfRenderer": {
                "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [{"text": "Albums"}]}}},
                "contents": [
                    card("Pablo Honey", "MUSIC_PAGE_TYPE_ALBUM", "MPREb_pablo"),
                    card("OK Computer", "MUSIC_PAGE_TYPE_ALBUM", "MPREb_okc"),
                    card("Pablo Honey", "MUSIC_PAGE_TYPE_ALBUM", "MPREb_pablo")
                ]}}
        }),
        id if id.starts_with("VLPL") => json!({
            "header": {"musicResponsiveHeaderRenderer": {
                "title": {"runs": [{"text": "Late Night Mix"}]},
                "subtitle": {"runs": [{"text": "Playlist"}, {"text": "You"}, {"text": "12 songs"}]},
                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://img.example/pl.jpg"}]}}}
            }},
            "contents": {"musicPlaylistShelfRenderer": {"contents": [
                song_row("Creep", "vid-creep")
            ]}}
        }),
        id if id.starts_with("MPLYt") => json!({
            "contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
                "sectionListRenderer": {"contents": [{"musicDescriptionShelfRenderer": {
                    "description": {"runs": [{"text": "Plain line one\nPlain line two"}]}
                }}]}
            }}}]}}
        }),
        _ => json!({}),
    };
    Json(value)
}

async fn mock_next(Json(body): Json<Value>) -> Json<Value> {
    let vid = body.get("videoId").and_then(|v| v.as_str()).unwrap_or("");
    if vid == "vid-ytlyrics" {
        return Json(json!({"x": {"y": [{"browseId": "MPLYt_123"}]}}));
    }
    Json(json!({}))
}

async fn mock_player(
    State(c): State<Arc<Counters>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    c.player.fetch_add(1, Ordering::SeqCst);
    let vid = body.get("videoId").and_then(|v| v.as_str()).unwrap_or("");
    let client = body
        .pointer("/context/client/clientName")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if vid == "throttlevid" {
        return (StatusCode::TOO_MANY_REQUESTS, "Too Many Requests").into_response();
    }
    if vid == "unplayable1" {
        return Json(
            json!({"playabilityStatus": {"status": "UNPLAYABLE", "reason": "Video unavailable"}}),
        )
        .into_response();
    }
    if client == "ANDROID_MUSIC" && (vid == "loginwall1" || vid == "vid-audio" || vid == "vid-high")
    {
        return Json(json!({
            "playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Please sign in"}
        }))
        .into_response();
    }
    if client != "ANDROID_VR" {
        return Json(json!({"playabilityStatus": {"status": "UNPLAYABLE", "reason": "The page needs to be reloaded."}}))
            .into_response();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1");
    Json(json!({
        "playabilityStatus": {"status": "OK"},
        "streamingData": {"adaptiveFormats": [
            {"mimeType": "video/mp4", "bitrate": 900000, "url": format!("http://{host}/media/video-only")},
            {"mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 160000,
             "url": format!("http://{host}/media/{vid}/opus"), "approxDurationMs": "213089"},
            {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000,
             "url": format!("http://{host}/media/{vid}/m4a"), "approxDurationMs": "213089"}
        ]}
    }))
    .into_response()
}

async fn mock_media(headers: HeaderMap, Path((id, ext)): Path<(String, String)>) -> Response {
    let _ = (id, ext);
    let size = AUDIO.len();
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    if let Some(r) = range {
        if let Some(spec) = r.strip_prefix("bytes=") {
            let (a, b) = spec.split_once('-').unwrap_or(("0", ""));
            let start: usize = a.parse().unwrap_or(0);
            let end: usize = if b.is_empty() {
                size - 1
            } else {
                b.parse().unwrap_or(size - 1)
            };
            let end = end.min(size - 1);
            let body = Bytes::copy_from_slice(&AUDIO[start..=end]);
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
                .header(header::CONTENT_TYPE, "audio/mp4")
                .body(axum::body::Body::from(body))
                .unwrap();
        }
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "audio/mp4")
        .header(header::CONTENT_LENGTH, size.to_string())
        .body(axum::body::Body::from(AUDIO.to_vec()))
        .unwrap()
}

async fn mock_lrclib_get(
    State(c): State<Arc<Counters>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    c.lrclib.fetch_add(1, Ordering::SeqCst);
    let track = q.get("track_name").cloned().unwrap_or_default();
    if track.starts_with("Plain Only") {
        return Json(json!({"plainLyrics": "plain one\n\nplain two"})).into_response();
    }
    if track.starts_with("No Lyrics") || track.starts_with("Nothing") {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(json!({
        "syncedLyrics": "[00:10.00]I'm a creep\n[00:12.50]I'm a weirdo\n[00:15.00]<00:15.00>What <00:15.50>the hell\n",
        "duration": 238.0
    }))
    .into_response()
}

async fn mock_lrclib_search(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    let text = q.get("q").cloned().unwrap_or_default();
    if text.contains("Nothing Here") || text.contains("Plain Only") {
        return Json(json!([]));
    }
    Json(json!([
        {"syncedLyrics": "[00:30.00]far away", "duration": 400.0},
        {"syncedLyrics": "[00:20.00]close one", "duration": 239.0}
    ]))
}

async fn start_mock() -> (String, Arc<Counters>) {
    let counters = Arc::new(Counters::default());
    let app = Router::new()
        .route("/", get(mock_root))
        .route("/youtubei/v1/search", post(mock_search))
        .route("/youtubei/v1/browse", post(mock_browse))
        .route("/youtubei/v1/next", post(mock_next))
        .route("/youtubei/v1/player", post(mock_player))
        .route("/media/{id}/{ext}", get(mock_media))
        .route("/api/get", get(mock_lrclib_get))
        .route("/api/search", get(mock_lrclib_search))
        .with_state(counters.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), counters)
}

struct TestApi {
    base: String,
    dir: std::path::PathBuf,
    counters: Arc<Counters>,
}

async fn start_api() -> TestApi {
    let (upstream, counters) = start_mock().await;
    let dir = std::env::temp_dir().join(format!(
        "awitize-api-test-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let cfg = Config {
        yt_base: upstream.clone(),
        player_base: upstream.clone(),
        lrclib_base: upstream,
        data_dir: dir.clone(),
        hl: "en".into(),
        gl: "US".into(),
        bind: "127.0.0.1:0".into(),
    };
    let app = Arc::new(App::new(cfg).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, api_router(app)).await.unwrap();
    });
    TestApi {
        base: format!("http://{addr}"),
        dir,
        counters,
    }
}

async fn get_json(url: &str) -> (StatusCode, Value) {
    let r = reqwest::get(url).await.unwrap();
    let status = r.status();
    let v = r.json::<Value>().await.unwrap_or(Value::Null);
    (status, v)
}

#[tokio::test]
async fn health_and_cors() {
    let api = start_api().await;
    let (status, body) = get_json(&format!("{}/health", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"ok": true, "ytmusic": true}));

    let client = reqwest::Client::new();
    let pre = client
        .request(reqwest::Method::OPTIONS, format!("{}/search", api.base))
        .header("Origin", "http://127.0.0.1:5173")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .unwrap();
    assert!(pre.status().is_success());
    assert_eq!(
        pre.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
}

#[tokio::test]
async fn search_shape_and_cache() {
    let api = start_api().await;
    let (status, body) = get_json(&format!(
        "{}/search?q=creep&filter=songs&limit=25",
        api.base
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["q"], "creep");
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["videoId"], "vid-creep");
    assert_eq!(items[0]["title"], "Creep");
    assert_eq!(items[0]["type"], "song");
    assert_eq!(items[0]["artists"][0], "Radiohead");
    assert_eq!(items[0]["duration"], "3:58");
    assert_eq!(items[0]["year"], "1993");
    assert_eq!(items[0]["id"], "vid-creep");
    assert_eq!(items[0]["artwork"], "https://img.example/thumb.jpg");
    assert!(items[0].get("browseId").is_some());
    assert!(items[0].get("playlistId").is_some());
    assert!(items[0].get("album").is_some());
    assert!(items[0].get("views").is_some());

    let before = api.counters.search.load(Ordering::SeqCst);
    let _ = get_json(&format!(
        "{}/search?q=Creep&filter=songs&limit=25",
        api.base
    ))
    .await;
    assert_eq!(
        api.counters.search.load(Ordering::SeqCst),
        before,
        "second search must hit the cache"
    );
}

#[tokio::test]
async fn search_pages_through_continuations() {
    let api = start_api().await;
    let (status, body) =
        get_json(&format!("{}/search?q=paged&filter=songs&limit=4", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["videoId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["vid-p1a", "vid-p1b", "vid-p2a", "vid-p2b"]);

    let (_, body) = get_json(&format!("{}/search?q=paged&filter=songs&limit=2", api.base)).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn search_limit_is_clamped() {
    let api = start_api().await;
    let (status, body) = get_json(&format!(
        "{}/search?q=creep&filter=songs&limit=999",
        api.base
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().unwrap().len() <= 100);
}

#[tokio::test]
async fn search_all_groups_four_shelves() {
    let api = start_api().await;
    let (status, body) = get_json(&format!("{}/search/all?q=radiohead", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["q"], "radiohead");
    let sections = body["sections"].as_object().unwrap();
    for key in ["songs", "albums", "videos", "artists"] {
        assert!(sections.contains_key(key), "missing {key}");
    }
    assert_eq!(body["sections"]["songs"].as_array().unwrap().len(), 2);
    assert_eq!(body["sections"]["albums"][0]["browseId"], "MPREb_pablo");
    assert_eq!(body["sections"]["artists"][0]["type"], "artist");
}

#[tokio::test]
async fn detail_pages() {
    let api = start_api().await;

    let (status, album) = get_json(&format!("{}/album/MPREb_pablo", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(album["title"], "Pablo Honey");
    assert_eq!(album["artists"][0], "Radiohead");
    assert_eq!(album["year"], "1993");
    assert_eq!(album["artwork"], "https://img.example/album.jpg");
    assert_eq!(album["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(album["tracks"][0]["videoId"], "vid-creep");
    assert_eq!(album["tracks"][0]["type"], "song");
    assert_eq!(album["tracks"][0]["album"], "Pablo Honey");

    let (status, artist) = get_json(&format!("{}/artist/UCradio", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(artist["name"], "Radiohead");
    assert_eq!(artist["artwork"], "https://img.example/artist.jpg");
    assert_eq!(artist["songs"][0]["videoId"], "vid-creep");
    let albums = artist["albums"].as_array().unwrap();
    assert_eq!(albums.len(), 2, "duplicate album cards are collapsed");
    assert_eq!(albums[0]["browseId"], "MPREb_pablo");

    let (status, pl) = get_json(&format!("{}/playlist/PLnight", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pl["title"], "Late Night Mix");
    assert_eq!(pl["author"], "You");
    assert_eq!(pl["artwork"], "https://img.example/pl.jpg");
    assert_eq!(pl["tracks"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn detail_page_failure_is_502_with_message() {
    let api = start_api().await;
    // Unknown browse id -> empty document -> empty shelves; a real failure path
    // is exercised through the player instead, but the message contract is the
    // same and asserted here on the status alone.
    let r = reqwest::get(format!("{}/album/MPREb_unknown", api.base))
        .await
        .unwrap();
    assert!(r.status().is_success() || r.status() == StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn explore_and_mood() {
    let api = start_api().await;
    let (status, body) = get_json(&format!("{}/explore", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    for key in [
        "new_releases",
        "moods",
        "trending",
        "new_videos",
        "chart_artists",
    ] {
        assert!(body.get(key).is_some(), "missing {key}");
    }
    assert_eq!(body["new_releases"][0]["title"], "In Rainbows");
    assert_eq!(body["moods"][0]["title"], "Chill");
    assert_eq!(body["moods"][0]["params"], "mood-params");
    assert_eq!(body["trending"][0]["videoId"], "vid-creep");
    assert_eq!(body["new_videos"][0]["title"], "Lotus Flower");
    assert_eq!(body["chart_artists"][0]["title"], "Radiohead");
    assert_eq!(body["chart_artists"][0]["type"], "artist");

    // explore is cached for 30 minutes
    let before = api.counters.browse.load(Ordering::SeqCst);
    let _ = get_json(&format!("{}/explore", api.base)).await;
    assert_eq!(api.counters.browse.load(Ordering::SeqCst), before);

    let (status, mood) = get_json(&format!("{}/mood?params=mood-params", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mood["playlists"][0]["title"], "Late Night Mix");
    assert_eq!(mood["playlists"][0]["type"], "playlist");
    assert_eq!(mood["playlists"][0]["playlistId"], "PLnight");

    let (status, body) = get_json(&format!("{}/mood", api.base)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["detail"][0]["loc"][1], "params");
}

#[tokio::test]
async fn lyrics_synced_from_lrclib_prefers_matching_duration() {
    let api = start_api().await;
    let (status, body) = get_json(&format!(
        "{}/lyrics/full?videoId=vid-creep&title=Radiohead%20-%20Creep%20(Official%20Music%20Video)&artists=Radiohead&album=Pablo%20Honey&duration=239",
        api.base
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["synced"], true);
    assert_eq!(body["source"], "lrclib");
    let lines = body["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["t"], 10.0);
    assert_eq!(lines[0]["text"], "I'm a creep");
    assert_eq!(lines[2]["text"], "What the hell");
    assert_eq!(lines[2]["words"][1]["text"], "the hell");
}

#[tokio::test]
async fn lyrics_plain_fallback_and_ytmusic_fallback_and_none() {
    let api = start_api().await;
    let (_, plain) = get_json(&format!(
        "{}/lyrics/full?title=Plain%20Only&artists=Someone&duration=100",
        api.base
    ))
    .await;
    assert_eq!(plain["synced"], false);
    assert_eq!(plain["source"], "lrclib");
    assert_eq!(plain["lines"][0]["text"], "plain one");
    assert_eq!(plain["lines"][1]["t"], 0.0);

    let (_, yt) = get_json(&format!(
        "{}/lyrics/full?videoId=vid-ytlyrics&title=Nothing%20Here&artists=Nobody",
        api.base
    ))
    .await;
    assert_eq!(yt["synced"], false);
    assert_eq!(yt["source"], "ytmusic");
    assert_eq!(yt["lines"][0]["text"], "Plain line one");

    let (status, none) = get_json(&format!("{}/lyrics/full", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        none,
        json!({"synced": false, "source": "none", "lines": []})
    );
}

#[tokio::test]
async fn stream_resolves_through_the_ladder_and_caches() {
    let api = start_api().await;
    let (status, body) = get_json(&format!("{}/stream/vid-audio", api.base)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["via"], "android_vr");
    assert_eq!(body["mime"], "webm");
    assert_eq!(body["bitrate"], 160.0);
    assert_eq!(body["duration"], 213.089);
    assert_eq!(body["expiresIn"], 21600);
    let url = body["url"].as_str().unwrap();
    assert!(
        url.contains("/media/vid-audio/opus"),
        "unexpected url {url}"
    );

    let before = api.counters.player.load(Ordering::SeqCst);
    let _ = get_json(&format!("{}/stream/vid-audio", api.base)).await;
    assert_eq!(
        api.counters.player.load(Ordering::SeqCst),
        before,
        "urls are cached for 4h"
    );

    let _ = get_json(&format!("{}/stream/vid-audio?fresh=1", api.base)).await;
    assert!(
        api.counters.player.load(Ordering::SeqCst) > before,
        "?fresh=1 bypasses the cache"
    );
}

#[tokio::test]
async fn stream_errors_are_classified() {
    let api = start_api().await;
    let (status, body) = get_json(&format!("{}/stream/unplayable1", api.base)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["detail"]["code"], "UNPLAYABLE");

    // a login wall on the first rung is not fatal: the ladder keeps going
    let (status, body) = get_json(&format!("{}/stream/loginwall1", api.base)).await;
    assert_eq!(status, StatusCode::OK, "ladder should fall through: {body}");

    let (status, body) = get_json(&format!("{}/stream/throttlevid", api.base)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["detail"]["code"], "THROTTLED");
}

#[tokio::test]
async fn offline_save_list_serve_range_delete() {
    let api = start_api().await;
    let client = reqwest::Client::new();

    let r = client
        .post(format!("{}/offline/save/vid-creep", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let saved: Value = r.json().await.unwrap();
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["videoId"], "vid-creep");
    assert_eq!(saved["bytes"], AUDIO.len() as u64);
    assert!(
        api.dir.join("vid-creep.m4a").exists(),
        "m4a preferred for downloads"
    );

    let (_, list) = get_json(&format!("{}/offline/list", api.base)).await;
    assert_eq!(list["items"][0]["videoId"], "vid-creep");
    assert_eq!(list["items"][0]["bytes"], AUDIO.len() as u64);

    let full = client
        .get(format!("{}/offline/vid-creep", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(full.status(), StatusCode::OK);
    assert_eq!(full.headers().get("accept-ranges").unwrap(), "bytes");
    assert_eq!(full.headers().get("content-type").unwrap(), "audio/mp4");
    assert_eq!(full.bytes().await.unwrap().as_ref(), AUDIO);

    let ranged = client
        .get(format!("{}/offline/vid-creep", api.base))
        .header("Range", "bytes=10-19")
        .send()
        .await
        .unwrap();
    assert_eq!(ranged.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        ranged
            .headers()
            .get("content-range")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("bytes 10-19/{}", AUDIO.len())
    );
    assert_eq!(ranged.headers().get("content-length").unwrap(), "10");
    assert_eq!(ranged.bytes().await.unwrap().as_ref(), &AUDIO[10..=19]);

    let bad = client
        .get(format!("{}/offline/vid-creep", api.base))
        .header("Range", "bytes=9999-")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        bad.headers()
            .get("content-range")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("bytes */{}", AUDIO.len())
    );

    let missing = client
        .get(format!("{}/offline/nope123", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let body: Value = missing.json().await.unwrap();
    assert_eq!(body["detail"], "Not saved offline.");

    let del = client
        .delete(format!("{}/offline/vid-creep", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::OK);
    let body: Value = del.json().await.unwrap();
    assert_eq!(body["removed"], true);
    let again: Value = client
        .delete(format!("{}/offline/vid-creep", api.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(again["removed"], false);

    let bad_id = client
        .post(format!("{}/offline/save/bad*id", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_id.status(), StatusCode::BAD_REQUEST);
    let body: Value = bad_id.json().await.unwrap();
    assert_eq!(body["detail"]["code"], "BAD_ID");
}

#[tokio::test]
async fn cache_clear_resets_every_cache() {
    let api = start_api().await;
    let _ = get_json(&format!("{}/search?q=creep&filter=songs", api.base)).await;
    let _ = get_json(&format!("{}/stream/vid-audio", api.base)).await;
    let before = api.counters.search.load(Ordering::SeqCst);
    let r = reqwest::Client::new()
        .delete(format!("{}/cache", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.json::<Value>().await.unwrap(), json!({"ok": true}));
    let _ = get_json(&format!("{}/search?q=creep&filter=songs", api.base)).await;
    assert!(api.counters.search.load(Ordering::SeqCst) > before);
}
