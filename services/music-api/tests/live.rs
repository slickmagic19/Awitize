// Live checks against real YouTube Music / LRCLIB. Ignored by default so the
// suite stays hermetic; run with `cargo test --test live -- --ignored`.

use std::sync::Arc;

use music_api::{router as api_router, App, Config};
use serde_json::Value;

struct Live {
    base: String,
    dir: std::path::PathBuf,
}

async fn start() -> Live {
    let dir = std::env::temp_dir().join(format!("awitize-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = Config {
        yt_base: "https://music.youtube.com".into(),
        player_base: "https://www.youtube.com".into(),
        lrclib_base: "https://lrclib.net".into(),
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
    Live {
        base: format!("http://{addr}"),
        dir,
    }
}

async fn get(base: &str, path: &str) -> Value {
    let r = reqwest::get(format!("{base}{path}")).await.unwrap();
    let status = r.status();
    let text = r.text().await.unwrap_or_default();
    assert!(status.is_success(), "{path} -> {status}: {text}");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path} not JSON ({e}): {text}"))
}

#[tokio::test]
#[ignore]
async fn live_search_details_explore_stream_lyrics() {
    let api = start().await;

    // search + normalization
    let songs = get(
        &api.base,
        "/search?q=radiohead%20creep&filter=songs&limit=5",
    )
    .await;
    let items = songs["items"].as_array().expect("items");
    assert!(!items.is_empty(), "no songs for a canonical query");
    let first = &items[0];
    assert_eq!(first["type"], "song");
    assert!(first["videoId"].as_str().is_some());
    assert!(first["title"].as_str().is_some());
    assert!(first["artists"]
        .as_array()
        .map(|a| !a.is_empty())
        .unwrap_or(false));
    let video_id = first["videoId"].as_str().unwrap().to_string();
    let title = first["title"].as_str().unwrap().to_string();
    let artist = first["artists"][0].as_str().unwrap().to_string();
    let duration = first["duration"].as_str().unwrap_or("240").to_string();
    println!("song: {title} / {artist} / {duration} / {video_id}");

    // grouped search
    let all = get(&api.base, "/search/all?q=radiohead").await;
    for key in ["songs", "albums", "videos", "artists"] {
        assert!(all["sections"][key].is_array(), "missing section {key}");
    }
    assert!(!all["sections"]["albums"].as_array().unwrap().is_empty());

    // album detail
    let album_id = all["sections"]["albums"][0]["browseId"]
        .as_str()
        .expect("album browseId");
    let album = get(&api.base, &format!("/album/{album_id}")).await;
    assert!(album["title"].as_str().is_some());
    let tracks = album["tracks"].as_array().unwrap();
    assert!(!tracks.is_empty(), "album had no tracks");
    assert!(tracks[0]["videoId"].as_str().is_some());

    // artist detail
    let artist_id = all["sections"]["artists"][0]["browseId"]
        .as_str()
        .expect("artist browseId");
    let artist_j = get(&api.base, &format!("/artist/{artist_id}")).await;
    assert!(artist_j["name"].as_str().is_some());
    assert!(!artist_j["songs"].as_array().unwrap().is_empty());

    // explore + mood
    let explore = get(&api.base, "/explore").await;
    assert!(!explore["new_releases"].as_array().unwrap().is_empty());
    let moods = explore["moods"].as_array().unwrap();
    assert!(!moods.is_empty(), "no moods");
    let params = moods[0]["params"].as_str().unwrap();
    let mood = get(&api.base, &format!("/mood?params={}", urlencode(params))).await;
    assert!(!mood["playlists"].as_array().unwrap().is_empty());

    // playlist detail from the first mood playlist
    let pid = mood["playlists"][0]["playlistId"]
        .as_str()
        .expect("playlistId");
    let pl = get(&api.base, &format!("/playlist/{pid}")).await;
    assert!(pl["title"].as_str().is_some());
    assert!(!pl["tracks"].as_array().unwrap().is_empty());

    // stream resolve
    let stream = get(&api.base, &format!("/stream/{video_id}")).await;
    let url = stream["url"].as_str().expect("stream url");
    assert!(url.starts_with("https://"), "bad stream url {url}");
    assert!(!stream["via"].as_str().unwrap().is_empty());
    println!(
        "stream via {} ({:?}, {:?}kbps)",
        stream["via"], stream["mime"], stream["bitrate"]
    );

    // lyrics (synced or plain, but never an error)
    let lyrics = get(
        &api.base,
        &format!(
            "/lyrics/full?videoId={video_id}&title={}&artists={}&album=&duration={}",
            urlencode(&title),
            urlencode(&artist),
            duration
                .split(':')
                .fold(0i64, |acc, p| acc * 60 + p.parse::<i64>().unwrap_or(0))
        ),
    )
    .await;
    println!(
        "lyrics source: {} synced: {}",
        lyrics["source"], lyrics["synced"]
    );
    assert!(lyrics["lines"].is_array());
    assert!(["lrclib", "ytmusic", "none"].contains(&lyrics["source"].as_str().unwrap()));

    let _ = std::fs::remove_dir_all(&api.dir);
}

#[tokio::test]
#[ignore]
async fn live_offline_roundtrip() {
    let api = start().await;
    let songs = get(
        &api.base,
        "/search?q=radiohead%20creep&filter=songs&limit=3",
    )
    .await;
    let video_id = songs["items"][0]["videoId"].as_str().unwrap().to_string();
    let client = reqwest::Client::new();

    let saved: Value = client
        .post(format!("{}/offline/save/{video_id}", api.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["saved"], true);
    let bytes = saved["bytes"].as_u64().unwrap();
    assert!(bytes > 100_000, "suspiciously small download: {bytes}");

    let list = get(&api.base, "/offline/list").await;
    assert!(list["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["videoId"] == video_id.as_str()));

    let ranged = client
        .get(format!("{}/offline/{video_id}", api.base))
        .header("Range", "bytes=0-1023")
        .send()
        .await
        .unwrap();
    assert_eq!(ranged.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(ranged.bytes().await.unwrap().len(), 1024);

    let del: Value = client
        .delete(format!("{}/offline/{video_id}", api.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(del["removed"], true);
    let _ = std::fs::remove_dir_all(&api.dir);
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
