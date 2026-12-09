use serde::{Deserialize, Serialize};

// Wire shapes — field-for-field what the FastAPI sidecar returned, so the
// renderer cannot tell the two backends apart.

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration: Option<String>,
    pub year: Option<String>,
    pub artwork: Option<String>,
    #[serde(rename = "videoId")]
    pub video_id: Option<String>,
    #[serde(rename = "browseId")]
    pub browse_id: Option<String>,
    #[serde(rename = "playlistId")]
    pub playlist_id: Option<String>,
    pub views: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AlbumTrack {
    #[serde(rename = "videoId")]
    pub video_id: Option<String>,
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration: Option<String>,
    pub artwork: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct AlbumDetail {
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub year: Option<String>,
    pub artwork: Option<String>,
    pub tracks: Vec<AlbumTrack>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct ArtistDetail {
    pub name: Option<String>,
    pub artwork: Option<String>,
    pub songs: Vec<Item>,
    pub albums: Vec<Item>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct PlaylistDetail {
    pub title: Option<String>,
    pub artwork: Option<String>,
    pub author: Option<String>,
    pub tracks: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Mood {
    pub title: Option<String>,
    pub params: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Explore {
    pub new_releases: Vec<Item>,
    pub moods: Vec<Mood>,
    pub trending: Vec<Item>,
    pub new_videos: Vec<Item>,
    pub chart_artists: Vec<Item>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct SearchPayload {
    pub q: String,
    pub items: Vec<Item>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct SearchAll {
    pub q: String,
    pub sections: Sections,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Sections {
    pub songs: Vec<Item>,
    pub albums: Vec<Item>,
    pub videos: Vec<Item>,
    pub artists: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StreamPayload {
    pub url: String,
    pub via: String,
    pub mime: Option<String>,
    pub bitrate: Option<f64>,
    pub duration: Option<f64>,
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LyricLine {
    pub t: f64,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<WordTag>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WordTag {
    pub t: f64,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Lyrics {
    pub synced: bool,
    pub source: String,
    pub lines: Vec<LyricLine>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct MoodPlaylists {
    pub playlists: Vec<Item>,
}

#[derive(Serialize, Debug)]
pub struct OfflineList {
    pub items: Vec<OfflineItem>,
}

#[derive(Serialize, Debug)]
pub struct OfflineItem {
    #[serde(rename = "videoId")]
    pub video_id: String,
    pub bytes: u64,
}

#[derive(Serialize, Debug)]
pub struct OfflineSaved {
    #[serde(rename = "videoId")]
    pub video_id: String,
    pub saved: bool,
    pub bytes: u64,
}

#[derive(Serialize, Debug)]
pub struct OfflineRemoved {
    pub removed: bool,
}
