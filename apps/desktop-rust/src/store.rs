// Per-profile library state, persisted as one JSON document next to the app's
// data dir (mirrors what the renderer kept in localStorage, but per profile).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Item;

pub const PROFILE_COLORS: [[u8; 3]; 6] = [
    [46, 124, 246],
    [29, 185, 84],
    [255, 0, 51],
    [255, 85, 0],
    [155, 89, 255],
    [0, 184, 169],
];

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub items: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ProfileData {
    #[serde(default)]
    pub liked: Vec<String>,
    #[serde(default)]
    pub playlists: Vec<Playlist>,
    #[serde(default)]
    pub history: Vec<String>,
    #[serde(default)]
    pub plays: Vec<PlayEvent>,
    #[serde(default)]
    pub tracks: HashMap<String, Item>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: [u8; 3],
    #[serde(default)]
    pub photo: Option<String>,
    #[serde(default)]
    pub data: ProfileData,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PlayEvent {
    pub id: String,
    pub at: u64,
}

fn default_volume() -> f32 {
    0.9
}
fn default_theme() -> String {
    "awitize".to_string()
}
fn default_country() -> String {
    "PH".to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default = "default_country")]
    pub country: String,
    #[serde(default = "default_volume")]
    pub last_volume: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 0.9,
            muted: false,
            theme: default_theme(),
            active: None,
            country: default_country(),
            last_volume: 0.9,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Store {
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub settings: Settings,
}

pub fn new_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let salt: u32 = rand::random();
    format!("pl{nanos:x}{salt:04x}")
}

pub fn default_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("AWITIZE_DATA_DIR") {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("com", "awitize", "Awitize")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn state_path(dir: &Path) -> PathBuf {
    dir.join("desktop-state.json")
}

impl Store {
    pub fn load(dir: &Path) -> Self {
        match std::fs::read_to_string(state_path(dir)) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let path = state_path(dir);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(&tmp, &path)
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        let id = self.settings.active.as_deref()?;
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn active_profile_mut(&mut self) -> Option<&mut Profile> {
        let id = self.settings.active.clone()?;
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    pub fn create_profile(&mut self, name: &str) -> String {
        let n = self.profiles.len();
        let id = format!(
            "p{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0),
            n
        );
        self.profiles.push(Profile {
            id: id.clone(),
            name: name.trim().to_string(),
            color: PROFILE_COLORS[n % PROFILE_COLORS.len()],
            photo: None,
            data: ProfileData::default(),
        });
        self.settings.active = Some(id.clone());
        id
    }

    pub fn select_profile(&mut self, id: &str) {
        if self.profiles.iter().any(|p| p.id == id) {
            self.settings.active = Some(id.to_string());
        }
    }

    pub fn set_profile_photo(&mut self, id: &str, photo: Option<String>) {
        if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) {
            profile.photo = photo;
        }
    }

    pub fn set_profile_color(&mut self, id: &str, color: [u8; 3]) {
        if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) {
            profile.color = color;
        }
    }

    pub fn delete_profile(&mut self, id: &str) {
        self.profiles.retain(|p| p.id != id);
        if self.settings.active.as_deref() == Some(id) {
            self.settings.active = self.profiles.first().map(|p| p.id.clone());
        }
    }

    pub fn toggle_like(&mut self, item: &Item) -> bool {
        let Some(profile) = self.active_profile_mut() else { return false };
        let Some(vid) = item.video_id.clone() else { return false };
        if let Some(pos) = profile.data.liked.iter().position(|x| *x == vid) {
            profile.data.liked.remove(pos);
            false
        } else {
            profile.data.liked.push(vid);
            true
        }
    }

    pub fn is_liked(&self, video_id: &str) -> bool {
        self.active_profile()
            .map(|p| p.data.liked.iter().any(|x| x == video_id))
            .unwrap_or(false)
    }

    pub fn remember(&mut self, item: &Item) {
        let Some(profile) = self.active_profile_mut() else { return };
        if let Some(vid) = item.video_id.clone() {
            profile.data.tracks.insert(vid, item.clone());
        }
    }

    pub fn track(&self, video_id: &str) -> Option<Item> {
        self.active_profile().and_then(|p| p.data.tracks.get(video_id).cloned())
    }

    pub fn liked_items(&self) -> Vec<Item> {
        let Some(profile) = self.active_profile() else { return Vec::new() };
        profile
            .data
            .liked
            .iter()
            .filter_map(|id| profile.data.tracks.get(id).cloned())
            .collect()
    }

    pub fn record_play(&mut self, item: &Item) {
        self.remember(item);
        let Some(profile) = self.active_profile_mut() else { return };
        let Some(vid) = item.video_id.clone() else { return };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        profile.data.plays.push(PlayEvent { id: vid, at });
        if profile.data.plays.len() > 400 {
            let drop = profile.data.plays.len() - 400;
            profile.data.plays.drain(0..drop);
        }
    }

    pub fn push_history(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            return;
        }
        let Some(profile) = self.active_profile_mut() else { return };
        profile.data.history.retain(|h| !h.eq_ignore_ascii_case(q));
        profile.data.history.insert(0, q.to_string());
        profile.data.history.truncate(8);
    }

    pub fn history(&self) -> Vec<String> {
        self.active_profile().map(|p| p.data.history.clone()).unwrap_or_default()
    }

    // Strongest artist signal: plays weigh double, likes single, and it takes a
    // real signal (3 points) before the home shelf claims "because you liked X".
    pub fn top_artist(&self) -> Option<String> {
        let profile = self.active_profile()?;
        let mut score: HashMap<String, i32> = HashMap::new();
        let weight = |id: &str| -> Option<String> {
            profile.data.tracks.get(id).and_then(|t| t.artists.first()).cloned()
        };
        for play in &profile.data.plays {
            if let Some(artist) = weight(&play.id) {
                *score.entry(artist).or_insert(0) += 2;
            }
        }
        for id in &profile.data.liked {
            if let Some(artist) = weight(id) {
                *score.entry(artist).or_insert(0) += 1;
            }
        }
        let mut best: Option<(String, i32)> = None;
        for (artist, n) in score {
            if best.as_ref().map(|(_, b)| n > *b).unwrap_or(true) {
                best = Some((artist, n));
            }
        }
        best.filter(|(_, n)| *n >= 3).map(|(a, _)| a)
    }

    pub fn playlists(&self) -> Vec<Playlist> {
        self.active_profile().map(|p| p.data.playlists.clone()).unwrap_or_default()
    }

    pub fn add_playlist(&mut self, name: &str, items: Vec<Item>) -> Option<String> {
        let profile = self.active_profile_mut()?;
        let id = format!(
            "pl{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0),
            profile.data.playlists.len()
        );
        profile.data.playlists.push(Playlist { id: id.clone(), name: name.trim().to_string(), items });
        Some(id)
    }

    pub fn delete_playlist(&mut self, id: &str) {
        if let Some(profile) = self.active_profile_mut() {
            profile.data.playlists.retain(|p| p.id != id);
        }
    }

    pub fn add_to_playlist(&mut self, id: &str, item: &Item) -> bool {
        let Some(profile) = self.active_profile_mut() else { return false };
        if let Some(pl) = profile.data.playlists.iter_mut().find(|p| p.id == id) {
            if let Some(vid) = &item.video_id {
                if pl.items.iter().any(|x| x.video_id.as_deref() == Some(vid.as_str())) {
                    return false;
                }
            }
            pl.items.push(item.clone());
            true
        } else {
            false
        }
    }

    pub fn playlist(&self, id: &str) -> Option<Playlist> {
        self.active_profile().and_then(|p| p.data.playlists.iter().find(|x| x.id == id).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(vid: &str, artist: &str) -> Item {
        serde_json::from_str(&format!(
            r#"{{"videoId":"{vid}","title":"T {vid}","artists":["{artist}"],"type":"song"}}"#
        ))
        .unwrap()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "awitize-store-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn round_trips_through_disk() {
        let dir = temp_dir("rt");
        let mut s = Store::default();
        let id = s.create_profile("Listener 1");
        s.select_profile(&id);
        s.remember(&song("a", "Radiohead"));
        s.toggle_like(&song("a", "Radiohead"));
        s.push_history("creep");
        s.settings.volume = 0.42;
        s.save(&dir).unwrap();

        let back = Store::load(&dir);
        assert_eq!(back.profiles.len(), 1);
        assert_eq!(back.settings.active.as_deref(), Some(id.as_str()));
        assert!(back.is_liked("a"));
        assert_eq!(back.history(), vec!["creep".to_string()]);
        assert_eq!(back.settings.volume, 0.42);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn likes_toggle_off() {
        let mut s = Store::default();
        s.create_profile("x");
        assert!(s.toggle_like(&song("v1", "A")));
        assert!(s.is_liked("v1"));
        assert!(!s.toggle_like(&song("v1", "A")));
        assert!(!s.is_liked("v1"));
    }

    #[test]
    fn playlists_add_dedupe_and_delete() {
        let mut s = Store::default();
        s.create_profile("x");
        let id = s.add_playlist("Road trip", vec![]).unwrap();
        assert!(s.add_to_playlist(&id, &song("v1", "A")));
        assert!(!s.add_to_playlist(&id, &song("v1", "A")));
        assert_eq!(s.playlist(&id).unwrap().items.len(), 1);
        s.delete_playlist(&id);
        assert!(s.playlist(&id).is_none());
    }

    #[test]
    fn top_artist_needs_a_real_signal() {
        let mut s = Store::default();
        s.create_profile("x");
        let a = song("v1", "Radiohead");
        s.remember(&a);
        s.record_play(&a);
        assert_eq!(s.top_artist(), None);
        s.record_play(&a);
        assert_eq!(s.top_artist(), Some("Radiohead".to_string()));
    }

    #[test]
    fn history_dedupes_and_caps() {
        let mut s = Store::default();
        s.create_profile("x");
        for i in 0..12 {
            s.push_history(&format!("q{i}"));
        }
        s.push_history("q5");
        let h = s.history();
        assert_eq!(h.len(), 8);
        assert_eq!(h[0], "q5");
        assert_eq!(h.iter().filter(|x| *x == "q5").count(), 1);
    }

    #[test]
    fn profiles_switch_and_fallback() {
        let mut s = Store::default();
        let a = s.create_profile("A");
        let b = s.create_profile("B");
        assert_eq!(s.settings.active.as_deref(), Some(b.as_str()));
        s.select_profile(&a);
        s.toggle_like(&song("v", "X"));
        assert!(s.is_liked("v"));
        s.select_profile(&b);
        assert!(!s.is_liked("v"));
        s.delete_profile(&b);
        assert_eq!(s.settings.active.as_deref(), Some(a.as_str()));
    }
}
