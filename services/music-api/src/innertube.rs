// YouTube Music metadata over InnerTube — the same endpoint family ytmusicapi
// talks to (WEB_REMIX on music.youtube.com). Parsing is deliberately
// layout-tolerant: known paths first, then a bounded tree scan, so a renderer
// reshuffle degrades gracefully instead of breaking search.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::jsonx::{find_all, find_str_prefix, path, path_str, text_of, thumb_url, Step};
use crate::model::{
    AlbumDetail, AlbumTrack, ArtistDetail, Explore, Item, LyricLine, Mood, PlaylistDetail,
};

const UA_DESKTOP: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:88.0) Gecko/20100101 Firefox/88.0";
const FALLBACK_KEY: &str = "AIzaSyC9XL3ZjWddXya6X74dJoCTL-WEYFDNX30";

pub const PAGE_TYPE_ALBUM: &str = "MUSIC_PAGE_TYPE_ALBUM";
pub const PAGE_TYPE_ARTIST: &str = "MUSIC_PAGE_TYPE_ARTIST";
pub const PAGE_TYPE_PLAYLIST: &str = "MUSIC_PAGE_TYPE_PLAYLIST";
pub const PAGE_TYPE_AUDIOBOOK: &str = "MUSIC_PAGE_TYPE_AUDIOBOOK";

const GROUP_ORDER: [&str; 7] = [
    "Songs",
    "Videos",
    "Albums & singles",
    "Artists",
    "Playlists",
    "Episodes",
    "Audiobooks",
];

const TYPE_WORDS: [&str; 16] = [
    "song",
    "songs",
    "video",
    "videos",
    "album",
    "albums",
    "single",
    "ep",
    "playlist",
    "artist",
    "music video",
    "live",
    "audiobook",
    "podcast",
    "episode",
    "profile",
];

fn re(pattern: &'static str) -> &'static Regex {
    static CACHE: OnceLock<std::sync::Mutex<BTreeMap<&'static str, &'static Regex>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(BTreeMap::new()));
    let mut guard = cache.lock().unwrap();
    guard
        .entry(pattern)
        .or_insert_with(|| Box::leak(Box::new(Regex::new(pattern).unwrap())));
    guard[pattern]
}

pub fn duration_re() -> &'static Regex {
    re(r"^\d{1,2}:\d{2}(?::\d{2})?$")
}

pub fn year_re() -> &'static Regex {
    re(r"^(19|20)\d{2}$")
}

pub fn views_re() -> &'static Regex {
    re(r"(?i)([\d.,]+\s*(views|plays|listeners))")
}

pub fn count_re() -> &'static Regex {
    re(r"(?i)^([\d,]+)\s+(songs?|tracks?|items?|videos?)$")
}

fn s(k: &'static str) -> Step<'static> {
    Step::Key(k)
}

fn today_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    format!("{y:04}{m:02}{d:02}")
}

// Howard Hinnant's days -> civil date.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[derive(Clone, Debug)]
struct ClientCfg {
    key: String,
    version: String,
    visitor: Option<String>,
}

#[derive(Clone)]
pub struct InnerTube {
    http: reqwest::Client,
    base: String,
    hl: String,
    gl: String,
    cfg: std::sync::Arc<RwLock<Option<ClientCfg>>>,
}

impl InnerTube {
    pub fn new(http: reqwest::Client, base: impl Into<String>, hl: &str, gl: &str) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
            hl: hl.to_string(),
            gl: gl.to_string(),
            cfg: std::sync::Arc::new(RwLock::new(None)),
        }
    }

    async fn config(&self) -> ClientCfg {
        if let Some(c) = self.cfg.read().await.clone() {
            return c;
        }
        let mut key = FALLBACK_KEY.to_string();
        let mut version = format!("1.{}.01.00", today_stamp());
        let mut visitor = None;
        let url = format!("{}/", self.base);
        if let Ok(resp) = self
            .http
            .get(&url)
            .header("User-Agent", UA_DESKTOP)
            .header("Accept", "*/*")
            .timeout(Duration::from_secs(15))
            .send()
            .await
        {
            if let Ok(html) = resp.text().await {
                for (pat, target) in [
                    (r#""INNERTUBE_API_KEY":"([^"]+)""#, 0),
                    (r#""INNERTUBE_CONTEXT_CLIENT_VERSION":"([^"]+)""#, 1),
                    (r#""VISITOR_DATA":"([^"]+)""#, 2),
                ] {
                    if let Some(caps) = re(pat).captures(&html) {
                        let val = caps.get(1).map(|m| m.as_str().to_string());
                        match target {
                            0 => key = val.unwrap_or(key),
                            1 => version = val.unwrap_or(version),
                            _ => visitor = val,
                        }
                    }
                }
            }
        }
        let cfg = ClientCfg {
            key,
            version,
            visitor,
        };
        *self.cfg.write().await = Some(cfg.clone());
        cfg
    }

    fn client_json(&self, c: &ClientCfg) -> Value {
        json!({
            "clientName": "WEB_REMIX",
            "clientVersion": c.version,
            "hl": self.hl,
            "gl": self.gl,
        })
    }

    async fn post(&self, endpoint: &str, body: &Value) -> Result<Value, String> {
        let c = self.config().await;
        let mut last = "empty response from YouTube Music".to_string();
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            let url = format!(
                "{}/youtubei/v1/{}?prettyPrint=false&alt=json&key={}",
                self.base, endpoint, c.key
            );
            let mut req = self
                .http
                .post(&url)
                .header("User-Agent", UA_DESKTOP)
                .header("Accept", "*/*")
                .header("Origin", &self.base)
                .header("X-YouTube-Client-Name", "67")
                .header("X-YouTube-Client-Version", &c.version)
                .timeout(Duration::from_secs(20))
                .json(body);
            if let Some(v) = &c.visitor {
                req = req.header("X-Goog-Visitor-Id", v);
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    match resp.text().await {
                        Ok(text) => {
                            if !status.is_success() {
                                last = format!("YouTube Music returned HTTP {}", status.as_u16());
                                continue;
                            }
                            match serde_json::from_str::<Value>(&text) {
                                Ok(v) => return Ok(v),
                                Err(e) => last = format!("bad JSON from YouTube Music: {e}"),
                            }
                        }
                        Err(e) => last = format!("YouTube Music read failed: {e}"),
                    }
                }
                Err(e) => last = e.to_string(),
            }
        }
        Err(last)
    }

    fn browse_body(&self, c: &ClientCfg, browse_id: &str, params: Option<&str>) -> Value {
        let mut body = json!({
            "context": { "client": self.client_json(c), "user": {} },
            "browseId": browse_id,
        });
        if let Some(p) = params {
            body["params"] = json!(p);
        }
        body
    }

    async fn browse(&self, browse_id: &str, params: Option<&str>) -> Result<Value, String> {
        let c = self.config().await;
        let body = self.browse_body(&c, browse_id, params);
        self.post("browse", &body).await
    }

    pub async fn search(
        &self,
        q: &str,
        filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Item>, String> {
        let c = self.config().await;
        let mut items: Vec<Item> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut body = json!({
            "context": { "client": self.client_json(&c), "user": {} },
            "query": q,
        });
        if let Some(p) = filter.and_then(filter_params) {
            body["params"] = json!(p);
        }
        let mut root = self.post("search", &body).await?;

        // A filtered search is one shelf that pages through `continuations`;
        // walk them so "Show more" (limit up to 100) behaves like the sidecar.
        let mut pages = 0;
        loop {
            let fresh = if pages == 0 && filter.is_none() {
                search_sections(&root)
                    .into_iter()
                    .flat_map(|s| s.items)
                    .collect()
            } else {
                page_items(&root)
            };
            let mut added = 0;
            for it in fresh {
                let key = format!(
                    "{}|{}|{}",
                    it.kind.clone().unwrap_or_default(),
                    it.id.clone().unwrap_or_default(),
                    it.title.clone().unwrap_or_default()
                );
                if it.title.is_none() && it.browse_id.is_none() && it.video_id.is_none() {
                    continue;
                }
                if seen.insert(key) {
                    items.push(it);
                    added += 1;
                }
            }
            pages += 1;
            if items.len() >= limit || pages >= 6 || added == 0 {
                break;
            }
            let token = match continuation_token(&root) {
                Some(t) => t,
                None => break,
            };
            root = self
                .post("search", &json!({ "context": { "client": self.client_json(&c), "user": {} }, "continuation": token }))
                .await?;
        }
        items.truncate(limit);
        Ok(items)
    }

    pub async fn album(&self, browse_id: &str) -> Result<AlbumDetail, String> {
        let root = self.browse(browse_id, None).await?;
        Ok(album_from_root(&root))
    }

    pub async fn artist(&self, browse_id: &str) -> Result<ArtistDetail, String> {
        let root = self.browse(browse_id, None).await?;
        Ok(artist_from_root(&root))
    }

    pub async fn playlist(&self, pid: &str) -> Result<PlaylistDetail, String> {
        let browse_id = if pid.starts_with("VL") {
            pid.to_string()
        } else {
            format!("VL{pid}")
        };
        let root = self.browse(&browse_id, None).await?;
        Ok(playlist_from_root(&root))
    }

    pub async fn explore_root(&self) -> Value {
        self.browse("FEmusic_explore", None)
            .await
            .unwrap_or(Value::Null)
    }

    pub async fn explore(&self, country: &str) -> Explore {
        let (raw, chart_artists) = tokio::join!(self.explore_root(), self.chart_artists(country));
        explore_payload(&raw, chart_artists)
    }

    pub async fn chart_artists(&self, country: &str) -> Vec<Item> {
        let c = self.config().await;
        let body = json!({
            "context": { "client": self.client_json(&c), "user": {} },
            "browseId": "FEmusic_charts",
            "formData": { "selectedValues": [country] },
        });
        let root = match self.post("browse", &body).await {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };
        for section in single_column_sections(&root) {
            let car = match section.get("musicCarouselShelfRenderer") {
                Some(c) => c,
                None => continue,
            };
            let items = match car.get("contents").and_then(|v| v.as_array()) {
                Some(a) if !a.is_empty() => a,
                _ => continue,
            };
            if items
                .iter()
                .any(|i| i.get("musicResponsiveListItemRenderer").is_none())
            {
                continue;
            }
            let rows: Vec<Item> = items.iter().filter_map(parse_row).collect();
            if !rows.is_empty() {
                return rows;
            }
        }
        Vec::new()
    }

    pub async fn mood(&self, params: &str) -> Result<Vec<Item>, String> {
        let root = self
            .browse("FEmusic_moods_and_genres_category", Some(params))
            .await?;
        let mut out: Vec<Item> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let push = |out: &mut Vec<Item>, seen: &mut HashSet<String>, it: Option<Item>| {
            if let Some(it) = it {
                let key = it
                    .playlist_id
                    .clone()
                    .or_else(|| it.browse_id.clone())
                    .or_else(|| it.title.clone())
                    .unwrap_or_default();
                if seen.insert(key) {
                    out.push(it);
                }
            }
        };
        for section in single_column_sections(&root) {
            for key in [
                "gridRenderer",
                "musicCarouselShelfRenderer",
                "musicImmersiveCarouselShelfRenderer",
            ] {
                if let Some(items) = section
                    .get(key)
                    .and_then(|r| r.get("items").or_else(|| r.get("contents")))
                    .and_then(|v| v.as_array())
                {
                    for el in items {
                        push(&mut out, &mut seen, parse_card(el).map(as_playlist));
                    }
                }
            }
        }
        if out.is_empty() {
            for el in find_all(&root, "musicTwoRowItemRenderer", 12, 48) {
                if let Some(c) = full_card(el) { push(&mut out, &mut seen, Some(as_playlist(c))) }
            }
        }
        Ok(out)
    }

    // Plain-text lyrics fallback (ytmusicapi `get_watch_playlist` + `get_lyrics`).
    pub async fn ytmusic_lyrics(&self, video_id: &str) -> Option<Vec<LyricLine>> {
        let c = self.config().await;
        let body = json!({
            "context": { "client": self.client_json(&c), "user": {} },
            "videoId": video_id,
        });
        let watch = self.post("next", &body).await.ok()?;
        let lyrics_id = find_str_prefix(&watch, "MPLYt", 20)?.to_string();
        let root = self.browse(&lyrics_id, None).await.ok()?;
        let mut text = String::new();
        for shelf in find_all(&root, "musicDescriptionShelfRenderer", 12, 4) {
            if let Some(desc) = shelf.get("description") {
                if let Some(t) = text_of(desc) {
                    text = t;
                    break;
                }
            }
        }
        if text.is_empty() {
            if let Some(desc) = path(&root, &[s("contents"), s("description")]).and_then(text_of) {
                text = desc;
            }
        }
        let lines: Vec<LyricLine> = text
            .split('\n')
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.trim().is_empty())
            .map(|l| LyricLine {
                t: 0.0,
                text: l.to_string(),
                words: None,
            })
            .collect();
        if lines.is_empty() {
            None
        } else {
            Some(lines)
        }
    }
}

pub fn filter_params(filter: &str) -> Option<&'static str> {
    Some(match filter {
        "songs" => "EgWKAQIIAWoMEA4QChADEAQQCRAF",
        "videos" => "EgWKAQIQAWoMEA4QChADEAQQCRAF",
        "albums" => "EgWKAQIYAWoMEA4QChADEAQQCRAF",
        "artists" => "EgWKAQIgAWoMEA4QChADEAQQCRAF",
        "playlists" => "Eg-KAQwIABAAGAAgACgBMABqChAEEAMQCRAFEAo%3D",
        _ => return None,
    })
}

pub const ALL_FILTERS: [&str; 4] = ["songs", "albums", "videos", "artists"];

// ---- run/card/row parsing ---------------------------------------------------

struct Run {
    text: String,
    nav: Option<Value>,
}

impl Run {
    fn page_type(&self) -> Option<String> {
        self.nav.as_ref().and_then(|n| {
            path_str(
                n,
                &[
                    s("browseEndpoint"),
                    s("browseEndpointContextSupportedConfigs"),
                    s("browseEndpointContextMusicConfig"),
                    s("pageType"),
                ],
            )
        })
    }

    fn browse_id(&self) -> Option<String> {
        self.nav
            .as_ref()
            .and_then(|n| path_str(n, &[s("browseEndpoint"), s("browseId")]))
    }

    fn watch_video_id(&self) -> Option<String> {
        self.nav
            .as_ref()
            .and_then(|n| path_str(n, &[s("watchEndpoint"), s("videoId")]))
    }

    fn is_channel(&self) -> bool {
        self.browse_id()
            .map(|b| b.starts_with("UC"))
            .unwrap_or(false)
    }
}

fn runs_from(el: Option<&Value>, flex_column: bool) -> Vec<Run> {
    let steps: &[Step] = if flex_column {
        &[
            s("musicResponsiveListItemFlexColumnRenderer"),
            s("text"),
            s("runs"),
        ]
    } else {
        &[s("runs")]
    };
    let v = el.and_then(|e| path(e, steps));
    let arr = match v.and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .filter_map(|r| {
            let text = path_str(r, &[s("text")])?;
            Some(Run {
                text,
                nav: r
                    .as_object()
                    .and_then(|o| o.get("navigationEndpoint"))
                    .cloned(),
            })
        })
        .collect()
}

fn fixed_runs_from(body: &Value) -> Vec<Run> {
    let arr = match body.get("fixedColumns").and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .filter_map(|c| {
            path_str(
                c,
                &[
                    s("musicResponsiveListItemFixedColumnRenderer"),
                    s("text"),
                    s("runs"),
                    Step::Idx(0),
                    s("text"),
                ],
            )
        })
        .map(|text| Run { text, nav: None })
        .collect()
}

fn subtitle_runs(el: Option<&Value>) -> Vec<Run> {
    let arr = match path(el.unwrap_or(&Value::Null), &[s("subtitle"), s("runs")])
        .and_then(|v| v.as_array())
    {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .filter_map(|r| {
            let text = path_str(r, &[s("text")])?;
            Some(Run {
                text,
                nav: r
                    .as_object()
                    .and_then(|o| o.get("navigationEndpoint"))
                    .cloned(),
            })
        })
        .collect()
}

fn type_word(runs: &[Run]) -> Option<String> {
    runs.iter()
        .find(|r| r.nav.is_none())
        .map(|r| r.text.trim().to_lowercase())
        .filter(|t| TYPE_WORDS.contains(&t.as_str()))
}

fn distinct(v: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in v {
        if !out.contains(x) {
            out.push(x.clone());
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

fn artist_runs(all: &[Run]) -> Vec<&Run> {
    let artist: Vec<&Run> = all
        .iter()
        .filter(|r| r.page_type().as_deref() == Some(PAGE_TYPE_ARTIST))
        .collect();
    if artist.is_empty() {
        all.iter().filter(|r| r.is_channel()).collect()
    } else {
        artist
    }
}

fn kind_for(
    page_type: Option<&str>,
    kind_word: Option<&str>,
    video_id: Option<&str>,
) -> Option<String> {
    match page_type {
        Some(PAGE_TYPE_ALBUM) => Some(match kind_word {
            Some("single") => "single".to_string(),
            Some("ep") => "ep".to_string(),
            _ => "album".to_string(),
        }),
        Some(PAGE_TYPE_ARTIST) => Some("artist".to_string()),
        Some(PAGE_TYPE_PLAYLIST) => Some("playlist".to_string()),
        Some(PAGE_TYPE_AUDIOBOOK) => Some("audiobook".to_string()),
        _ => kind_word
            .map(|k| k.to_string())
            .or_else(|| video_id.map(|_| "song".to_string())),
    }
}

fn group_for(kind: Option<&str>) -> Option<&'static str> {
    Some(match kind {
        Some("song") => "Songs",
        Some("video") => "Videos",
        Some("album") | Some("single") | Some("ep") => "Albums & singles",
        Some("artist") => "Artists",
        Some("playlist") => "Playlists",
        Some("episode") => "Episodes",
        Some("audiobook") => "Audiobooks",
        _ => return None,
    })
}

fn finish(it: Item) -> Option<Item> {
    if it.title.is_none() && it.browse_id.is_none() && it.video_id.is_none() {
        return None;
    }
    Some(it)
}

fn with_id(mut it: Item) -> Item {
    it.id = it.video_id.clone().or_else(|| it.browse_id.clone());
    it
}

// `musicResponsiveListItemRenderer` -> Item (search rows, album/playlist tracks).
pub fn parse_row(el: &Value) -> Option<Item> {
    let body = el.get("musicResponsiveListItemRenderer")?;
    let cols = body.get("flexColumns").and_then(|v| v.as_array());
    let col0 = runs_from(cols.and_then(|c| c.first()), true);
    let col1 = runs_from(cols.and_then(|c| c.get(1)), true);
    let col2 = runs_from(cols.and_then(|c| c.get(2)), true);
    let all_after: Vec<Run> = col1.into_iter().chain(col2).collect();

    let title = col0
        .first()
        .map(|r| r.text.trim().to_string())
        .filter(|t| !t.is_empty());
    let kind_word = type_word(&all_after);
    let aruns = artist_runs(&all_after);
    let artists = distinct(&aruns.iter().map(|r| r.text.clone()).collect::<Vec<_>>(), 4);
    let album_run = all_after
        .iter()
        .find(|r| r.page_type().as_deref() == Some(PAGE_TYPE_ALBUM));
    // Track rows keep the running time in `fixedColumns`, not the flex columns.
    let fixed = fixed_runs_from(body);
    let meta: Vec<&Run> = all_after.iter().chain(fixed.iter()).collect();
    let duration = meta
        .iter()
        .find(|r| duration_re().is_match(&r.text))
        .map(|r| r.text.clone());
    let year = meta
        .iter()
        .find(|r| year_re().is_match(&r.text))
        .map(|r| r.text.clone());
    let views = meta
        .iter()
        .find(|r| views_re().is_match(&r.text))
        .map(|r| r.text.clone())
        .or_else(|| {
            meta.iter()
                .find(|r| count_re().is_match(&r.text))
                .map(|r| r.text.clone())
        });

    let video_id = path_str(body, &[s("playlistItemData"), s("videoId")])
        .or_else(|| {
            path_str(
                body,
                &[
                    s("overlay"),
                    s("musicItemThumbnailOverlayRenderer"),
                    s("content"),
                    s("musicPlayButtonRenderer"),
                    s("playNavigationEndpoint"),
                    s("watchEndpoint"),
                    s("videoId"),
                ],
            )
        })
        .or_else(|| {
            path_str(
                body,
                &[s("navigationEndpoint"), s("watchEndpoint"), s("videoId")],
            )
        })
        .or_else(|| col0.iter().find_map(|r| r.watch_video_id()))
        .or_else(|| all_after.iter().find_map(|r| r.watch_video_id()));

    let browse_id = path_str(
        body,
        &[s("navigationEndpoint"), s("browseEndpoint"), s("browseId")],
    );
    let page_type = path_str(
        body,
        &[
            s("navigationEndpoint"),
            s("browseEndpoint"),
            s("browseEndpointContextSupportedConfigs"),
            s("browseEndpointContextMusicConfig"),
            s("pageType"),
        ],
    );
    let kind = kind_for(
        page_type.as_deref(),
        kind_word.as_deref(),
        video_id.as_deref(),
    );
    let playlist_id = match (&page_type, &browse_id) {
        (Some(pt), Some(b)) if pt == PAGE_TYPE_PLAYLIST && b.starts_with("VL") => {
            Some(b[2..].to_string())
        }
        _ => path_str(
            body,
            &[s("navigationEndpoint"), s("watchEndpoint"), s("playlistId")],
        ),
    };

    finish(with_id(Item {
        id: None,
        kind,
        title,
        artists,
        album: album_run.map(|r| r.text.clone()),
        duration,
        year,
        artwork: body.get("thumbnail").and_then(thumb_url),
        video_id,
        browse_id,
        playlist_id,
        views,
    }))
}

fn full_card(card: &Value) -> Option<Item> {
    let c = card.get("musicTwoRowItemRenderer")?;
    let title = path_str(c, &[s("title"), s("runs"), Step::Idx(0), s("text")])
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())?;
    let subs = subtitle_runs(Some(c));
    let aruns: Vec<&Run> = {
        let a: Vec<&Run> = subs
            .iter()
            .filter(|r| r.page_type().as_deref() == Some(PAGE_TYPE_ARTIST) || r.is_channel())
            .collect();
        a
    };
    let artists = distinct(&aruns.iter().map(|r| r.text.clone()).collect::<Vec<_>>(), 4);
    let year = subs
        .iter()
        .find(|r| year_re().is_match(&r.text))
        .map(|r| r.text.clone());
    let item_count = subs
        .iter()
        .find(|r| count_re().is_match(&r.text))
        .map(|r| r.text.clone());
    let kind_word = type_word(&subs);

    let browse_id = path_str(
        c,
        &[s("navigationEndpoint"), s("browseEndpoint"), s("browseId")],
    );
    let page_type = path_str(
        c,
        &[
            s("navigationEndpoint"),
            s("browseEndpoint"),
            s("browseEndpointContextSupportedConfigs"),
            s("browseEndpointContextMusicConfig"),
            s("pageType"),
        ],
    );
    let video_id = path_str(
        c,
        &[
            s("overlay"),
            s("musicItemThumbnailOverlayRenderer"),
            s("content"),
            s("musicPlayButtonRenderer"),
            s("playNavigationEndpoint"),
            s("watchEndpoint"),
            s("videoId"),
        ],
    )
    .or_else(|| {
        path_str(
            c,
            &[s("navigationEndpoint"), s("watchEndpoint"), s("videoId")],
        )
    });
    let mut playlist_id = path_str(
        c,
        &[
            s("navigationEndpoint"),
            s("watchPlaylistEndpoint"),
            s("playlistId"),
        ],
    )
    .or_else(|| {
        path_str(
            c,
            &[
                s("thumbnailOverlay"),
                s("musicItemThumbnailOverlayRenderer"),
                s("content"),
                s("musicPlayButtonRenderer"),
                s("playNavigationEndpoint"),
                s("watchEndpoint"),
                s("playlistId"),
            ],
        )
    });
    if playlist_id.is_none() {
        if let (Some(PAGE_TYPE_PLAYLIST), Some(b)) = (page_type.as_deref(), browse_id.as_deref()) {
            if let Some(stripped) = b.strip_prefix("VL") {
                playlist_id = Some(stripped.to_string());
            }
        }
    }
    let kind = kind_for(
        page_type.as_deref(),
        kind_word.as_deref(),
        video_id.as_deref(),
    );

    finish(with_id(Item {
        id: None,
        kind,
        title: Some(title),
        artists,
        album: None,
        duration: None,
        year,
        artwork: thumb_url(c),
        video_id,
        browse_id,
        playlist_id,
        views: item_count,
    }))
}

fn parse_card(el: &Value) -> Option<Item> {
    full_card(el)
}

fn as_playlist(mut it: Item) -> Item {
    it.kind = Some("playlist".to_string());
    it
}

fn parse_top_card(card: &Value) -> Option<Item> {
    let title = path_str(card, &[s("title"), s("runs"), Step::Idx(0), s("text")])
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())?;
    let subs = subtitle_runs(Some(card));
    let kind_word = subs
        .iter()
        .map(|r| r.text.trim().to_lowercase())
        .find(|t| TYPE_WORDS.contains(&t.as_str()));
    let nav = card.get("onTap");
    let browse_id = nav.and_then(|n| path_str(n, &[s("browseEndpoint"), s("browseId")]));
    let page_type = nav.and_then(|n| {
        path_str(
            n,
            &[
                s("browseEndpoint"),
                s("browseEndpointContextSupportedConfigs"),
                s("browseEndpointContextMusicConfig"),
                s("pageType"),
            ],
        )
    });
    let video_id = nav.and_then(|n| path_str(n, &[s("watchEndpoint"), s("videoId")]));
    let kind = match page_type.as_deref() {
        Some(PAGE_TYPE_ALBUM) => Some(kind_word.clone().unwrap_or_else(|| "album".to_string())),
        Some(PAGE_TYPE_ARTIST) => Some("artist".to_string()),
        Some(PAGE_TYPE_PLAYLIST) => Some("playlist".to_string()),
        Some(PAGE_TYPE_AUDIOBOOK) => Some("audiobook".to_string()),
        _ => kind_word.or_else(|| video_id.as_ref().map(|_| "song".to_string())),
    }?;
    let playlist_id = if page_type.as_deref() == Some(PAGE_TYPE_PLAYLIST) {
        browse_id
            .as_ref()
            .map(|b| b.trim_start_matches("VL").to_string())
    } else {
        nav.and_then(|n| path_str(n, &[s("watchEndpoint"), s("playlistId")]))
    };
    finish(with_id(Item {
        id: None,
        kind: Some(kind),
        title: Some(title),
        artists: Vec::new(),
        album: None,
        duration: None,
        year: None,
        artwork: thumb_url(card),
        video_id,
        browse_id,
        playlist_id,
        views: None,
    }))
}

pub struct Section {
    pub title: Option<String>,
    pub items: Vec<Item>,
}

fn shelves_from(root: &Value) -> Vec<&Value> {
    let list = path(
        root,
        &[
            s("contents"),
            s("tabbedSearchResultsRenderer"),
            s("tabs"),
            Step::Idx(0),
            s("tabRenderer"),
            s("content"),
            s("sectionListRenderer"),
            s("contents"),
        ],
    )
    .or_else(|| {
        path(
            root,
            &[s("contents"), s("sectionListRenderer"), s("contents")],
        )
    });
    let list = match list.and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return find_all(root, "musicShelfRenderer", 10, 12),
    };
    let mut out: Vec<&Value> = Vec::new();
    for entry in list {
        if let Some(shelf) = entry.get("musicShelfRenderer") {
            out.push(shelf);
        }
        if let Some(isr) = entry.get("itemSectionRenderer") {
            if let Some(inner) = isr.get("contents").and_then(|v| v.as_array()) {
                for el in inner {
                    if let Some(shelf) = el.get("musicShelfRenderer") {
                        out.push(shelf);
                    }
                }
            }
        }
    }
    if out.is_empty() {
        out = find_all(root, "musicShelfRenderer", 10, 12);
    }
    out
}

// The signed-out "All" tab carries no musicShelfRenderer at all: one top-result
// card followed by flat itemSections holding bare rows.
fn all_tab_sections(root: &Value, limit: usize) -> Vec<Section> {
    let list = match path(
        root,
        &[
            s("contents"),
            s("tabbedSearchResultsRenderer"),
            s("tabs"),
            Step::Idx(0),
            s("tabRenderer"),
            s("content"),
            s("sectionListRenderer"),
            s("contents"),
        ],
    )
    .and_then(|v| v.as_array())
    {
        Some(a) => a,
        None => return Vec::new(),
    };
    let mut top: Vec<Item> = Vec::new();
    let mut groups: BTreeMap<&'static str, Vec<Item>> = BTreeMap::new();
    for entry in list {
        if let Some(card) = entry.get("musicCardShelfRenderer") {
            if let Some(t) = parse_top_card(card) {
                top.push(t);
            }
        }
        let section = match entry.get("itemSectionRenderer") {
            Some(s) => s,
            None => continue,
        };
        let inner = match section.get("contents").and_then(|v| v.as_array()) {
            Some(a) => a,
            None => continue,
        };
        for el in inner {
            let t = match parse_row(el) {
                Some(t) => t,
                None => continue,
            };
            if t.title.is_none() && t.browse_id.is_none() && t.video_id.is_none() {
                continue;
            }
            if let Some(key) = group_for(t.kind.as_deref()) {
                groups.entry(key).or_default().push(t);
            }
        }
    }
    let mut out: Vec<Section> = Vec::new();
    if !top.is_empty() {
        out.push(Section {
            title: Some("Top result".to_string()),
            items: top,
        });
    }
    for name in GROUP_ORDER {
        if let Some(mut items) = groups.remove(name) {
            items.truncate(limit);
            out.push(Section {
                title: Some(name.to_string()),
                items,
            });
        }
    }
    out
}

fn continuation_token(root: &Value) -> Option<String> {
    for key in ["nextContinuationData", "continuationCommand"] {
        for hit in find_all(root, key, 16, 2) {
            if let Some(t) = hit
                .get("continuation")
                .or_else(|| hit.get("token"))
                .and_then(|v| v.as_str())
            {
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

// Items of one result page: a fresh shelf, or a continuation page's shelf.
fn page_items(root: &Value) -> Vec<Item> {
    if let Some(cont) = path(root, &[s("continuationContents")]) {
        for key in ["musicShelfContinuation", "musicPlaylistShelfContinuation"] {
            if let Some(contents) = path(cont, &[s(key), s("contents")]).and_then(|v| v.as_array())
            {
                return contents
                    .iter()
                    .filter_map(|el| parse_row(el).or_else(|| full_card(el)))
                    .collect();
            }
        }
    }
    let mut out: Vec<Item> = Vec::new();
    for shelf in shelves_from(root) {
        if let Some(contents) = shelf.get("contents").and_then(|v| v.as_array()) {
            for el in contents {
                if let Some(it) = parse_row(el).or_else(|| full_card(el)) {
                    out.push(it);
                }
            }
        }
    }
    out
}

pub fn search_sections(root: &Value) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for shelf in shelves_from(root) {
        let list = match shelf.get("contents").and_then(|v| v.as_array()) {
            Some(a) => a,
            None => continue,
        };
        let items: Vec<Item> = list
            .iter()
            .filter_map(|el| parse_row(el).or_else(|| full_card(el)))
            .filter(|i| i.title.is_some() && (i.video_id.is_some() || i.browse_id.is_some()))
            .collect();
        if items.is_empty() {
            continue;
        }
        let title = path_str(shelf, &[s("title"), s("runs"), Step::Idx(0), s("text")]);
        out.push(Section { title, items });
    }
    if out.is_empty() {
        out = all_tab_sections(root, 40);
    }
    out
}

fn single_column_sections(root: &Value) -> Vec<&Value> {
    let list = path(
        root,
        &[
            s("contents"),
            s("singleColumnBrowseResultsRenderer"),
            s("tabs"),
            Step::Idx(0),
            s("tabRenderer"),
            s("content"),
            s("sectionListRenderer"),
            s("contents"),
        ],
    )
    .and_then(|v| v.as_array());
    match list {
        Some(a) => a.iter().collect(),
        None => Vec::new(),
    }
}

fn best_track_shelf(shelves: Vec<&Value>) -> Option<Vec<Item>> {
    let mut best: Option<Vec<Item>> = None;
    for shelf in shelves {
        let items: Vec<Item> = match shelf.get("contents").and_then(|v| v.as_array()) {
            Some(a) => a.iter().filter_map(parse_row).collect(),
            None => continue,
        };
        if !items.iter().any(|i| i.video_id.is_some()) {
            continue;
        }
        if best.as_ref().map(|b| items.len() > b.len()).unwrap_or(true) {
            best = Some(items);
        }
    }
    best
}

fn header_of<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(h) = find_all(root, key, 12, 6).first() {
            return Some(*h);
        }
    }
    None
}

fn album_from_root(root: &Value) -> AlbumDetail {
    let header = header_of(
        root,
        &["musicResponsiveHeaderRenderer", "musicDetailHeaderRenderer"],
    );
    let title = header
        .and_then(|h| path_str(h, &[s("title"), s("runs"), Step::Idx(0), s("text")]))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Album".to_string());

    let strapline: Vec<Run> = header
        .map(|h| runs_from(path(h, &[s("straplineTextOne")]), false))
        .unwrap_or_default();
    let subtitle: Vec<Run> = header.map(|h| subtitle_runs(Some(h))).unwrap_or_default();
    let meta: Vec<&Run> = if !strapline.is_empty() {
        subtitle.iter().collect()
    } else {
        subtitle.iter().skip(1).collect()
    };

    let mut artist_names: Vec<String> = strapline
        .iter()
        .chain(meta.iter().copied())
        .filter(|r| r.page_type().as_deref() == Some(PAGE_TYPE_ARTIST) || r.is_channel())
        .map(|r| r.text.clone())
        .collect();
    artist_names = distinct(&artist_names, 3);
    let year = subtitle
        .iter()
        .find(|r| year_re().is_match(&r.text))
        .map(|r| r.text.clone());
    let artwork = header.and_then(thumb_url);

    let mut shelves: Vec<&Value> = find_all(root, "musicShelfRenderer", 12, 12);
    shelves.extend(find_all(root, "musicPlaylistShelfRenderer", 12, 6));
    let tracks: Vec<AlbumTrack> = best_track_shelf(shelves)
        .unwrap_or_default()
        .into_iter()
        .map(|t| AlbumTrack {
            video_id: t.video_id,
            title: t.title,
            artists: t.artists,
            album: t.album.or_else(|| Some(title.clone())),
            duration: t.duration,
            artwork: t.artwork.or_else(|| artwork.clone()),
            kind: Some("song".to_string()),
        })
        .collect();

    AlbumDetail {
        title: Some(title),
        artists: artist_names,
        year,
        artwork,
        tracks,
    }
}

fn artist_from_root(root: &Value) -> ArtistDetail {
    let header = header_of(
        root,
        &["musicImmersiveHeaderRenderer", "musicVisualHeaderRenderer"],
    );
    let name = header
        .and_then(|h| path_str(h, &[s("title"), s("runs"), Step::Idx(0), s("text")]))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Artist".to_string());
    let artwork = header.and_then(thumb_url);

    let shelves = find_all(root, "musicShelfRenderer", 12, 10);
    let songs = best_track_shelf(shelves).unwrap_or_default();

    let mut albums: Vec<Item> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for carousel in find_all(root, "musicCarouselShelfRenderer", 12, 20) {
        // The artist page carries "Albums", "Singles and EPs" and "Live albums"
        // shelves; the sidecar surfaced the album shelf only.
        let shelf_title = path_str(
            carousel,
            &[
                s("header"),
                s("musicCarouselShelfBasicHeaderRenderer"),
                s("title"),
                s("runs"),
                Step::Idx(0),
                s("text"),
            ],
        )
        .unwrap_or_default()
        .to_lowercase();
        if !shelf_title.contains("album") {
            continue;
        }
        let items = match carousel.get("contents").and_then(|v| v.as_array()) {
            Some(a) => a,
            None => continue,
        };
        for item in items {
            if let Some(it) = parse_card(item) {
                if matches!(
                    it.kind.as_deref(),
                    Some("album") | Some("single") | Some("ep")
                ) {
                    let key = it
                        .browse_id
                        .clone()
                        .or_else(|| it.title.clone())
                        .unwrap_or_default();
                    if seen.insert(key) {
                        albums.push(it);
                    }
                }
            }
        }
    }

    ArtistDetail {
        name: Some(name),
        artwork,
        songs,
        albums,
    }
}

fn playlist_from_root(root: &Value) -> PlaylistDetail {
    let header = header_of(
        root,
        &["musicResponsiveHeaderRenderer", "musicDetailHeaderRenderer"],
    );
    let title = header
        .and_then(|h| path_str(h, &[s("title"), s("runs"), Step::Idx(0), s("text")]))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Playlist".to_string());
    let artwork = header.and_then(thumb_url);
    let subtitle = header.map(|h| subtitle_runs(Some(h))).unwrap_or_default();
    let author = subtitle
        .iter()
        .map(|r| r.text.trim().to_string())
        .find(|t| {
            !t.is_empty()
                // separator-only runs ("•") sit between the chips
                && t.chars().any(|c| c.is_alphanumeric())
                && !TYPE_WORDS.contains(&t.to_lowercase().as_str())
                && !year_re().is_match(t)
                && !duration_re().is_match(t)
                && !count_re().is_match(t)
                && !views_re().is_match(t)
                && !re(r"^[\d,]+\s").is_match(t)
        });

    let mut shelves: Vec<&Value> = find_all(root, "musicPlaylistShelfRenderer", 12, 6);
    shelves.extend(find_all(root, "musicShelfRenderer", 12, 10));
    let tracks: Vec<Item> = best_track_shelf(shelves)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.video_id.is_some())
        .map(|mut t| {
            if t.artwork.is_none() {
                t.artwork = artwork.clone();
            }
            t
        })
        .collect();

    PlaylistDetail {
        title: Some(title),
        artwork,
        author,
        tracks,
    }
}

pub fn explore_payload(raw: &Value, chart_artists: Vec<Item>) -> Explore {
    let sections = single_column_sections(raw);
    let fallback = || find_all(raw, "musicCarouselShelfRenderer", 8, 20);
    let sections: Vec<&Value> = if sections.is_empty() {
        fallback()
    } else {
        sections
    };

    let mut new_releases: Vec<Item> = Vec::new();
    let mut moods: Vec<Mood> = Vec::new();
    let mut trending: Vec<Item> = Vec::new();
    let mut new_videos: Vec<Item> = Vec::new();

    for section in sections {
        let car = match section.get("musicCarouselShelfRenderer") {
            Some(c) => c,
            None => continue,
        };
        let shelf_id = path_str(
            car,
            &[
                s("header"),
                s("musicCarouselShelfBasicHeaderRenderer"),
                s("title"),
                s("runs"),
                Step::Idx(0),
                s("navigationEndpoint"),
                s("browseEndpoint"),
                s("browseId"),
            ],
        );
        let contents = match car.get("contents").and_then(|v| v.as_array()) {
            Some(a) => a,
            None => continue,
        };
        match shelf_id.as_deref() {
            Some("FEmusic_new_releases_albums") => {
                new_releases = contents.iter().filter_map(parse_card).collect()
            }
            Some("FEmusic_moods_and_genres") => {
                moods = contents.iter().filter_map(parse_mood).collect()
            }
            Some("FEmusic_new_releases_videos") => {
                new_videos = contents.iter().filter_map(parse_card).collect()
            }
            Some(id) if id.starts_with("VL") => {
                let rows: Vec<Item> = contents.iter().filter_map(parse_row).collect();
                if !rows.is_empty() {
                    trending = rows;
                }
            }
            _ => {}
        }
    }

    Explore {
        new_releases,
        moods,
        trending,
        new_videos,
        chart_artists,
    }
}

fn parse_mood(el: &Value) -> Option<Mood> {
    let title = path_str(
        el,
        &[
            s("musicNavigationButtonRenderer"),
            s("buttonText"),
            s("runs"),
            Step::Idx(0),
            s("text"),
        ],
    )?;
    let params = path_str(
        el,
        &[
            s("musicNavigationButtonRenderer"),
            s("clickCommand"),
            s("browseEndpoint"),
            s("params"),
        ],
    )?;
    Some(Mood {
        title: Some(title),
        params: Some(params),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nav_page_type(pt: &str, browse: &str) -> Value {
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
                    {"url": "t1"}, {"url": "t2"}
                ]}}}
            }
        })
    }

    #[test]
    fn parses_song_row() {
        let el = row(
            "Creep",
            vec![
                json!({"text": "Song"}),
                json!({"text": "Radiohead", "navigationEndpoint": nav_page_type(PAGE_TYPE_ARTIST, "UCradio")}),
                json!({"text": "Pablo Honey"}),
                json!({"text": "3:58"}),
                json!({"text": "1993"}),
                json!({"text": "1,234,567 views"}),
            ],
            None,
        );
        let it = parse_row(&el).unwrap();
        assert_eq!(it.title.as_deref(), Some("Creep"));
        assert_eq!(it.kind.as_deref(), Some("song"));
        assert_eq!(it.artists, vec!["Radiohead".to_string()]);
        assert_eq!(it.album, None);
        assert_eq!(it.duration.as_deref(), Some("3:58"));
        assert_eq!(it.year.as_deref(), Some("1993"));
        assert_eq!(it.views.as_deref(), Some("1,234,567 views"));
        assert_eq!(it.artwork.as_deref(), Some("t2"));
        assert_eq!(it.id, None);
    }

    #[test]
    fn parses_playlist_row_and_strips_vl() {
        let el = row(
            "Chill Mix",
            vec![
                json!({"text": "Playlist"}),
                json!({"text": "12 songs"}),
                json!({"text": "You", "navigationEndpoint": nav_page_type(PAGE_TYPE_ARTIST, "UCme")}),
            ],
            None,
        );
        let mut el = el;
        el["musicResponsiveListItemRenderer"]["navigationEndpoint"] =
            nav_page_type(PAGE_TYPE_PLAYLIST, "VLPL123");
        let it = parse_row(&el).unwrap();
        assert_eq!(it.kind.as_deref(), Some("playlist"));
        assert_eq!(it.browse_id.as_deref(), Some("VLPL123"));
        assert_eq!(it.playlist_id.as_deref(), Some("PL123"));
        assert_eq!(it.id.as_deref(), Some("VLPL123"));
        assert_eq!(it.views.as_deref(), Some("12 songs"));
    }

    #[test]
    fn reads_duration_from_fixed_columns() {
        let el = json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": {"videoId": "t_DXZOQ1WV0"},
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "I Want None of This"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "981K plays"}]}}}
                ],
                "fixedColumns": [
                    {"musicResponsiveListItemFixedColumnRenderer": {"text": {"runs": [{"text": "3:14"}]}}}
                ]
            }
        });
        let it = parse_row(&el).unwrap();
        assert_eq!(it.duration.as_deref(), Some("3:14"));
        // "981K plays" does not match the sidecar's views pattern either
        assert_eq!(it.views, None);
        assert_eq!(it.video_id.as_deref(), Some("t_DXZOQ1WV0"));
    }

    #[test]
    fn parses_card() {
        let card = json!({
            "musicTwoRowItemRenderer": {
                "title": {"runs": [{"text": "In Rainbows"}]},
                "subtitle": {"runs": [
                    {"text": "Album"},
                    {"text": "Radiohead", "navigationEndpoint": nav_page_type(PAGE_TYPE_ARTIST, "UCradio")},
                    {"text": "2007"}
                ]},
                "navigationEndpoint": nav_page_type(PAGE_TYPE_ALBUM, "MPREb_1"),
                "thumbnailRenderer": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "art"}]}}}
            }
        });
        let it = parse_card(&card).unwrap();
        assert_eq!(it.kind.as_deref(), Some("album"));
        assert_eq!(it.title.as_deref(), Some("In Rainbows"));
        assert_eq!(it.browse_id.as_deref(), Some("MPREb_1"));
        assert_eq!(it.year.as_deref(), Some("2007"));
        assert_eq!(it.artists, vec!["Radiohead".to_string()]);
        assert_eq!(it.artwork.as_deref(), Some("art"));
    }

    #[test]
    fn album_root_builds_tracks() {
        let root = json!({
            "header": {"musicResponsiveHeaderRenderer": {
                "title": {"runs": [{"text": "Pablo Honey"}]},
                "straplineTextOne": {"runs": [
                    {"text": "Radiohead", "navigationEndpoint": nav_page_type(PAGE_TYPE_ARTIST, "UCradio")}
                ]},
                "subtitle": {"runs": [{"text": "Album"}, {"text": "1993"}]},
                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "a"}]}}}
            }},
            "contents": {"musicShelfRenderer": {"contents": [
                row("Creep", vec![json!({"text": "3:58"})], Some("vid1")),
                row("Anyone Can Play Guitar", vec![json!({"text": "3:37"})], Some("vid2"))
            ]}}
        });
        let a = album_from_root(&root);
        assert_eq!(a.title.as_deref(), Some("Pablo Honey"));
        assert_eq!(a.artists, vec!["Radiohead".to_string()]);
        assert_eq!(a.year.as_deref(), Some("1993"));
        assert_eq!(a.tracks.len(), 2);
        assert_eq!(a.tracks[0].album.as_deref(), Some("Pablo Honey"));
        assert_eq!(a.tracks[0].kind.as_deref(), Some("song"));
        assert_eq!(a.tracks[1].artwork.as_deref(), Some("t2"));
    }

    #[test]
    fn playlist_author_ignores_year_chips() {
        let root = json!({
            "header": {"musicResponsiveHeaderRenderer": {
                "title": {"runs": [{"text": "Radiohead Playlist"}]},
                "subtitle": {"runs": [{"text": "Playlist"}, {"text": " • "}, {"text": "2026"}]},
                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "a"}]}}}
            }},
            "contents": {"musicPlaylistShelfRenderer": {"contents": [
                row("Creep", vec![json!({"text": "3:58"})], Some("vid1"))
            ]}}
        });
        let p = playlist_from_root(&root);
        assert_eq!(p.title.as_deref(), Some("Radiohead Playlist"));
        assert_eq!(p.author, None);
        assert_eq!(p.tracks.len(), 1);
        assert_eq!(p.tracks[0].artwork.as_deref(), Some("t2"));
    }

    #[test]
    fn playlist_author_reads_named_owner() {
        let root = json!({
            "header": {"musicResponsiveHeaderRenderer": {
                "title": {"runs": [{"text": "Mix"}]},
                "subtitle": {"runs": [{"text": "Playlist"}, {"text": " • "}, {"text": "Deejay"}]}
            }},
            "contents": {"musicPlaylistShelfRenderer": {"contents": []}}
        });
        assert_eq!(playlist_from_root(&root).author.as_deref(), Some("Deejay"));
    }

    #[test]
    fn explore_payload_maps_shelves() {
        let car = |id: &str, items: Value| {
            json!({
                "musicCarouselShelfRenderer": {
                    "header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [
                        {"text": "x", "navigationEndpoint": {"browseEndpoint": {"browseId": id}}}
                    ]}}},
                    "contents": items
                }
            })
        };
        let mood = json!({"musicNavigationButtonRenderer": {
            "buttonText": {"runs": [{"text": "Chill"}]},
            "clickCommand": {"browseEndpoint": {"params": "p1"}}
        }});
        let raw = json!({"contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": [
            car("FEmusic_moods_and_genres", json!([mood]))
        ]}}}}]}}});
        let ex = explore_payload(&raw, vec![]);
        assert_eq!(ex.moods.len(), 1);
        assert_eq!(ex.moods[0].title.as_deref(), Some("Chill"));
        assert_eq!(ex.moods[0].params.as_deref(), Some("p1"));
    }

    #[test]
    fn civil_date_conversion() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }

    #[test]
    fn filters_are_stable() {
        assert_eq!(filter_params("songs"), Some("EgWKAQIIAWoMEA4QChADEAQQCRAF"));
        assert_eq!(filter_params("bogus"), None);
    }
}
