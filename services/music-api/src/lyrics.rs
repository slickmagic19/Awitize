// Synced lyrics via LRCLIB, plain-text fallback via YouTube Music. The title
// sanitizer is what makes karaoke mode work: noisy YouTube titles match the
// plain-only YT-rip entry instead of the synced album lyrics.

use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use crate::innertube::InnerTube;
use crate::model::{LyricLine, Lyrics, WordTag};

fn lrc_tag() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\[(\d+):(\d+(?:\.\d+)?)\]").unwrap())
}

fn word_tag() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<(\d+):(\d+(?:\.\d+)?)>").unwrap())
}

pub fn title_noise() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)\s*[\(\[]\s*(?:official|lyrics?|lyric\s+video|music\s+video|video|audio|visuali[sz]er|mv|hd|hq|4k|8k|explicit|clean)\b[^\)\]]*[\)\]]",
        )
        .unwrap()
    })
}

fn ws_run() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\s{2,}").unwrap())
}

// Line-level LRC plus enhanced word-level tags (<mm:ss.xx> word).
pub fn parse_lrc(s: &str) -> Vec<LyricLine> {
    let mut out: Vec<LyricLine> = Vec::new();
    for raw in s.split('\n') {
        let tags: Vec<(u32, f64)> = lrc_tag()
            .captures_iter(raw)
            .filter_map(|c| {
                let m: u32 = c.get(1)?.as_str().parse().ok()?;
                let sec: f64 = c.get(2)?.as_str().parse().ok()?;
                Some((m, sec))
            })
            .collect();
        let inner = lrc_tag().replace_all(raw, "").to_string();
        let text = word_tag().replace_all(&inner, "").trim().to_string();
        if tags.is_empty() || text.is_empty() {
            continue;
        }

        let mut words: Vec<WordTag> = Vec::new();
        let chunks = split_with_captures(&inner);
        if chunks.len() >= 4 {
            let mut k = 1usize;
            let mut ok = true;
            let mut tmp: Vec<WordTag> = Vec::new();
            while k + 2 < chunks.len() {
                match (chunks[k].parse::<i64>(), chunks[k + 1].parse::<f64>()) {
                    (Ok(m), Ok(sec)) => {
                        tmp.push(WordTag {
                            t: (m as f64) * 60.0 + sec,
                            text: chunks[k + 2].clone(),
                        });
                        k += 3;
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && tmp.len() >= 2 {
                words = tmp;
            }
        }

        for (m, sec) in tags {
            out.push(LyricLine {
                t: (m as f64) * 60.0 + sec,
                text: text.clone(),
                words: if words.is_empty() {
                    None
                } else {
                    Some(words.clone())
                },
            });
        }
    }
    out.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
    out
}

// Mirrors Python's `re.split` with two capture groups: [pre, m, s, mid, m, s, post].
fn split_with_captures(inner: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut last = 0usize;
    for caps in word_tag().captures_iter(inner) {
        let whole = caps.get(0).unwrap();
        chunks.push(inner[last..whole.start()].to_string());
        chunks.push(
            caps.get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
        );
        chunks.push(
            caps.get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
        );
        last = whole.end();
    }
    chunks.push(inner[last..].to_string());
    chunks
}

/// "Artist - Song (Official Music Video)" -> "Song"
pub fn clean_title(title: &str, artist: &str) -> String {
    let mut t = title.trim().to_string();
    if !artist.is_empty() {
        let low = t.to_lowercase();
        let a = artist.trim().to_lowercase();
        for sep in [" - ", " – ", " — ", " | ", ": "] {
            let prefix = format!("{a}{sep}");
            if low.starts_with(&prefix) {
                let n = prefix.chars().count();
                t = t.chars().skip(n).collect::<String>();
                break;
            }
        }
    }
    let t = title_noise().replace_all(&t, "").to_string();
    let t = ws_run().replace_all(&t, " ").to_string();
    let stripped = t.trim_matches(|c: char| " -–—|".contains(c)).to_string();
    if stripped.is_empty() {
        title.trim().to_string()
    } else {
        stripped
    }
}

pub struct Lrclib {
    http: reqwest::Client,
    base: String,
}

impl Lrclib {
    pub fn new(http: reqwest::Client, base: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
        }
    }

    async fn get(&self, path: &str, params: &[(String, String)]) -> Option<Value> {
        let url = format!("{}/api{}", self.base, path);
        let ua = "Awitize/0.1.0 (local music player)";
        let send = |url: String, params: Vec<(String, String)>| {
            let http = self.http.clone();
            async move {
                http.get(&url)
                    .query(&params)
                    .header("User-Agent", ua)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await
                    .ok()
            }
        };
        let mut resp = send(url.clone(), params.to_vec()).await?;
        if resp.status().as_u16() == 503 {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            resp = send(url, params.to_vec()).await?;
        }
        if !resp.status().is_success() {
            return None;
        }
        resp.json::<Value>().await.ok()
    }

    fn best(cands: &[Value], duration: &str) -> Vec<LyricLine> {
        let mut scored: Vec<(u8, Vec<LyricLine>)> = Vec::new();
        for c in cands {
            let synced = match c.get("syncedLyrics").and_then(|v| v.as_str()) {
                Some(s) if !s.is_empty() => s,
                _ => continue,
            };
            let parsed = parse_lrc(synced);
            if parsed.is_empty() {
                continue;
            }
            let cand_dur = c.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let want = duration.trim().parse::<f64>().unwrap_or(0.0);
            let dd = (cand_dur - want).abs();
            let penalty = if duration.trim().is_empty() || dd <= 8.0 {
                0
            } else if dd <= 25.0 {
                1
            } else {
                2
            };
            scored.push((penalty, parsed));
        }
        scored.sort_by_key(|(p, _)| *p);
        scored
            .into_iter()
            .next()
            .map(|(_, l)| l)
            .unwrap_or_default()
    }

    async fn lookup(
        &self,
        track: &str,
        artist: &str,
        album: &str,
        duration: &str,
    ) -> Option<Lyrics> {
        let mut params: Vec<(String, String)> = vec![
            ("track_name".into(), track.to_string()),
            ("artist_name".into(), artist.to_string()),
        ];
        if !album.trim().is_empty() {
            params.push(("album_name".into(), album.trim().to_string()));
        }
        if !duration.trim().is_empty() {
            params.push(("duration".into(), duration.trim().to_string()));
        }
        let hit = self.get("/get", &params).await;

        if let Some(synced) = hit
            .as_ref()
            .and_then(|h| h.get("syncedLyrics"))
            .and_then(|v| v.as_str())
        {
            let lines = parse_lrc(synced);
            if !lines.is_empty() {
                return Some(Lyrics {
                    synced: true,
                    source: "lrclib".into(),
                    lines,
                });
            }
        }

        let cands = self
            .get("/search", &[("q".to_string(), format!("{track} {artist}"))])
            .await;
        let list: Vec<Value> = match cands {
            Some(Value::Array(a)) => a,
            Some(_) => Vec::new(),
            None => Vec::new(),
        };
        let lines = Self::best(&list, duration);
        if !lines.is_empty() {
            return Some(Lyrics {
                synced: true,
                source: "lrclib".into(),
                lines,
            });
        }

        let plain = hit
            .as_ref()
            .and_then(|h| h.get("plainLyrics"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                list.iter()
                    .filter_map(|c| c.get("plainLyrics").and_then(|v| v.as_str()))
                    .find(|s| !s.is_empty())
                    .map(|s| s.to_string())
            });
        if let Some(plain) = plain {
            return Some(Lyrics {
                synced: false,
                source: "lrclib".into(),
                lines: plain
                    .split('\n')
                    .map(|l| l.trim_end_matches('\r'))
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| LyricLine {
                        t: 0.0,
                        text: l.to_string(),
                        words: None,
                    })
                    .collect(),
            });
        }
        None
    }

    pub async fn fetch(
        &self,
        video_id: &str,
        title: &str,
        artists: &str,
        album: &str,
        duration: &str,
        yt: Option<&InnerTube>,
    ) -> Lyrics {
        let first_artist = artists.split(',').next().unwrap_or("").trim().to_string();
        if !title.trim().is_empty() && !first_artist.is_empty() {
            let clean = clean_title(title, &first_artist);
            let mut out = self.lookup(&clean, &first_artist, album, duration).await;
            let not_synced = out.as_ref().map(|o| !o.synced).unwrap_or(true);
            if clean.to_lowercase() != title.trim().to_lowercase() && not_synced {
                if let Some(raw) = self
                    .lookup(title.trim(), &first_artist, album, duration)
                    .await
                {
                    let take_raw = out.is_none() || raw.synced;
                    if take_raw {
                        out = Some(raw);
                    }
                }
            }
            if let Some(o) = out {
                return o;
            }
        }

        if !video_id.is_empty() {
            if let Some(yt) = yt {
                if let Some(lines) = yt.ytmusic_lyrics(video_id).await {
                    return Lyrics {
                        synced: false,
                        source: "ytmusic".into(),
                        lines,
                    };
                }
            }
        }

        Lyrics {
            synced: false,
            source: "none".into(),
            lines: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_basic_lrc() {
        let lrc = "[00:12.50]First line\n[00:15.00]Second line\n\n[ar:Someone]\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].t, 12.5);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].t, 15.0);
        assert!(lines[0].words.is_none());
    }

    #[test]
    fn sorts_by_time() {
        let lines = parse_lrc("[00:20.00]b\n[00:10.00]a\n");
        assert_eq!(lines[0].text, "a");
        assert_eq!(lines[1].text, "b");
    }

    #[test]
    fn parses_enhanced_word_tags() {
        let lrc = "[00:10.00]<00:10.00>Hel<00:10.50>lo <00:11.00>world";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello world");
        let words = lines[0].words.as_ref().unwrap();
        assert_eq!(words.len(), 3);
        assert_eq!(words[1].t, 10.5);
        assert_eq!(words[2].text, "world");
    }

    #[test]
    fn ignores_lines_without_tags_or_text() {
        assert!(parse_lrc("no tags here\n[00:05.00]\n").is_empty());
    }

    #[test]
    fn cleans_noisy_titles() {
        assert_eq!(
            clean_title("Radiohead - Creep (Official Music Video)", "Radiohead"),
            "Creep"
        );
        assert_eq!(clean_title("Creep [Lyrics]", "Radiohead"), "Creep");
        assert_eq!(
            clean_title("Creep (Remastered 2011)", "Radiohead"),
            "Creep (Remastered 2011)"
        );
        assert_eq!(clean_title("Creep | Radiohead", ""), "Creep | Radiohead");
        assert_eq!(clean_title("Creep |", ""), "Creep");
        assert_eq!(clean_title("  Creep  ", ""), "Creep");
        assert_eq!(clean_title("(Official Video)", ""), "(Official Video)");
    }

    #[test]
    fn strips_artist_prefix_with_any_separator() {
        assert_eq!(clean_title("Radiohead — Creep", "Radiohead"), "Creep");
        assert_eq!(clean_title("Radiohead: Creep", "Radiohead"), "Creep");
    }

    #[test]
    fn best_prefers_duration_match_then_synced() {
        let cands = vec![
            json!({"syncedLyrics": "[00:30.00]far", "duration": 300}),
            json!({"syncedLyrics": "[00:01.00]near", "duration": 210}),
            json!({"plainLyrics": "no times", "duration": 210}),
        ];
        let lines = Lrclib::best(&cands, "210");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "near");
    }

    #[test]
    fn best_without_duration_takes_first_synced() {
        let cands = vec![
            json!({"syncedLyrics": "[00:01.00]a", "duration": 100}),
            json!({"syncedLyrics": "[00:02.00]b", "duration": 200}),
        ];
        assert_eq!(Lrclib::best(&cands, "").len(), 1);
    }

    #[test]
    fn split_captures_matches_python() {
        assert_eq!(
            split_with_captures("a<1:2>b<3:4>c"),
            vec!["a", "1", "2", "b", "3", "4", "c"]
        );
        assert_eq!(split_with_captures("plain"), vec!["plain"]);
    }
}
