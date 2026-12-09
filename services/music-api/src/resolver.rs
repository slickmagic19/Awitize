// Stream resolution without yt-dlp: the InnerTube player endpoint behind the
// client ladder, plus the media-node hop that keeps playback fast on ISPs whose
// local google cache node is blackholed.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::Mutex;
use url::Url;

use crate::errors::{classify, ApiError};
use crate::model::StreamPayload;

const HOST_TTL: Duration = Duration::from_secs(600);
const PROBE_TIMEOUT: Duration = Duration::from_millis(800);
const UA_BROWSER: &str = "Mozilla/5.0";

pub struct Strategy {
    pub name: &'static str,
    pub ua: &'static str,
    pub client: fn(&str, &str) -> Value,
}

fn ctx(client: Value, gl: &str, hl: &str) -> Value {
    let mut c = client;
    if let Value::Object(map) = &mut c {
        map.insert("gl".into(), json!(gl));
        map.insert("hl".into(), json!(hl));
    }
    json!({ "client": c })
}

// Vision/iOS "producer" client: the only unauthenticated client currently
// handing back plain mp4a URLs for every video tested (the others rotate
// behind "Sign in to confirm you're not a bot").
fn ios_producer(gl: &str, hl: &str) -> Value {
    ctx(
        json!({
            "clientName": "IOS_PRODUCER",
            "clientVersion": "0.147.945",
            "deviceMake": "Apple",
            "deviceModel": "iPhone16,2",
            "osName": "iPhone",
            "osVersion": "18.3.2.22D82",
        }),
        gl,
        hl,
    )
}

fn android_music(gl: &str, hl: &str) -> Value {
    ctx(
        json!({
            "clientName": "ANDROID_MUSIC",
            "clientVersion": "7.16.52",
            "androidSdkVersion": 34,
        }),
        gl,
        hl,
    )
}

fn web_music(gl: &str, hl: &str) -> Value {
    ctx(
        json!({
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20241001.01.00",
        }),
        gl,
        hl,
    )
}

fn android_vr(gl: &str, hl: &str) -> Value {
    ctx(
        json!({
            "clientName": "ANDROID_VR",
            "clientVersion": "1.60.19",
            "androidSdkVersion": 32,
            "deviceMake": "Oculus",
            "deviceModel": "Quest 3",
            "osName": "Android",
            "osVersion": "12",
        }),
        gl,
        hl,
    )
}

fn web(gl: &str, hl: &str) -> Value {
    ctx(
        json!({
            "clientName": "WEB",
            "clientVersion": "2.20241126.01.00",
        }),
        gl,
        hl,
    )
}

fn android(gl: &str, hl: &str) -> Value {
    ctx(
        json!({
            "clientName": "ANDROID",
            "clientVersion": "19.44.38",
            "androidSdkVersion": 30,
        }),
        gl,
        hl,
    )
}

// No single client works for every video — try in order, stop at the first
// that hands back a plain audio URL (login-walled clients rotate over time).
pub const STRATEGIES: [Strategy; 6] = [
    Strategy {
        name: "ios_producer",
        ua: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        client: ios_producer,
    },
    Strategy {
        name: "android_vr",
        ua: "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12; en_US; Quest 3 Build/SQ3A.220605.009.A1) gzip",
        client: android_vr,
    },
    Strategy {
        name: "android_music",
        ua: "com.google.android.apps.youtube.music/7.16.52 (Linux; U; Android 14; en-US) gzip",
        client: android_music,
    },
    Strategy {
        name: "web_music",
        ua: "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:120.0) Gecko/20100101 Firefox/120.0",
        client: web_music,
    },
    Strategy {
        name: "web",
        ua: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        client: web,
    },
    Strategy {
        name: "default",
        ua: "com.google.android.youtube/19.44.38 (Linux; U; Android 11) gzip",
        client: android,
    },
];

#[derive(Clone, Debug)]
pub struct AudioFormat {
    pub url: String,
    pub ext: String,
    pub mime: String,
    pub bitrate_kbps: Option<f64>,
    pub duration_secs: Option<f64>,
}

// `mn=` authorizes every media node in the query, so a dead first host can be
// swapped for a sibling node that actually answers.
pub fn media_candidates(raw_url: &str) -> Option<(String, Vec<String>)> {
    let parsed = Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?.to_string();
    if host.is_empty() {
        return None;
    }
    let mn_values: Vec<String> = parsed
        .query_pairs()
        .filter(|(k, _)| k == "mn")
        .map(|(_, v)| v.to_string())
        .collect();
    let nodes: Vec<String> = mn_values
        .iter()
        .flat_map(|v| v.split(',').map(|s| s.to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    let mut cands = vec![host.clone()];
    for n in nodes {
        for i in 1..=3 {
            cands.push(format!("rr{i}---{n}.googlevideo.com"));
        }
    }
    Some((host, cands))
}

pub fn rewrite_host(raw_url: &str, host: &str, cand: &str) -> String {
    match raw_url.find(host) {
        Some(i) => {
            let mut s = raw_url.to_string();
            s.replace_range(i..i + host.len(), cand);
            s
        }
        None => raw_url.to_string(),
    }
}

pub fn ext_for_mime(mime: &str) -> String {
    let base = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "audio/mp4" => "m4a".to_string(),
        "audio/webm" => "webm".to_string(),
        "audio/ogg" => "opus".to_string(),
        "audio/mpeg" => "mp3".to_string(),
        "audio/aac" => "aac".to_string(),
        _ => "audio".to_string(),
    }
}

// Highest-bitrate audio-only adaptive format with a plain URL. Ciphered formats
// (signatureCipher) are skipped: this service never proxies or decrypts bytes.
pub fn pick_audio(root: &Value, prefer_m4a: bool) -> Option<AudioFormat> {
    let streaming = root.get("streamingData")?;
    let mut best: Option<(i64, Value)> = None;
    for key in ["adaptiveFormats", "formats"] {
        if let Some(arr) = streaming.get(key).and_then(|v| v.as_array()) {
            for f in arr {
                let mime = f.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
                if !mime.starts_with("audio/") {
                    continue;
                }
                if f.get("url").and_then(|v| v.as_str()).is_none() {
                    continue;
                }
                let br = f.get("bitrate").and_then(|v| v.as_i64()).unwrap_or(0);
                let better = match &best {
                    None => true,
                    Some((cur, cur_f)) => {
                        if prefer_m4a {
                            let fm = cur_f.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
                            (mime.starts_with("audio/mp4"), br)
                                > (fm.starts_with("audio/mp4"), *cur)
                        } else {
                            br > *cur
                        }
                    }
                };
                if better {
                    best = Some((br, f.clone()));
                }
            }
            if best.is_some() {
                break;
            }
        }
    }
    let (bitrate, f) = best?;
    let mime = f
        .get("mimeType")
        .and_then(|v| v.as_str())
        .unwrap_or("audio/mp4")
        .to_string();
    let duration = f
        .get("approxDurationMs")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| f.get("approxDurationMs").and_then(|v| v.as_f64()))
        .map(|ms| ms / 1000.0);
    Some(AudioFormat {
        url: f.get("url").and_then(|v| v.as_str())?.to_string(),
        ext: ext_for_mime(&mime),
        mime,
        bitrate_kbps: if bitrate > 0 {
            Some((bitrate as f64 / 1000.0 * 10.0).round() / 10.0)
        } else {
            None
        },
        duration_secs: duration,
    })
}

fn playability_reason(root: &Value) -> String {
    let ps = root.get("playabilityStatus");
    let status = ps
        .and_then(|p| p.get("status"))
        .and_then(|v| v.as_str())
        .unwrap_or("ERROR");
    let reason = ps
        .and_then(|p| p.get("reason"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if reason.is_empty() {
        status.to_string()
    } else {
        format!("{status}: {reason}")
    }
}

pub struct Resolver {
    http: reqwest::Client,
    player_base: String,
    gl: String,
    hl: String,
    host_status: Mutex<HashMap<String, (bool, Instant)>>,
    ip_status: Mutex<HashMap<String, (bool, Instant)>>,
    served_ips: Mutex<HashSet<String>>,
}

impl Resolver {
    pub fn new(http: reqwest::Client, player_base: impl Into<String>, gl: &str, hl: &str) -> Self {
        Self {
            http,
            player_base: player_base.into().trim_end_matches('/').to_string(),
            gl: gl.to_string(),
            hl: hl.to_string(),
            host_status: Mutex::new(HashMap::new()),
            ip_status: Mutex::new(HashMap::new()),
            served_ips: Mutex::new(HashSet::new()),
        }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.http
    }

    async fn player(&self, video_id: &str, s: &Strategy) -> Result<Value, String> {
        let body = json!({
            "context": (s.client)(&self.gl, &self.hl),
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        let url = format!("{}/youtubei/v1/player?prettyPrint=false", self.player_base);
        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "application/json")
            .header("User-Agent", s.ua)
            .timeout(Duration::from_secs(20))
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("{}: {}", s.name, e))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("{}: HTTP {}", s.name, status.as_u16()));
        }
        serde_json::from_str::<Value>(&text).map_err(|e| format!("{}: bad JSON ({e})", s.name))
    }

    pub async fn resolve_audio(
        &self,
        video_id: &str,
        prefer_m4a: bool,
    ) -> Result<(String, AudioFormat), ApiError> {
        let mut last_err = "empty response from YouTube".to_string();
        for s in STRATEGIES.iter() {
            match self.player(video_id, s).await {
                Ok(root) => match pick_audio(&root, prefer_m4a) {
                    Some(f) => return Ok((s.name.to_string(), f)),
                    None => last_err = format!("{}: {}", s.name, playability_reason(&root)),
                },
                Err(e) => last_err = e,
            }
        }
        Err(classify(&last_err))
    }

    pub async fn resolve(&self, video_id: &str) -> Result<StreamPayload, ApiError> {
        let (via, f) = self.resolve_audio(video_id, false).await?;
        let url = self.fix_host(&f.url).await;
        Ok(StreamPayload {
            url,
            via,
            mime: Some(f.ext),
            bitrate: f.bitrate_kbps,
            duration: f.duration_secs,
            expires_in: 6 * 3600,
        })
    }

    async fn memo_set(
        &self,
        map: &Mutex<HashMap<String, (bool, Instant)>>,
        key: String,
        val: bool,
    ) {
        let mut m = map.lock().await;
        m.insert(key, (val, Instant::now()));
        if m.len() > 1024 {
            let keep: HashSet<String> = m.keys().skip(m.len() - 512).cloned().collect();
            m.retain(|k, _| keep.contains(k));
        }
    }

    async fn reachable_ip(ip: &str) -> bool {
        matches!(
            tokio::time::timeout(PROBE_TIMEOUT, tokio::net::TcpStream::connect((ip, 443))).await,
            Ok(Ok(_))
        )
    }

    // Memoized by host AND by resolved IP — node names rotate per request, but
    // the ISP's dead cache IPs stay put, so we learn them once.
    async fn host_ok(&self, host: &str) -> bool {
        if let Some((ok, at)) = self.host_status.lock().await.get(host).cloned() {
            if at.elapsed() < HOST_TTL {
                return ok;
            }
        }
        let ip = match tokio::net::lookup_host((host, 443)).await {
            Ok(mut it) => match it.next() {
                Some(addr) => addr.ip().to_string(),
                None => {
                    self.memo_set(&self.host_status, host.to_string(), false)
                        .await;
                    return false;
                }
            },
            Err(_) => {
                self.memo_set(&self.host_status, host.to_string(), false)
                    .await;
                return false;
            }
        };
        if let Some((ok, at)) = self.ip_status.lock().await.get(&ip).cloned() {
            if at.elapsed() < HOST_TTL {
                self.memo_set(&self.host_status, host.to_string(), ok).await;
                return ok;
            }
        }
        let ok = Self::reachable_ip(&ip).await;
        self.memo_set(&self.ip_status, ip, ok).await;
        self.memo_set(&self.host_status, host.to_string(), ok).await;
        ok
    }

    async fn fetch_ok(&self, url: &str) -> bool {
        let resp = self
            .http
            .get(url)
            .header("Range", "bytes=0-2047")
            .header("User-Agent", UA_BROWSER)
            .timeout(Duration::from_secs(10))
            .send()
            .await;
        match resp {
            Ok(mut r) => {
                let status = r.status().as_u16();
                if status != 200 && status != 206 {
                    return false;
                }
                let mut got = 0usize;
                while got < 2048 {
                    match r.chunk().await {
                        Ok(Some(c)) => {
                            got += c.len();
                        }
                        Ok(None) => break,
                        Err(_) => return false,
                    }
                }
                got > 0
            }
            Err(_) => false,
        }
    }

    pub async fn fix_host(&self, url: &str) -> String {
        let (host, cands) = match media_candidates(url) {
            Some(v) => v,
            None => return url.to_string(),
        };
        let futures: Vec<_> = cands.iter().map(|c| self.host_ok(c)).collect();
        let live = futures_util::future::join_all(futures).await;
        if live.first().copied().unwrap_or(false) {
            return url.to_string();
        }
        for (cand, ok) in cands.iter().zip(live.iter()).skip(1) {
            if !ok {
                continue;
            }
            let alt = rewrite_host(url, &host, cand);
            let ip = match tokio::net::lookup_host((cand.as_str(), 443)).await {
                Ok(mut it) => it.next().map(|a| a.ip().to_string()).unwrap_or_default(),
                Err(_) => String::new(),
            };
            if !ip.is_empty() && self.served_ips.lock().await.contains(&ip) {
                return alt;
            }
            if self.fetch_ok(&alt).await {
                if !ip.is_empty() {
                    self.served_ips.lock().await.insert(ip);
                }
                return alt;
            }
        }
        url.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn candidates_follow_mn_nodes() {
        let url = "https://rr5---sn-abc.googlevideo.com/videoplayback?mn=sn-p2n,sn-aj&itag=140";
        let (host, cands) = media_candidates(url).unwrap();
        assert_eq!(host, "rr5---sn-abc.googlevideo.com");
        assert_eq!(cands[0], host);
        assert!(cands.contains(&"rr1---sn-p2n.googlevideo.com".to_string()));
        assert!(cands.contains(&"rr3---sn-aj.googlevideo.com".to_string()));
        assert_eq!(cands.len(), 7);
    }

    #[test]
    fn no_mn_means_single_candidate() {
        let (_, cands) = media_candidates("https://x.googlevideo.com/a?b=1").unwrap();
        assert_eq!(cands.len(), 1);
    }

    #[test]
    fn rewrite_only_first_host_occurrence() {
        let url = "https://a.com/v?u=https://a.com&x=1";
        assert_eq!(
            rewrite_host(url, "a.com", "b.com"),
            "https://b.com/v?u=https://a.com&x=1"
        );
    }

    #[test]
    fn ext_mapping() {
        assert_eq!(ext_for_mime("audio/mp4; codecs=\"mp4a.40.2\""), "m4a");
        assert_eq!(ext_for_mime("audio/webm; codecs=\"opus\""), "webm");
        assert_eq!(ext_for_mime("audio/ogg"), "opus");
        assert_eq!(ext_for_mime("video/webm"), "audio");
    }

    #[test]
    fn picks_best_audio_only() {
        let root = json!({"streamingData": {"adaptiveFormats": [
            {"mimeType": "video/mp4", "bitrate": 900000, "url": "v"},
            {"mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 160000, "url": "hi",
             "approxDurationMs": "213089"},
            {"mimeType": "audio/mp4", "bitrate": 130000, "url": "lo"},
            {"mimeType": "audio/mp4", "bitrate": 140000, "signatureCipher": "x"}
        ]}});
        let f = pick_audio(&root, false).unwrap();
        assert_eq!(f.url, "hi");
        assert_eq!(f.ext, "webm");
        assert_eq!(f.bitrate_kbps, Some(160.0));
        assert_eq!(f.duration_secs, Some(213.089));
    }

    #[test]
    fn prefers_m4a_for_downloads() {
        let root = json!({"streamingData": {"adaptiveFormats": [
            {"mimeType": "audio/webm", "bitrate": 160000, "url": "w"},
            {"mimeType": "audio/mp4", "bitrate": 130000, "url": "m"}
        ]}});
        assert_eq!(pick_audio(&root, true).unwrap().url, "m");
        assert_eq!(pick_audio(&root, false).unwrap().url, "w");
    }

    #[test]
    fn playability_reason_surfaces() {
        let root =
            json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Please sign in"}});
        assert_eq!(playability_reason(&root), "LOGIN_REQUIRED: Please sign in");
        let root = json!({});
        assert_eq!(playability_reason(&root), "ERROR");
    }

    #[test]
    fn formats_fallback_for_progressive() {
        let root = json!({"streamingData": {"formats": [
            {"mimeType": "audio/mp4", "bitrate": 128000, "url": "p"}
        ]}});
        assert_eq!(pick_audio(&root, false).unwrap().url, "p");
    }
}
