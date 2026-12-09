// Worker-thread results funnel. Every network call runs off the UI thread and
// posts one message back; the frame loop drains the queue non-blockingly.

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};

use crate::model::*;

pub type StreamBytes = Result<(StreamInfo, Vec<u8>), String>;

pub enum Msg {
    Search { seq: u64, result: Result<Vec<Item>, String> },
    SearchAll { seq: u64, result: Result<BTreeMap<String, Vec<Item>>, String> },
    Explore(Result<Explore, String>),
    Album { seq: u64, result: Result<AlbumDetail, String> },
    Artist { seq: u64, result: Result<ArtistDetail, String> },
    Playlist { seq: u64, result: Result<PlaylistDetail, String> },
    Mood { seq: u64, title: String, result: Result<Vec<Item>, String> },
    Audio { video_id: String, result: StreamBytes },
    Lyrics { video_id: String, result: Result<Lyrics, String> },
    OfflineList(Vec<OfflineItem>),
    Saved { video_id: String, result: Result<u64, String> },
    Deleted { video_id: String, result: Result<bool, String> },
    Online(bool),
    Artwork { url: String, bytes: Vec<u8> },
    Because { artist: String, items: Vec<Item> },
    SyncAsk(crate::sync::Ask),
    SyncEvent(crate::sync::SyncEvent),
    Update(Result<crate::updater::UpdateInfo, String>),
    UpdateProgress { received: u64, total: u64 },
    UpdateReady(Result<std::path::PathBuf, String>),
    Health(Result<bool, String>),
    Photo { id: String, result: Result<Option<String>, String> },
}

pub struct Jobs {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for Jobs {
    fn default() -> Self {
        Self::new()
    }
}

impl Jobs {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx }
    }

    pub fn spawn<F>(&self, f: F)
    where
        F: FnOnce(&Sender<Msg>) + Send + 'static,
    {
        let tx = self.tx.clone();
        std::thread::spawn(move || f(&tx));
    }

    pub fn sender(&self) -> Sender<Msg> {
        self.tx.clone()
    }

    pub fn drain(&self) -> Vec<Msg> {
        let mut out = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            out.push(msg);
        }
        out
    }
}
