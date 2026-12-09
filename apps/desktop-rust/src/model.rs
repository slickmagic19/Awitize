// Wire shapes of the Rust music-api. Field names match the JSON the Electron
// renderer consumed, so both front-ends read the same payloads.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
pub struct Item {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub duration: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub artwork: Option<String>,
    #[serde(rename = "videoId", default)]
    pub video_id: Option<String>,
    #[serde(rename = "browseId", default)]
    pub browse_id: Option<String>,
    #[serde(rename = "playlistId", default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub views: Option<String>,
}

impl Item {
    pub fn title(&self) -> &str {
        self.title.as_deref().filter(|t| !t.is_empty()).unwrap_or("Unknown")
    }

    pub fn artist_line(&self) -> String {
        if self.artists.is_empty() {
            "Unknown artist".to_string()
        } else {
            self.artists.join(", ")
        }
    }

    pub fn playable(&self) -> bool {
        self.video_id.as_deref().map(|v| !v.is_empty()).unwrap_or(false)
    }

    pub fn openable(&self) -> bool {
        self.is_album() || self.is_artist() || self.is_playlist()
    }

    pub fn key(&self) -> String {
        self.video_id
            .clone()
            .or_else(|| self.browse_id.clone())
            .or_else(|| self.playlist_id.clone())
            .unwrap_or_else(|| self.title().to_string())
    }

    pub fn is_playlist(&self) -> bool {
        self.kind.as_deref() == Some("playlist") || self.playlist_id.is_some()
    }

    pub fn is_album(&self) -> bool {
        matches!(self.kind.as_deref(), Some("album") | Some("single") | Some("ep"))
    }

    pub fn is_artist(&self) -> bool {
        self.kind.as_deref() == Some("artist")
    }

    pub fn duration_secs(&self) -> Option<f64> {
        let d = self.duration.as_deref()?;
        let mut total = 0.0;
        let mut parts = 0;
        for p in d.split(':') {
            let v: f64 = p.trim().parse().ok()?;
            total = total * 60.0 + v;
            parts += 1;
        }
        if parts == 0 {
            None
        } else {
            Some(total)
        }
    }

    pub fn duration_label(&self) -> String {
        self.duration.clone().unwrap_or_default()
    }

    pub fn subtitle(&self) -> String {
        let mut bits: Vec<String> = Vec::new();
        if !self.artists.is_empty() {
            bits.push(self.artists.join(", "));
        } else if let Some(album) = &self.album {
            bits.push(album.clone());
        }
        if let Some(kind) = &self.kind {
            let label = match kind.as_str() {
                "song" => "Song",
                "video" => "Video",
                "album" => "Album",
                "single" => "Single",
                "ep" => "EP",
                "artist" => "Artist",
                "playlist" => "Playlist",
                other => other,
            };
            if !matches!(kind.as_str(), "song" | "video") {
                bits.push(label.to_string());
            }
        }
        bits.join(" • ")
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct SearchPayload {
    #[serde(default)]
    pub items: Vec<Item>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct SearchAll {
    #[serde(default)]
    pub sections: BTreeMap<String, Vec<Item>>,
}

#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Mood {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub params: Option<String>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Explore {
    #[serde(default)]
    pub new_releases: Vec<Item>,
    #[serde(default)]
    pub moods: Vec<Mood>,
    #[serde(default)]
    pub trending: Vec<Item>,
    #[serde(default)]
    pub new_videos: Vec<Item>,
    #[serde(default)]
    pub chart_artists: Vec<Item>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct AlbumDetail {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub artwork: Option<String>,
    #[serde(default)]
    pub tracks: Vec<Item>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct ArtistDetail {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub artwork: Option<String>,
    #[serde(default)]
    pub songs: Vec<Item>,
    #[serde(default)]
    pub albums: Vec<Item>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct PlaylistDetail {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artwork: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub tracks: Vec<Item>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct MoodPlaylists {
    #[serde(default)]
    pub playlists: Vec<Item>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct StreamInfo {
    #[allow(dead_code)]
    #[serde(default)]
    pub url: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub via: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub mime: Option<String>,
    #[allow(dead_code)]
    #[serde(default)]
    pub bitrate: Option<f64>,
    #[serde(default)]
    pub duration: Option<f64>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Word {
    #[serde(default)]
    pub t: f64,
    #[serde(default)]
    pub text: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct LyricLine {
    #[serde(default)]
    pub t: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub words: Option<Vec<Word>>,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Lyrics {
    #[serde(default)]
    pub synced: bool,
    #[allow(dead_code)]
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub lines: Vec<LyricLine>,
}

#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
pub struct OfflineItem {
    #[serde(rename = "videoId", default)]
    pub video_id: String,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct OfflineList {
    #[serde(default)]
    pub items: Vec<OfflineItem>,
}

pub fn fmt_secs(sec: f64) -> String {
    if !sec.is_finite() || sec < 0.0 {
        return "0:00".to_string();
    }
    let total = sec.round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

pub fn fmt_bytes(n: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if (n as f64) >= MB {
        format!("{:.1} MB", n as f64 / MB)
    } else {
        format!("{:.0} KB", n as f64 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(json: &str) -> Item {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn parses_sidecar_payload() {
        let it = item(
            r#"{"id":"abc","type":"song","title":"Creep","artists":["Radiohead"],
                "album":"Pablo Honey","duration":"3:58","year":"1993",
                "artwork":"https://img/x.jpg","videoId":"abc","browseId":null,
                "playlistId":null,"views":null}"#,
        );
        assert_eq!(it.title(), "Creep");
        assert_eq!(it.artist_line(), "Radiohead");
        assert_eq!(it.duration_secs(), Some(238.0));
        assert!(it.playable());
        assert!(!it.openable(), "a song plays, it has no detail page");
        assert_eq!(it.key(), "abc");

        let album = item(r#"{"id":"MPREb_x","type":"album","title":"Creep","browseId":"MPREb_x"}"#);
        assert!(album.openable());
        assert!(!album.playable());
    }

    #[test]
    fn missing_fields_default() {
        let it = item(r#"{"title":"x"}"#);
        assert!(!it.playable());
        assert_eq!(it.artist_line(), "Unknown artist");
        assert_eq!(it.duration_secs(), None);
    }

    #[test]
    fn duration_formats() {
        assert_eq!(fmt_secs(238.4), "3:58");
        assert_eq!(fmt_secs(0.0), "0:00");
        assert_eq!(fmt_secs(-4.0), "0:00");
        assert_eq!(fmt_secs(f64::NAN), "0:00");
        let it = item(r#"{"duration":"1:02:03"}"#);
        assert_eq!(it.duration_secs(), Some(3723.0));
    }

    #[test]
    fn bytes_format() {
        assert_eq!(fmt_bytes(3_864_998), "3.7 MB");
        assert_eq!(fmt_bytes(2048), "2 KB");
    }

    #[test]
    fn subtitles_carry_type_for_collections() {
        let album = item(r#"{"title":"OK Computer","artists":["Radiohead"],"type":"album"}"#);
        assert_eq!(album.subtitle(), "Radiohead • Album");
        let song = item(r#"{"title":"Creep","artists":["Radiohead"],"type":"song"}"#);
        assert_eq!(song.subtitle(), "Radiohead");
    }
}
