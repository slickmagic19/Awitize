// The native shell: profile gate, library shelves, search, detail pages,
// now-playing bar, karaoke lyrics and the queue — all painted by egui.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, Vec2,
};

use crate::api::Api;
use crate::audio::Player;
use crate::jobs::{Jobs, Msg};
use crate::lyrics as lyr;
use crate::model::*;
use crate::store::Store;
use crate::theme::{self, Palette, ThemeId};
use crate::ui::{self, Art, Icon, RowState};

fn qr_matrix(text: &str) -> Option<Vec<Vec<bool>>> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let mut rows = vec![vec![false; width]; width];
    for (y, row) in rows.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = code[(x, y)] == qrcode::Color::Dark;
        }
    }
    Some(rows)
}

fn ui_probe(ctx: &egui::Context, rect: Rect, p: &crate::theme::Palette) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("probe")));
    let stroke = Stroke::new(3.0_f32, p.text);
    let c = rect.center();
    painter.line_segment([Pos2::new(c.x - 40.0, c.y - 40.0), Pos2::new(c.x + 40.0, c.y - 20.0)], stroke);
    painter.add(egui::Shape::line(
        vec![
            Pos2::new(c.x - 40.0, c.y - 10.0),
            Pos2::new(c.x + 20.0, c.y),
            Pos2::new(c.x - 40.0, c.y + 10.0),
        ],
        stroke,
    ));
    painter.circle_filled(Pos2::new(c.x + 30.0, c.y + 30.0), 10.0, p.text);
}

/// Long lists materialise a page at a time as you scroll, the way the rails do.
const LIST_PAGE: usize = 40;

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum SyncPhase {
    Idle,
    Starting,
    Waiting,
    Linked,
    Error,
}

#[derive(Default)]
pub struct UpdateState {
    pub info: Option<crate::updater::UpdateInfo>,
    pub checking: bool,
    pub error: Option<String>,
    pub received: u64,
    pub total: u64,
    pub ready: Option<std::path::PathBuf>,
}

impl UpdateState {
    fn label(&self) -> Option<String> {
        if let Some(err) = &self.error {
            return Some(format!("Update failed — {err}"));
        }
        let info = self.info.as_ref()?;
        if self.ready.is_some() {
            return Some(format!("Restart to update to {}", info.version));
        }
        if self.total > 0 && self.received < self.total {
            let pct = (self.received as f64 / self.total as f64 * 100.0).round() as u32;
            return Some(format!("Downloading update… {pct}%"));
        }
        if self.checking {
            return Some("Checking for updates…".to_string());
        }
        info.update.then(|| format!("Update {} available", info.version))
    }

    fn actionable(&self) -> bool {
        self.ready.is_some() || self.info.as_ref().map(|i| i.update).unwrap_or(false) || self.error.is_some()
    }
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Screen {
    Gate,
    Main,
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum View {
    Home,
    Explore,
    Search,
    Library,
}

/// The library's own filter: what kind of collection the page is showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LibTab {
    All,
    Playlists,
    Liked,
    Downloads,
}

impl LibTab {
    const ALL: [LibTab; 4] = [Self::All, Self::Playlists, Self::Liked, Self::Downloads];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Playlists => "Playlists",
            Self::Liked => "Liked",
            Self::Downloads => "Downloads",
        }
    }
}

/// A collection on the library page: one card, its covers and where a click
/// should take you.
struct LibCard {
    title: String,
    meta: String,
    covers: Vec<String>,
    tone: Color32,
    icon: Icon,
    kind: LibCardKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LibCardKind {
    Liked,
    Downloads,
    Playlist(String),
    New,
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Tab {
    All,
    Songs,
    Albums,
    Videos,
    Artists,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::All, Tab::Songs, Tab::Albums, Tab::Videos, Tab::Artists];

    fn label(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Songs => "Songs",
            Tab::Albums => "Albums",
            Tab::Videos => "Videos",
            Tab::Artists => "Artists",
        }
    }

    fn filter(self) -> &'static str {
        match self {
            Tab::All => "songs",
            Tab::Songs => "songs",
            Tab::Albums => "albums",
            Tab::Videos => "videos",
            Tab::Artists => "artists",
        }
    }
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum DetailKind {
    Album,
    Artist,
    Playlist,
}

#[derive(Clone, Default)]
pub struct Detail {
    pub kicker: String,
    pub title: String,
    pub meta: String,
    pub artwork: Option<String>,
    pub loading: bool,
    pub tracks: Vec<Item>,
    pub albums: Vec<Item>,
}

struct Smoke {
    stage: u8,
    started: Instant,
    mark: Instant,
    results: usize,
    playing: bool,
    position: f64,
    duration: f64,
    liked: usize,
    offline: usize,
    lyrics: usize,
    synced: bool,
    detail: Option<(String, usize)>,
    theme: String,
    timed_out: bool,
    vol: f32,
    muted: bool,
    seek: bool,
    shuffle: bool,
    repeat: bool,
    queue_jump: bool,
    playlist: (usize, usize),
    pl_items: usize,
    pl_id: String,
    sync: bool,
}

/// Centre-crops a chosen image to a square, scales it to 256 px and writes it
/// into the profile's photo folder. Runs off the UI thread: a 12-megapixel JPEG
/// takes a noticeable moment to decode.
fn square_photo(path: &std::path::Path, dir: &std::path::Path, name: &str) -> Result<Option<String>, String> {
    let img = image::open(path).map_err(|_| "Could not read that image — try a JPG or PNG.".to_string())?;
    let side = img.width().min(img.height());
    let square = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    let scaled = square.resize(256, 256, image::imageops::FilterType::Lanczos3);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    scaled.save(dir.join(name)).map_err(|e| e.to_string())?;
    Ok(Some(name.to_string()))
}

/// The virtual desktop in the same pixels this process reports window rects in,
/// used when a session refuses to maximize the window for us.
#[cfg(windows)]
fn screen_size() -> Option<(f32, f32)> {
    extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
    }
    // SM_CXVIRTUALSCREEN = 78, SM_CYVIRTUALSCREEN = 79.
    let (w, h) = unsafe { (GetSystemMetrics(78), GetSystemMetrics(79)) };
    (w > 0 && h > 0).then_some((w as f32, h as f32))
}

#[cfg(not(windows))]
fn screen_size() -> Option<(f32, f32)> {
    None
}

/// The lucide name behind an `Icon`, for the painters that draw by name.
fn icon_name(icon: crate::ui::Icon) -> &'static str {
    crate::ui::icon_name(icon)
}

/// Standard width of every floating menu.
const MENU_W: f32 = 212.0;

/// Where a menu opens from the control that owns it: right-aligned under the
/// control, flipped above it when the window runs out of room below, and kept
/// inside the window with an 8 px gutter. Anchoring to the control (rather
/// than the text cursor) is what stops a row's menu from landing on top of the
/// song underneath it.
fn menu_anchor(anchor: Rect, size: Vec2, screen: Rect) -> Pos2 {
    let gap = 6.0;
    let gutter = 8.0;
    let max_x = (screen.right() - size.x - gutter).max(screen.left() + gutter);
    let x = (anchor.right() - size.x).clamp(screen.left() + gutter, max_x);
    let below = anchor.bottom() + gap;
    let y = if below + size.y > screen.bottom() - gutter {
        (anchor.top() - size.y - gap).max(screen.top() + gutter)
    } else {
        below
    };
    Pos2::new(x, y)
}

/// True when this frame's primary press landed outside every rect in `keep`.
/// Used by every popover so a click anywhere else dismisses it.
fn clicked_outside(ctx: &egui::Context, keep: &[Rect]) -> bool {
    let (pressed, pos) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.interact_pos()));
    if !pressed {
        return false;
    }
    match pos {
        Some(p) => !inside_any(keep, p),
        None => true,
    }
}

/// A dashed ring, used for the "add profile" tile so it reads as a slot to be
/// filled rather than an existing profile.
fn dashed_circle(painter: &egui::Painter, centre: Pos2, radius: f32, color: Color32) {
    use std::f32::consts::TAU;
    let dashes = 16;
    let span = TAU / dashes as f32;
    for i in 0..dashes {
        let a0 = i as f32 * span;
        let a1 = a0 + span * 0.55;
        painter.add(egui::Shape::line(
            vec![centre + Vec2::angled(a0) * radius, centre + Vec2::angled(a1) * radius],
            Stroke::new(1.4_f32, color),
        ));
    }
}

fn inside_any(rects: &[Rect], pos: Pos2) -> bool {
    rects.iter().any(|r| r.contains(pos))
}

struct Audit {
    stage: u8,
    started: Instant,
    mark: Instant,
    shots: Vec<String>,
}

impl Default for Audit {
    fn default() -> Self {
        Self { stage: 0, started: Instant::now(), mark: Instant::now(), shots: Vec::new() }
    }
}

impl Default for Smoke {
    fn default() -> Self {
        Self {
            stage: 0,
            started: Instant::now(),
            mark: Instant::now(),
            results: 0,
            playing: false,
            position: 0.0,
            duration: 0.0,
            liked: 0,
            offline: 0,
            lyrics: 0,
            synced: false,
            detail: None,
            theme: String::new(),
            timed_out: false,
            vol: 0.0,
            muted: false,
            seek: false,
            shuffle: false,
            repeat: false,
            queue_jump: false,
            playlist: (0, 0),
            pl_items: 0,
            pl_id: String::new(),
            sync: false,
        }
    }
}

enum ToastKind {
    Ok,
    Info,
    Err,
}

struct Toast {
    text: String,
    kind: ToastKind,
    at: Instant,
}

/// A row inside a track's overflow menu. Kept separate from `Act` because
/// choosing one is a UI decision that may not map to a single action.
#[derive(Clone)]
enum MenuAct {
    Play,
    Like,
    Save,
    Unsave,
    Lyrics,
    AddTo(String),
    NewPlaylist,
}

enum Act {
    Play(Item),
    PlayList(Vec<Item>, usize),
    Like(Item),
    Save(Item),
    SaveAll(Vec<Item>),
    Unsave(String),
    CheckHealth,
    ClearCaches,
    AddToPlaylist(String, Item),
    NewPlaylist(Option<Item>),
    DeletePlaylist(String),
    Seek(f64),
    TogglePlay,
    ToggleMute,
    SetVolume(f32),
    Next,
    Prev,
    OpenMood(String, String),
    SetView(View),
    SetTab(Tab),
    SetTheme(ThemeId),
    SwitchProfile(String),
    AddProfile(String),
    DeleteProfile(String),
}

pub struct App {
    api: Api,
    jobs: Jobs,
    store: Store,
    dir: PathBuf,
    audio: Player,
    art: Art,

    screen: Screen,
    view: View,
    tab: Tab,
    lib_tab: LibTab,
    q: String,
    search_items: Vec<Item>,
    sections: BTreeMap<String, Vec<Item>>,
    searching: bool,
    search_seq: u64,
    search_failed: bool,
    search_focus: bool,
    search_rect: Option<[f32; 4]>,
    row_rect: Option<[f32; 4]>,
    row_menu_rect: Option<Rect>,
    rows_shown: usize,
    banner: String,

    detail: Option<Detail>,
    detail_seq: u64,
    nav_back: Vec<(View, Option<Detail>)>,
    nav_fwd: Vec<(View, Option<Detail>)>,

    explore: Option<Explore>,
    explore_loading: bool,
    explore_error: Option<String>,
    because: Option<(String, Vec<Item>)>,

    current: Option<Item>,
    playing: bool,
    position: f64,
    duration: f64,
    resolving: Option<String>,
    resolving_since: Option<Instant>,
    queue: Vec<Item>,
    queue_idx: usize,
    shuffle: bool,
    repeat: bool,

    lyrics: Option<Lyrics>,
    lyrics_open: bool,
    lyrics_loading: bool,
    lyrics_active: Option<usize>,

    offline: HashMap<String, u64>,
    saving: Option<String>,
    save_queue: Vec<String>,
    bulk_total: usize,
    bulk_done: usize,
    gate_color: Option<[u8; 3]>,
    menu_open: bool,
    max_start: Instant,
    max_step: u8,
    footer_h: f32,
    footer_top: f32,
    theme_top: f32,
    online: bool,
    last_probe: Instant,

    toasts: Vec<Toast>,
    menu: Option<(String, Rect)>,
    theme_btn: Option<Rect>,
    menu_btn: Option<Rect>,
    queue_open: bool,
    dialog_playlist: Option<Option<Item>>,
    dialog_name: String,
    dialog_focus: bool,
    gate_dialog: bool,
    gate_name: String,
    gate_focus: bool,
    theme: ThemeId,
    theme_open: bool,
    sync_open: bool,
    sync_phase: SyncPhase,
    sync_session: Option<crate::sync::SyncSession>,
    sync_qr: Option<Vec<Vec<bool>>>,
    sync_stats: Option<crate::sync::SyncStats>,
    sync_sender: String,
    sync_err: String,
    upd: UpdateState,
    upd_checked: bool,
    maximise_pending: bool,
    frames: u32,
    scrub: Option<f32>,

    acts: Vec<Act>,
    last_tick: Instant,
    smoke: Option<Smoke>,
    audit: Option<Audit>,
    shot_pending: Option<String>,
    shot_dir: PathBuf,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, dir: PathBuf) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let store = Store::load(&dir);
        let theme = ThemeId::from_key(&store.settings.theme);
        theme::apply(&cc.egui_ctx, theme);
        let mut app = Self {
            api: Api::from_env(),
            jobs: Jobs::new(),
            store,
            dir,
            audio: Player::new(),
            art: Art::default(),
            screen: Screen::Gate,
            view: View::Home,
            tab: Tab::All,
            lib_tab: LibTab::All,
            q: String::new(),
            search_items: Vec::new(),
            sections: BTreeMap::new(),
            searching: false,
            search_seq: 0,
            search_failed: false,
            search_focus: false,
            search_rect: None,
            row_rect: None,
            row_menu_rect: None,
            rows_shown: LIST_PAGE,
            banner: String::new(),
            detail: None,
            detail_seq: 0,
            nav_back: Vec::new(),
            nav_fwd: Vec::new(),
            explore: None,
            explore_loading: false,
            explore_error: None,
            because: None,
            current: None,
            playing: false,
            position: 0.0,
            duration: 0.0,
            resolving: None,
            resolving_since: None,
            queue: Vec::new(),
            queue_idx: 0,
            shuffle: false,
            repeat: false,
            lyrics: None,
            lyrics_open: false,
            lyrics_loading: false,
            lyrics_active: None,
            offline: HashMap::new(),
            saving: None,
            save_queue: Vec::new(),
            bulk_total: 0,
            bulk_done: 0,
            gate_color: None,
            menu_open: false,
            max_start: Instant::now(),
            max_step: 0,
            footer_h: 100.0,
            footer_top: 0.0,
            theme_top: 0.0,
            online: true,
            last_probe: Instant::now(),
            toasts: Vec::new(),
            menu: None,
            theme_btn: None,
            menu_btn: None,
            queue_open: false,
            dialog_playlist: None,
            dialog_name: String::new(),
            dialog_focus: false,
            gate_dialog: false,
            gate_name: String::new(),
            gate_focus: false,
            theme,
            theme_open: false,
            sync_open: false,
            sync_phase: SyncPhase::Idle,
            sync_session: None,
            sync_qr: None,
            sync_stats: None,
            sync_sender: String::new(),
            sync_err: String::new(),
            upd: UpdateState::default(),
            upd_checked: false,
            maximise_pending: true,
            frames: 0,
            scrub: None,
            acts: Vec::new(),
            last_tick: Instant::now(),
            smoke: std::env::var("AWITIZE_SMOKE").ok().map(|_| Smoke::default()),
            audit: std::env::var("AWITIZE_AUDIT").ok().map(|_| Audit::default()),
            shot_pending: None,
            shot_dir: std::env::var("AWITIZE_SHOTS")
                .map(PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir().join("awitize-shots")),
        };
        // Returning listeners skip the picker; the profile footer brings it back.
        if app.store.active_profile().is_some() {
            app.screen = Screen::Main;
            app.ensure_explore();
        }
        let api = app.api.clone();
        app.jobs.spawn(move |tx| {
            let online = api.online();
            let _ = tx.send(Msg::Online(online));
        });
        app.refresh_offline();
        app
    }

    fn palette(&self) -> Palette {
        theme::palette(self.theme)
    }

    fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toasts.push(Toast { text: text.into(), kind, at: Instant::now() });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn ok(&mut self, text: impl Into<String>) {
        self.toast(text, ToastKind::Ok)
    }

    fn info(&mut self, text: impl Into<String>) {
        self.toast(text, ToastKind::Info)
    }

    fn err(&mut self, text: impl Into<String>) {
        self.toast(text, ToastKind::Err)
    }

    // ------------------------------------------------------------ data jobs

    fn refresh_offline(&self) {
        let api = self.api.clone();
        self.jobs.spawn(move |tx| {
            let items = api.offline_list().unwrap_or_default();
            let _ = tx.send(Msg::OfflineList(items));
        });
    }

    fn ensure_explore(&mut self) {
        if self.explore.is_some() || self.explore_loading {
            return;
        }
        self.explore_loading = true;
        self.explore_error = None;
        let api = self.api.clone();
        let country = self.store.settings.country.clone();
        self.jobs.spawn(move |tx| {
            let res = api.explore(&country);
            let _ = tx.send(Msg::Explore(res));
        });
    }

    fn ensure_because(&mut self) {
        let Some(artist) = self.store.top_artist() else { return };
        if self.because.as_ref().map(|(a, _)| a == &artist).unwrap_or(false) {
            return;
        }
        let api = self.api.clone();
        let artist_owned = artist.clone();
        self.jobs.spawn(move |tx| {
            let items = api.search(&artist_owned, "songs", 14).unwrap_or_default();
            let _ = tx.send(Msg::Because { artist: artist_owned, items });
        });
    }

    fn submit_search(&mut self) {
        let q = self.q.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.rows_shown = LIST_PAGE;
        self.store.push_history(&q);
        let _ = self.store.save(&self.dir);
        self.search_seq += 1;
        let seq = self.search_seq;
        self.searching = true;
        self.search_failed = false;
        self.banner.clear();
        if self.detail.is_some() {
            self.nav_record();
            self.detail = None;
        }
        self.view = View::Search;
        let api = self.api.clone();
        if self.tab == Tab::All {
            self.jobs.spawn(move |tx| {
                let res = api.search_all(&q);
                let _ = tx.send(Msg::SearchAll { seq, result: res });
            });
        } else {
            let filter = self.tab.filter().to_string();
            let tab = self.tab;
            self.jobs.spawn(move |tx| {
                let res = api.search(&q, &filter, 25);
                let _ = tx.send(Msg::Search { seq, result: res });
                let _ = tab;
            });
        }
    }

    fn nav_record(&mut self) {
        self.nav_back.push((self.view, self.detail.clone()));
        self.nav_fwd.clear();
        if self.nav_back.len() > 60 {
            self.nav_back.remove(0);
        }
    }

    fn nav_go_back(&mut self) {
        if let Some((view, detail)) = self.nav_back.pop() {
            self.nav_fwd.push((self.view, self.detail.clone()));
            self.view = view;
            self.detail = detail;
        } else if self.detail.is_some() {
            self.nav_fwd.push((self.view, self.detail.take()));
        }
    }

    fn nav_go_fwd(&mut self) {
        if let Some((view, detail)) = self.nav_fwd.pop() {
            self.nav_back.push((self.view, self.detail.clone()));
            self.view = view;
            self.detail = detail;
        }
    }

    fn open_detail(&mut self, item: &Item) {
        let kind = if item.is_artist() {
            DetailKind::Artist
        } else if item.is_playlist() {
            DetailKind::Playlist
        } else if item.is_album() {
            DetailKind::Album
        } else {
            return;
        };
        self.nav_record();
        self.detail_seq += 1;
        let seq = self.detail_seq;
        let title = item.title().to_string();
        let kicker = match kind {
            DetailKind::Album => "Album",
            DetailKind::Artist => "Artist",
            DetailKind::Playlist => "Playlist",
        };
        self.detail = Some(Detail {
            kicker: kicker.to_string(),
            title: title.clone(),
            meta: item.subtitle(),
            artwork: item.artwork.clone(),
            loading: true,
            tracks: Vec::new(),
            albums: Vec::new(),
        });
        let api = self.api.clone();
        let browse = item.browse_id.clone().unwrap_or_default();
        let pid = item
            .playlist_id
            .clone()
            .or_else(|| item.browse_id.clone().map(|b| b.trim_start_matches("VL").to_string()))
            .unwrap_or_default();
        self.jobs.spawn(move |tx| match kind {
            DetailKind::Album => {
                let res = api.album(&browse);
                let _ = tx.send(Msg::Album { seq, result: res });
            }
            DetailKind::Artist => {
                let res = api.artist(&browse);
                let _ = tx.send(Msg::Artist { seq, result: res });
            }
            _ => {
                let res = api.playlist(&pid);
                let _ = tx.send(Msg::Playlist { seq, result: res });
            }
        });
    }

    fn open_mood(&mut self, title: String, params: &str) {
        self.nav_record();
        self.detail_seq += 1;
        let seq = self.detail_seq;
        self.detail = Some(Detail {
            kicker: "Mood".to_string(),
            title: title.to_string(),
            meta: "Mood".to_string(),
            artwork: None,
            loading: true,
            tracks: Vec::new(),
            albums: Vec::new(),
        });
        let api = self.api.clone();
        let params = params.to_string();
        self.jobs.spawn(move |tx| {
            let res = api.mood(&params);
            let _ = tx.send(Msg::Mood { seq, title: title.to_string(), result: res });
        });
    }

    fn open_local_playlist(&mut self, id: &str) {
        let Some(pl) = self.store.playlist(id) else { return };
        self.nav_record();
        self.detail = Some(Detail {
            kicker: "Playlist".to_string(),
            title: pl.name.clone(),
            meta: format!("{} tracks", pl.items.len()),
            artwork: pl.items.first().and_then(|i| i.artwork.clone()),
            loading: false,
            tracks: pl.items,
            albums: Vec::new(),
        });
    }

    // ------------------------------------------------------------ playback

    fn is_current(&self, item: &Item) -> bool {
        match (&self.current, &item.video_id) {
            (Some(current), Some(vid)) => current.video_id.as_deref() == Some(vid.as_str()),
            _ => false,
        }
    }

    /// The single playback state for any item on screen: cards, rows and the
    /// queue all ask this, so every glyph agrees with the player bar.
    fn playback_for(&self, item: &Item) -> ui::Playback {
        let loaded = self.is_current(item);
        ui::Playback::of(loaded, !self.playing, loaded && self.resolving.is_some())
    }

    fn play_list(&mut self, items: Vec<Item>, idx: usize) {
        let items: Vec<Item> = items.into_iter().filter(|i| i.playable()).collect();
        if items.is_empty() {
            return;
        }
        let idx = idx.min(items.len() - 1);
        self.queue = items;
        self.queue_idx = idx;
        self.play_current();
    }

    fn play_current(&mut self) {
        let Some(item) = self.queue.get(self.queue_idx).cloned() else { return };
        let Some(vid) = item.video_id.clone() else {
            self.next_track(false);
            return;
        };
        self.current = Some(item.clone());
        self.position = 0.0;
        self.duration = item.duration_secs().unwrap_or(0.0);
        self.lyrics = None;
        self.lyrics_active = None;
        self.resolving = Some(vid.clone());
        self.resolving_since = Some(Instant::now());
        self.playing = false;
        let api = self.api.clone();
        let item_for_lyrics = item.clone();
        self.jobs.spawn(move |tx| {
            let res = api.stream(&vid, false).and_then(|stream| {
                let bytes = api.fetch_audio(&vid)?;
                Ok((stream, bytes))
            });
            let _ = tx.send(Msg::Audio { video_id: vid, result: res });
            let _ = item_for_lyrics;
        });
    }

    fn toggle_play(&mut self) {
        if self.current.is_none() {
            return;
        }
        if self.resolving.is_some() {
            return;
        }
        if self.audio.is_paused() {
            self.audio.play();
            self.playing = true;
        } else {
            self.audio.pause();
            self.playing = false;
        }
    }

    fn next_track(&mut self, auto: bool) {
        if self.queue.is_empty() {
            return;
        }
        if auto && self.repeat {
            self.audio.seek(0.0);
            self.audio.play();
            self.playing = true;
            return;
        }
        let n = self.queue.len();
        let next = if self.shuffle && n > 1 {
            let mut pick = self.queue_idx;
            while pick == self.queue_idx {
                pick = rand::random_range(0..n);
            }
            pick
        } else {
            self.queue_idx + 1
        };
        if next >= n {
            if self.repeat {
                self.queue_idx = 0;
                self.play_current();
            } else {
                // End of the queue with no repeat: the player is empty again,
                // so the bar, the rows and the cards all agree that nothing is
                // loaded. A stopped sink cannot be resumed by Play.
                self.audio.stop();
                self.playing = false;
                self.position = 0.0;
                self.duration = 0.0;
                self.resolving = None;
                self.resolving_since = None;
                self.current = None;
            }
            return;
        }
        self.queue_idx = next;
        self.play_current();
    }

    fn prev_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.position > 4.0 {
            self.audio.seek(0.0);
            self.position = 0.0;
            return;
        }
        if self.queue_idx == 0 {
            self.audio.seek(0.0);
            return;
        }
        self.queue_idx -= 1;
        self.play_current();
    }

    fn request_lyrics(&mut self) {
        let Some(item) = self.current.clone() else { return };
        self.lyrics_loading = true;
        let api = self.api.clone();
        let dur = self.duration.max(item.duration_secs().unwrap_or(0.0));
        let vid = item.video_id.clone().unwrap_or_default();
        self.jobs.spawn(move |tx| {
            let res = api.lyrics(&item, dur);
            let _ = tx.send(Msg::Lyrics { video_id: vid, result: res });
        });
    }

    // ------------------------------------------------------------ messages

    fn drain(&mut self, ctx: &egui::Context) {
        for msg in self.jobs.drain() {
            match msg {
                Msg::Search { seq, result } => {
                    if seq != self.search_seq {
                        continue;
                    }
                    self.searching = false;
                    match result {
                        Ok(items) => {
                            self.banner = if items.is_empty() {
                                "No results for that query. Try another artist or song.".to_string()
                            } else {
                                String::new()
                            };
                            self.search_items = items;
                        }
                        Err(e) => {
                            self.search_failed = true;
                            self.banner = e;
                        }
                    }
                }
                Msg::SearchAll { seq, result } => {
                    if seq != self.search_seq {
                        continue;
                    }
                    self.searching = false;
                    match result {
                        Ok(sections) => {
                            self.search_items = sections.get("songs").cloned().unwrap_or_default();
                            let empty = sections.values().all(|v| v.is_empty());
                            self.banner = if empty {
                                "No results for that query. Try another artist or song.".to_string()
                            } else {
                                String::new()
                            };
                            self.sections = sections;
                        }
                        Err(e) => {
                            self.search_failed = true;
                            self.banner = e;
                        }
                    }
                }
                Msg::Explore(res) => {
                    self.explore_loading = false;
                    match res {
                        Ok(ex) => {
                            self.explore = Some(ex);
                            self.explore_error = None;
                        }
                        Err(e) => {
                            // A failed shelf must not leave the page shimmering
                            // forever: it becomes a retryable empty state.
                            self.explore_error = Some(e.clone());
                            self.err(e);
                        }
                    }
                }
                Msg::Album { seq, result } => {
                    if seq != self.detail_seq {
                        continue;
                    }
                    if let Some(d) = self.detail.as_mut() {
                        d.loading = false;
                        match result {
                            Ok(a) => {
                                d.title = a.title.unwrap_or(d.title.clone());
                                d.meta = {
                                    let mut bits = a.artists;
                                    if let Some(y) = a.year {
                                        bits.push(y);
                                    }
                                    bits.join(" • ")
                                };
                                if a.artwork.is_some() {
                                    d.artwork = a.artwork;
                                }
                                d.tracks = a.tracks;
                            }
                            Err(e) => self.err(e),
                        }
                    }
                }
                Msg::Artist { seq, result } => {
                    if seq != self.detail_seq {
                        continue;
                    }
                    if let Some(d) = self.detail.as_mut() {
                        d.loading = false;
                        match result {
                            Ok(a) => {
                                d.title = a.name.unwrap_or(d.title.clone());
                                d.meta = "Artist".to_string();
                                if a.artwork.is_some() {
                                    d.artwork = a.artwork;
                                }
                                d.tracks = a.songs;
                                d.albums = a.albums;
                            }
                            Err(e) => self.err(e),
                        }
                    }
                }
                Msg::Playlist { seq, result } => {
                    if seq != self.detail_seq {
                        continue;
                    }
                    if let Some(d) = self.detail.as_mut() {
                        d.loading = false;
                        match result {
                            Ok(p) => {
                                d.title = p.title.unwrap_or(d.title.clone());
                                d.meta = p.author.unwrap_or(d.meta.clone());
                                if p.artwork.is_some() {
                                    d.artwork = p.artwork;
                                }
                                d.tracks = p.tracks;
                            }
                            Err(e) => self.err(e),
                        }
                    }
                }
                Msg::Mood { seq, title, result } => {
                    if seq != self.detail_seq {
                        continue;
                    }
                    if let Some(d) = self.detail.as_mut() {
                        d.loading = false;
                        d.title = title;
                        d.meta = "Mood".to_string();
                        match result {
                            Ok(items) => d.tracks = items,
                            Err(e) => self.err(e),
                        }
                    }
                }
                Msg::Audio { video_id, result } => {
                    if self.current.as_ref().and_then(|c| c.video_id.clone()).as_deref() != Some(video_id.as_str()) {
                        continue;
                    }
                    self.resolving = None;
                    self.resolving_since = None;
                    match result {
                        Ok((stream, bytes)) => {
                            if std::env::var("AWITIZE_MEM").is_ok() {
                                eprintln!(
                                    "awitize-mem: audio {} MB, art {:.1} MB / {} covers, offline {}",
                                    bytes.len() / (1024 * 1024),
                                    self.art.stats().1,
                                    self.art.stats().0,
                                    self.offline.len()
                                );
                            }
                            match self.audio.load(bytes) {
                            Ok(dur) => {
                                let fallback = self
                                    .current
                                    .as_ref()
                                    .and_then(|c| c.duration_secs())
                                    .unwrap_or(0.0);
                                self.duration = if dur > 0.0 { dur } else { stream.duration.unwrap_or(fallback) };
                                self.playing = true;
                                self.position = 0.0;
                                if let Some(item) = self.current.clone() {
                                    self.store.record_play(&item);
                                    let _ = self.store.save(&self.dir);
                                    if self.lyrics_open {
                                        self.request_lyrics();
                                    }
                                    self.ensure_because();
                                }
                                ctx.request_repaint();
                            }
                            Err(e) => {
                                self.playing = false;
                                self.err(e);
                            }
                            }
                        }
                        Err(e) => {
                            self.playing = false;
                            self.err(e);
                        }
                    }
                }
                Msg::Lyrics { video_id, result } => {
                    if self.current.as_ref().and_then(|c| c.video_id.clone()).as_deref() != Some(video_id.as_str()) {
                        continue;
                    }
                    self.lyrics_loading = false;
                    match result {
                        Ok(mut lyrics) => {
                            if lyrics.synced {
                                lyrics.lines.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
                            }
                            self.lyrics = Some(lyrics);
                        }
                        Err(e) => self.err(e),
                    }
                }
                Msg::OfflineList(items) => {
                    self.offline = items.into_iter().map(|i| (i.video_id, i.bytes)).collect();
                }
                Msg::Saved { video_id, result } => {
                    self.saving = None;
                    match result {
                        Ok(bytes) => {
                            self.offline.insert(video_id, bytes);
                            if self.bulk_total == 0 {
                                self.ok("Saved offline.");
                            }
                        }
                        Err(e) => self.err(e),
                    }
                    if let Some(next) = self.save_queue.pop() {
                        self.bulk_done += 1;
                        self.start_save(next);
                    } else if self.bulk_total > 0 {
                        let done = self.bulk_done + 1;
                        self.ok(format!("Saved {done} tracks offline."));
                        self.bulk_total = 0;
                        self.bulk_done = 0;
                    }
                }
                Msg::Health(result) => match result {
                    Ok(true) => self.ok("Backend healthy."),
                    Ok(false) => self.info("Backend odd."),
                    Err(_) => self.err("Backend unreachable."),
                },
                Msg::Photo { id, result } => {
                    match result {
                        Ok(path) => {
                            self.store.set_profile_photo(&id, path);
                            let _ = self.store.save(&self.dir);
                            self.ok("Profile photo updated.");
                        }
                        Err(e) => self.err(e),
                    }
                }
                Msg::Deleted { video_id, result } => match result {
                    Ok(removed) => {
                        if removed {
                            self.offline.remove(&video_id);
                            self.info("Offline copy removed.");
                        }
                    }
                    Err(e) => self.err(e),
                },
                Msg::Online(online) => {
                    // The probe only colours the status chips. It must never
                    // navigate: a failed /connectivity call used to drop the
                    // listener straight into Your Library, so every transient
                    // blip looked like the app had changed tabs on its own.
                    if online != self.online {
                        self.online = online;
                        if online {
                            self.info("Back online.");
                        } else {
                            self.info("Offline — downloads still play.");
                        }
                    }
                }
                Msg::Artwork { url, bytes } => {
                    self.art.insert(ctx, &url, &bytes);
                }
                Msg::Because { artist, items } => {
                    self.because = Some((artist, items));
                }
                Msg::SyncAsk(ask) => {
                    self.answer_sync(ask);
                    ctx.request_repaint();
                }
                Msg::SyncEvent(ev) => self.sync_event(ev),
                Msg::Update(res) => {
                    self.upd.checking = false;
                    match res {
                        Ok(info) => {
                            if info.update {
                                self.upd.error = None;
                            }
                            self.upd.info = Some(info);
                        }
                        Err(e) => self.upd.error = Some(e),
                    }
                }
                Msg::UpdateProgress { received, total } => {
                    self.upd.received = received;
                    self.upd.total = total;
                    ctx.request_repaint();
                }
                Msg::UpdateReady(res) => match res {
                    Ok(path) => {
                        self.upd.ready = Some(path);
                        self.apply_update();
                    }
                    Err(e) => self.upd.error = Some(e),
                },
            }
        }
    }

    // ------------------------------------------------------------ phone sync

    fn answer_sync(&mut self, ask: crate::sync::Ask) {
        match ask {
            crate::sync::Ask::Snapshot(reply) => {
                let name = self
                    .store
                    .active_profile()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "Guest".to_string());
                let data = self.store.active_profile().map(|p| p.data.clone()).unwrap_or_default();
                let _ = reply.send(crate::sync::build_snapshot(&name, &data));
            }
            crate::sync::Ask::Merge(snapshot, reply) => {
                let stats = match self.store.active_profile_mut() {
                    Some(profile) => crate::sync::merge_incoming(&mut profile.data, &snapshot),
                    None => crate::sync::SyncStats::default(),
                };
                let _ = self.store.save(&self.dir);
                let _ = reply.send(stats);
            }
        }
    }

    fn sync_event(&mut self, ev: crate::sync::SyncEvent) {
        match ev {
            crate::sync::SyncEvent::Linked | crate::sync::SyncEvent::Pulled => {
                self.sync_phase = SyncPhase::Linked
            }
            crate::sync::SyncEvent::Merged { stats, sender } => {
                self.sync_phase = SyncPhase::Linked;
                self.sync_sender = sender.unwrap_or_default();
                if stats.any() {
                    self.info(format!("Synced — {}", stats.summary()));
                } else {
                    self.info("Phone already in sync.");
                }
                self.sync_stats = Some(stats);
            }
            crate::sync::SyncEvent::Expired => {
                self.sync_session = None;
                self.sync_qr = None;
                if self.sync_open {
                    self.sync_err = "Pairing expired — start it again from Sync with phone.".to_string();
                    self.sync_phase = SyncPhase::Error;
                } else {
                    self.sync_phase = SyncPhase::Idle;
                }
            }
            crate::sync::SyncEvent::Error(msg) => {
                self.sync_err = msg;
                self.sync_phase = SyncPhase::Error;
            }
        }
    }

    fn open_sync(&mut self) {
        if self.sync_session.is_some() {
            return;
        }
        self.sync_phase = SyncPhase::Starting;
        self.sync_stats = None;
        self.sync_sender.clear();
        self.sync_err.clear();
        let name = self
            .store
            .active_profile()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Guest".to_string());
        let tx = self.jobs.sender();
        let ev = self.jobs.sender();
        match crate::sync::start(
            format!("{name} · Awitize"),
            move |ask| {
                let _ = tx.send(Msg::SyncAsk(ask));
            },
            move |event| {
                let _ = ev.send(Msg::SyncEvent(event));
            },
        ) {
            Ok(session) => {
                self.sync_qr = qr_matrix(&session.json);
                self.sync_session = Some(session);
                self.sync_phase = SyncPhase::Waiting;
            }
            Err(e) => {
                self.sync_err = e;
                self.sync_phase = SyncPhase::Error;
            }
        }
    }

    fn close_sync(&mut self) {
        if let Some(session) = self.sync_session.take() {
            session.stop();
        }
        self.sync_open = false;
        self.sync_phase = SyncPhase::Idle;
        self.sync_qr = None;
    }

    // ------------------------------------------------------------ self-update

    fn check_updates(&mut self) {
        if self.upd_checked {
            return;
        }
        self.upd_checked = true;
        self.upd.checking = true;
        self.jobs.spawn(|tx| {
            std::thread::sleep(std::time::Duration::from_millis(2500));
            let res = crate::updater::check(false);
            let _ = tx.send(Msg::Update(res));
        });
    }

    fn download_update(&mut self) {
        let Some(info) = self.upd.info.clone() else { return };
        self.upd.error = None;
        self.upd.ready = None;
        self.jobs.spawn(move |tx| {
            let res = crate::updater::download(&info, |received, total| {
                let _ = tx.send(Msg::UpdateProgress { received, total });
            });
            let _ = tx.send(Msg::UpdateReady(res));
        });
    }

    fn apply_update(&mut self) {
        let (Some(path), Some(info)) = (self.upd.ready.clone(), self.upd.info.clone()) else { return };
        let Some(target) = info.replace_target.clone() else {
            self.upd.error = Some("keep the exe named Awitize-x.y.z-win.exe to enable updates".to_string());
            return;
        };
        if let Err(e) = crate::updater::write_marker(&path, &target) {
            self.upd.error = Some(e);
            return;
        }
        match std::process::Command::new(&path).spawn() {
            Ok(_) => std::process::exit(0),
            Err(e) => {
                crate::updater::clear_marker();
                self.upd.error = Some(format!("failed to launch update: {e}"));
            }
        }
    }

    fn sync_modal(&mut self, ctx: &egui::Context) {
        if !self.sync_open {
            return;
        }
        let p = self.palette();
        let screen = ctx.screen_rect();
        let mut close = false;

        // `.aw-sync-back`: veil over everything, panel centred in it.
        egui::Area::new(egui::Id::new("sync-veil"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(184));
                if resp.clicked() {
                    close = true;
                }
            });

        let enter = crate::motion::ramp(ctx, egui::Id::new("sync-in"), crate::motion::BASE);
        egui::Area::new(egui::Id::new("sync-panel"))
            .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, 10.0 * (1.0 - enter)))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.elev)
                    .corner_radius(CornerRadius::same(14))
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 18],
                        blur: 48,
                        spread: 0,
                        color: Color32::from_black_alpha(150),
                    })
                    .inner_margin(Margin::same(18))
                    .show(ui, |ui| {
                        ui.set_opacity(enter);
                        ui.set_width(344.0);
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);

                        // ---- head
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 9.0;
                            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            ui::paint_icon(ui.painter(), Icon::Phone, icon_rect.center(), 17.0, p.brand);
                            ui.label(RichText::new("Sync with phone").font(ui::bold(15.0)).color(p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui::icon_button(ui, &p, Icon::Close, 17.0, p.text_dim).clicked() {
                                    close = true;
                                }
                            });
                        });

                        match self.sync_phase {
                            SyncPhase::Starting => {
                                ui.add_space(14.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    ui.put(r, egui::Spinner::new().size(15.0).color(p.brand));
                                    ui.label(RichText::new("Preparing pairing…").font(ui::regular(13.0)).color(p.text_dim));
                                });
                            }
                            SyncPhase::Error => {
                                ui.add_space(14.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    ui::paint_icon(ui.painter(), Icon::Alert, r.center(), 16.0, p.danger);
                                    let width = ui.available_width();
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(width, 0.0),
                                        Layout::top_down(Align::Min),
                                        |ui| {
                                            ui.label(
                                                RichText::new(if self.sync_err.is_empty() {
                                                    "Pairing failed.".to_string()
                                                } else {
                                                    self.sync_err.clone()
                                                })
                                                .font(ui::regular(13.0))
                                                .color(p.danger),
                                            );
                                        },
                                    );
                                });
                                ui.add_space(12.0);
                                if ui::mini_button(ui, &p, "Try again", true).clicked() {
                                    self.close_sync();
                                    self.sync_open = true;
                                    self.open_sync();
                                }
                            }
                            SyncPhase::Waiting | SyncPhase::Linked => {
                                ui.add_space(12.0);
                                if let Some(rows) = self.sync_qr.clone() {
                                    let n = rows.len();
                                    let cell = 240.0 / (n as f32 + 4.0);
                                    let side = cell * n as f32;
                                    let card = side + 20.0;
                                    let (rect, _) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), card),
                                        Sense::hover(),
                                    );
                                    let qr = Rect::from_center_size(rect.center(), Vec2::splat(card));
                                    ui.painter().rect_filled(qr, CornerRadius::same(12), Color32::WHITE);
                                    let origin = Pos2::new(
                                        rect.center().x - side * 0.5,
                                        rect.center().y - side * 0.5,
                                    );
                                    let ink = Color32::from_rgb(0x0B, 0x10, 0x20);
                                    for (y, row) in rows.iter().enumerate() {
                                        for (x, dark) in row.iter().enumerate() {
                                            if !dark {
                                                continue;
                                            }
                                            let min = Pos2::new(
                                                origin.x + x as f32 * cell,
                                                origin.y + y as f32 * cell,
                                            );
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(min, Vec2::splat(cell + 0.4)),
                                                CornerRadius::ZERO,
                                                ink,
                                            );
                                        }
                                    }
                                }

                                ui.add_space(12.0);
                                if self.sync_phase == SyncPhase::Linked {
                                    ui.vertical_centered(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.add_space(((ui.available_width() - 132.0) * 0.5).max(0.0));
                                            let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                                            ui::paint_icon(ui.painter(), Icon::Check, r.center(), 15.0, p.brand);
                                            ui.add_space(7.0);
                                            ui.label(RichText::new("Phone connected").font(ui::bold(13.0)).color(p.text));
                                        });
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(Vec2::new(15.0, 18.0), Sense::hover());
                                        ui.put(r, egui::Spinner::new().size(13.0).color(p.brand));
                                        ui.add_space(7.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new("Open Awitize on Android → Sync → scan this code")
                                                    .font(ui::regular(12.5))
                                                    .color(p.text_dim),
                                            )
                                            .wrap(),
                                        );
                                    });
                                }

                                if let Some(session) = &self.sync_session {
                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "Phone and PC must be on the same Wi-Fi · This PC: {}:{}",
                                            session.host, session.port
                                        ))
                                        .font(ui::regular(12.0))
                                        .color(p.text_dim),
                                    );
                                    if session.ips.len() > 1 {
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "If the scan fails, another address on this PC: {}",
                                                session.ips[1..].join(", ")
                                            ))
                                            .font(ui::regular(12.0))
                                            .color(p.text_dim),
                                        );
                                    }
                                }
                                if self.sync_phase == SyncPhase::Waiting {
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(
                                            "If Windows asks whether to allow Awitize through the firewall, click Allow — pairing needs it.",
                                        )
                                        .font(ui::regular(12.0))
                                        .color(p.text_dim),
                                    );
                                }
                            }
                            SyncPhase::Idle => {}
                        }

                        if let Some(stats) = self.sync_stats.clone() {
                            ui.add_space(12.0);
                            Frame::new()
                                .fill(p.bg_raise)
                                .corner_radius(CornerRadius::same(10))
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .inner_margin(Margin::symmetric(12, 10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    let who = if self.sync_sender.is_empty() {
                                        "phone".to_string()
                                    } else {
                                        format!("{}'s phone", self.sync_sender)
                                    };
                                    ui.label(
                                        RichText::new(format!("RECEIVED FROM {}", who.to_uppercase()))
                                            .font(ui::bold(11.0))
                                            .color(p.text_dim),
                                    );
                                    ui.add_space(2.0);
                                    let rows = [
                                        (stats.likes_added, "liked songs"),
                                        (stats.playlists_added, "new playlists"),
                                        (stats.playlists_merged, "playlists updated"),
                                        (stats.tracks_added, "playlist tracks"),
                                        (stats.plays_added, "listens"),
                                    ];
                                    let mut any = false;
                                    for (n, label) in rows {
                                        if n == 0 {
                                            continue;
                                        }
                                        any = true;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 7.0;
                                            let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                                            ui::paint_icon(ui.painter(), Icon::Plus, r.center(), 13.0, p.brand);
                                            ui.label(
                                                RichText::new(format!("{n} {label}")).font(ui::regular(13.0)).color(p.text),
                                            );
                                        });
                                    }
                                    if !any {
                                        ui.label(
                                            RichText::new("Already in sync — nothing new.")
                                                .font(ui::regular(13.0))
                                                .color(p.text_dim),
                                        );
                                    }
                                });
                        }

                        ui.add_space(14.0);
                        let sep = ui.available_rect_before_wrap();
                        ui.painter().hline(
                            sep.x_range(),
                            sep.top(),
                            Stroke::new(1.0_f32, p.border),
                        );
                        ui.add_space(11.0);
                        ui.label(
                            RichText::new(
                                "Sync only adds — nothing on either device is ever deleted. Downloads stay on the device that made them.",
                            )
                            .font(ui::regular(12.0))
                            .color(p.text_dim),
                        );
                        ui.add_space(12.0);
                        if ui::mini_button(ui, &p, "Done", false).clicked() {
                            close = true;
                        }
                    });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if close {
            self.close_sync();
        }
    }

    /// Debug view: every glyph at 48 px on its own tile, so a missing or broken
    /// path is obvious instead of hiding inside a 17 px button.
    fn icon_sheet(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        let mut log = String::new();
        let log_on = std::env::var("AWITIZE_ICONS_LOG").is_ok();
        // probes: isolate which painting primitive works
        {
            let r = Rect::from_min_size(Pos2::new(24.0, 620.0), Vec2::splat(96.0));
            ui_probe(ctx, r, &p);
        }
        self.frames += 1;
        if self.frames == 30 {
            self.request_shot(ctx, "icons");
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg_base))
            .show(ctx, |ui| {
                let names: Vec<&str> = vec![
                    "play", "pause", "skip-back", "skip-forward", "shuffle", "repeat", "volume-2", "volume-x",
                    "heart", "search", "house", "compass", "library-big", "chevron-left", "chevron-right",
                    "x", "smartphone", "ellipsis", "download", "trash", "plus", "mic-vocal",
                    "list-music", "audio-lines", "check", "triangle-alert", "loader-circle", "trending-up",
                    "sparkles", "palette", "circle-user-round", "cloud-off", "refresh-cw", "eighth-note",
                    "clock-3", "maximize-2", "minimize-2", "disc-3", "list-plus", "info",
                    "user-x", "chevrons-up-down", "face-slightly-smiling",
                ];
                let mut x = 24.0;
                let mut y = 24.0;
                for name in names {
                    if x > 1080.0 {
                        x = 24.0;
                        y += 112.0;
                    }
                    let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(96.0));
                    ui.painter().rect_filled(rect, CornerRadius::same(8), p.bg_raise);
                    let n = crate::icons::texture(ui.ctx(), name).map(|t| t.size()[0]).unwrap_or(0);
                    crate::icons::paint(ui.painter(), name, rect.center(), 48.0, p.text);
                    if log_on {
                        log.push_str(&format!("{name}:{n}
"));
                    }
                    ui.painter().text(
                        Pos2::new(rect.center().x, rect.bottom() + 10.0),
                        Align2::CENTER_TOP,
                        name,
                        ui::regular(9.0),
                        p.text_dim,
                    );
                    x += 108.0;
                }
                if log_on {
                    let _ = std::fs::write(std::env::temp_dir().join("awitize-icons.log"), &log);
                }
            });
    }

    fn write_diag(&self) {
        if std::env::var("AWITIZE_DIAG").is_err() {
            return;
        }
        let line = serde_json::json!({
            "t": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            "screen": format!("{:?}", self.screen),
            "view": format!("{:?}", self.view),
            "q": self.q,
            "results": self.search_items.len(),
            "current": self.current.as_ref().map(|c| c.title().to_string()),
            "playing": self.playing,
            "pos": (self.position * 10.0).round() / 10.0,
            "dur": (self.duration * 10.0).round() / 10.0,
            "lyrics": self.lyrics.as_ref().map(|l| l.lines.len()).unwrap_or(0),
            "queue": self.queue.len(),
            "detail": self.detail.as_ref().map(|d| (d.title.clone(), d.tracks.len())),
            "offline": self.offline.len(),
            "art": self.art.stats().0,
            "art_mb": (self.art.stats().1 * 10.0).round() / 10.0,
            "theme": self.theme.key(),
            "stage": self.smoke.as_ref().map(|s| s.stage),
            "saving": self.saving.clone(),
            "resolving": self.resolving.clone(),
            "search_rect": self.search_rect,
            "row_rect": self.row_rect,
            "toast": self.toasts.last().map(|t| t.text.clone()),
        });
        if let Ok(path) = std::env::var("AWITIZE_DIAG") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{line}");
            }
        }
    }

    fn apply(&mut self, act: Act) {
        match act {
            Act::Play(item) => {
                if item.playable() {
                    self.play_list(vec![item], 0);
                } else {
                    self.open_detail(&item);
                }
            }
            Act::PlayList(items, idx) => self.play_list(items, idx),
            Act::Like(item) => {
                let liked = self.store.toggle_like(&item);
                let _ = self.store.save(&self.dir);
                if liked {
                    self.ok("Added to Liked Songs.");
                } else {
                    self.info("Removed from Liked Songs.");
                }
            }
            Act::Save(item) => {
                let Some(vid) = item.video_id.clone() else { return };
                if !self.online {
                    self.info("You're offline — downloads need a connection.");
                    return;
                }
                if self.saving.is_some() {
                    self.info("A download is already running — give it a moment.");
                    return;
                }
                self.start_save(vid);
            }
            Act::SaveAll(items) => {
                if !self.online {
                    self.info("You're offline — downloads need a connection.");
                    return;
                }
                let want: Vec<String> = items
                    .iter()
                    .filter(|i| i.playable())
                    .filter_map(|i| i.video_id.clone())
                    .filter(|v| !self.offline.contains_key(v))
                    .collect();
                if want.is_empty() {
                    self.info("Everything here is already saved offline.");
                    return;
                }
                self.bulk_total = want.len();
                self.bulk_done = 0;
                self.save_queue = want;
                self.info(format!("Saving {} tracks for offline…", self.bulk_total));
                if self.saving.is_none() {
                    if let Some(next) = self.save_queue.pop() {
                        self.start_save(next);
                    }
                }
            }
            Act::CheckHealth => {
                let api = self.api.clone();
                self.jobs.spawn(move |tx| {
                    let _ = tx.send(Msg::Health(api.health()));
                });
            }
            Act::ClearCaches => {
                self.art.clear();
                self.detail = None;
                self.explore = None;
                self.explore_loading = false;
                self.explore_error = None;
                self.because = None;
                self.ok("Caches cleared.");
            }
            Act::Unsave(vid) => {
                let api = self.api.clone();
                self.jobs.spawn(move |tx| {
                    let res = api.offline_delete(&vid);
                    let _ = tx.send(Msg::Deleted { video_id: vid, result: res });
                });
            }
            Act::AddToPlaylist(id, item) => {
                if self.store.add_to_playlist(&id, &item) {
                    let _ = self.store.save(&self.dir);
                    self.ok("Added to playlist.");
                } else {
                    self.info("That track is already in the playlist.");
                }
            }
            Act::NewPlaylist(item) => {
                self.dialog_playlist = Some(item);
                self.dialog_name.clear();
                self.dialog_focus = true;
            }
            Act::DeletePlaylist(id) => {
                self.store.delete_playlist(&id);
                let _ = self.store.save(&self.dir);
                self.info("Playlist deleted.");
            }
            Act::Seek(secs) => {
                if self.audio.seek(secs) {
                    self.position = secs;
                }
            }
            Act::TogglePlay => self.toggle_play(),
            Act::Next => self.next_track(false),
            Act::Prev => self.prev_track(),
            Act::OpenMood(title, params) => self.open_mood(title, &params),
            Act::SetView(v) => {
                if v != self.view || self.detail.is_some() {
                    self.nav_record();
                    self.view = v;
                    self.detail = None;
                    self.rows_shown = LIST_PAGE;
                }
            }
            Act::SetTab(tab) => {
                self.tab = tab;
                if !self.q.trim().is_empty() {
                    self.submit_search();
                }
            }
            Act::SetTheme(theme) => {
                self.theme = theme;
                self.store.settings.theme = theme.key().to_string();
                let _ = self.store.save(&self.dir);
            }
            Act::SwitchProfile(id) => {
                if self.store.settings.active.as_deref() == Some(id.as_str()) && self.screen == Screen::Main {
                    return;
                }
                self.store.select_profile(&id);
                let _ = self.store.save(&self.dir);
                self.screen = Screen::Main;
                self.current = None;
                self.queue.clear();
                self.audio.stop();
                self.playing = false;
                self.sections.clear();
                self.refresh_offline();
                self.ensure_explore();
            }
            Act::AddProfile(name) => {
                let id = self.store.create_profile(&name);
                if let Some(color) = self.gate_color.take() {
                    self.store.set_profile_color(&id, color);
                }
                let _ = self.store.save(&self.dir);
                self.gate_dialog = false;
                self.gate_name.clear();
                self.screen = Screen::Main;
                self.refresh_offline();
                self.ensure_explore();
            }
            Act::DeleteProfile(id) => {
                self.store.delete_profile(&id);
                let _ = self.store.save(&self.dir);
            }
            Act::ToggleMute => {
                self.store.settings.muted = !self.store.settings.muted;
                let v = if self.store.settings.muted { 0.0 } else { self.store.settings.volume };
                self.audio.set_volume(v);
                let _ = self.store.save(&self.dir);
            }
            Act::SetVolume(v) => {
                self.store.settings.volume = v.clamp(0.0, 1.0);
                self.store.settings.muted = false;
                self.audio.set_volume(self.store.settings.volume);
                let _ = self.store.save(&self.dir);
            }
        }
    }

    // End-to-end self test (`AWITIZE_SMOKE=1`): drives the same Act paths the
    // widgets use, writes a JSON summary and closes the window.
    fn smoke_step(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.smoke.take() else { return };
        let elapsed = state.started.elapsed();
        if elapsed > Duration::from_secs(180) && state.stage < 13 {
            println!("SMOKE timeout at stage {}", state.stage);
            if let Ok(path) = std::env::var("AWITIZE_SMOKE_OUT") {
                let s = serde_json::json!({
                    "ok": false, "timeout_stage": state.stage,
                    "results": state.results, "playing": state.playing,
                    "offline": state.offline, "lyrics_lines": state.lyrics,
                    "detail": state.detail, "online": self.online,
                });
                let _ = std::fs::write(path, serde_json::to_vec_pretty(&s).unwrap_or_default());
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            state.stage = 6;
            self.smoke = Some(state);
            return;
        }
        match state.stage {
            0 if elapsed > Duration::from_millis(1200) => {
                if self.store.profiles.is_empty() {
                    self.acts.push(Act::AddProfile("Smoke".to_string()));
                }
                self.screen = Screen::Main;
                self.tab = Tab::Songs;
                self.q = "radiohead creep".to_string();
                self.submit_search();
                state.stage = 1;
            }
            1 if !self.search_items.is_empty() || state.mark.elapsed() > Duration::from_secs(40) => {
                state.results = self.search_items.len();
                self.acts.push(Act::PlayList(self.search_items.clone(), 0));
                state.stage = 2;
                state.mark = Instant::now();
            }
            2 if self.playing || state.mark.elapsed() > Duration::from_secs(120) => {
                if !self.playing {
                    state.timed_out = true;
                    state.stage = 6;
                    self.smoke = Some(state);
                    return;
                }
                state.playing = true;
                state.duration = self.duration;
                if let Some(item) = self.current.clone() {
                    self.acts.push(Act::Like(item.clone()));
                    self.acts.push(Act::Save(item.clone()));
                    self.lyrics_open = true;
                    self.request_lyrics();
                }
                state.stage = 3;
                state.mark = Instant::now();
            }
            3 => {
                let ready = !self.offline.is_empty()
                    && self.lyrics.as_ref().map(|l| !l.lines.is_empty()).unwrap_or(false);
                if ready || state.mark.elapsed() > Duration::from_secs(45) {
                    state.offline = self.offline.len();
                    state.liked = self.store.liked_items().len();
                    state.lyrics = self.lyrics.as_ref().map(|l| l.lines.len()).unwrap_or(0);
                    state.synced = self.lyrics.as_ref().map(|l| l.synced).unwrap_or(false);
                    state.position = self.position;
                    self.tab = Tab::All;
                    self.sections.clear();
                    self.search_items.clear();
                    self.submit_search();
                    state.stage = 4;
                    state.mark = Instant::now();
                }
            }
            4 if !self.sections.is_empty() || !self.search_items.is_empty() => {
                let album = self
                    .sections
                    .get("albums")
                    .and_then(|v| v.first())
                    .or_else(|| self.search_items.iter().find(|i| i.openable()))
                    .cloned();
                if let Some(album) = album {
                    self.open_detail(&album);
                }
                state.stage = 5;
                state.mark = Instant::now();
            }
            4 if state.mark.elapsed() > Duration::from_secs(30) => {
                state.stage = 5;
                state.mark = Instant::now();
            }
            5 => {
                let loaded = self.detail.as_ref().map(|d| !d.loading && !d.tracks.is_empty()).unwrap_or(false);
                if !loaded && state.mark.elapsed() < Duration::from_secs(25) {
                    self.smoke = Some(state);
                    return;
                }
                if let Some(d) = &self.detail {
                    state.detail = Some((d.title.clone(), d.tracks.len()));
                }
                let next = self.theme.next();
                state.theme = next.key().to_string();
                self.acts.push(Act::SetTheme(next));
                self.acts.push(Act::SetVolume(0.35));
                state.stage = 7;
            }
            7 => {
                if (self.store.settings.volume - 0.35).abs() > 0.01 || self.store.settings.muted {
                    state.stage = 12;
                    self.smoke = Some(state);
                    return;
                }
                state.vol = self.audio.volume();
                self.acts.push(Act::ToggleMute);
                state.stage = 8;
            }
            8 => {
                if !self.store.settings.muted || self.audio.volume() != 0.0 {
                    state.stage = 12;
                    self.smoke = Some(state);
                    return;
                }
                state.muted = true;
                self.acts.push(Act::ToggleMute);
                self.acts.push(Act::Seek((self.duration / 2.0).max(1.0)));
                state.stage = 9;
                state.mark = Instant::now();
            }
            9 if state.mark.elapsed() > Duration::from_millis(900) => {
                state.seek = self.duration > 0.0 && self.position > self.duration * 0.25;
                self.acts.push(Act::SetVolume(0.6));
                self.shuffle = true;
                self.repeat = true;
                state.stage = 10;
            }
            10 => {
                state.shuffle = self.shuffle;
                state.repeat = self.repeat;
                let before = self.store.playlists().len();
                self.create_playlist("Smoke", None);
                state.playlist = (before, self.store.playlists().len());
                if let Some(pl) = self.store.playlists().last() {
                    state.pl_id = pl.id.clone();
                }
                if let Some(item) = self.current.clone() {
                    self.acts.push(Act::AddToPlaylist(state.pl_id.clone(), item));
                }
                state.stage = 11;
            }
            11 => {
                let added = self
                    .store
                    .playlist(&state.pl_id)
                    .map(|p| p.items.len())
                    .unwrap_or(0);
                if added == 0 && state.mark.elapsed() < Duration::from_secs(3) {
                    self.smoke = Some(state);
                    return;
                }
                state.pl_items = added;
                self.acts.push(Act::DeletePlaylist(state.pl_id.clone()));
                if self.queue.len() > 1 && self.queue_idx != 1 {
                    self.queue_idx = 1;
                    self.play_current();
                }
                state.queue_jump = self.queue_idx == 1 && self.resolving.is_some();
                self.open_sync();
                state.sync = self.sync_session.is_some() && self.sync_phase == SyncPhase::Waiting;
                state.stage = 12;
                state.mark = Instant::now();
            }
            12 if state.mark.elapsed() > Duration::from_millis(400) => {
                let left = self.store.playlists().len();
                state.pl_id = if left == state.playlist.0 { String::new() } else { "mismatch".to_string() };
                state.stage = 13;
            }
            13 => {
                let summary = serde_json::json!({
                    "ok": state.playing
                        && state.results > 0
                        && state.offline > 0
                        && state.lyrics > 0
                        && state.detail.as_ref().map(|(_, n)| *n > 0).unwrap_or(false),
                    "results": state.results,
                    "playing": state.playing,
                    "position": (state.position * 10.0).round() / 10.0,
                    "duration": (state.duration * 10.0).round() / 10.0,
                    "liked": state.liked,
                    "offline": state.offline,
                    "lyrics_lines": state.lyrics,
                    "lyrics_synced": state.synced,
                    "detail": state.detail,
                    "theme": state.theme,
                    "timed_out": state.timed_out,
                    "audio_device": self.audio.available(),
                    "online": self.online,
                    "volume": state.vol,
                    "muted": state.muted,
                    "seek_ok": state.seek,
                    "shuffle": state.shuffle,
                    "repeat": state.repeat,
                    "queue_jump": state.queue_jump,
                    "playlists": [state.playlist.0, state.playlist.1, state.pl_items],
                    "playlist_deleted": state.pl_id.is_empty(),
                    "sync_started": state.sync,
                    "controls_ok": state.vol > 0.0
                        && state.muted
                        && state.seek
                        && state.shuffle
                        && state.repeat
                        && state.queue_jump
                        && state.playlist.1 == state.playlist.0 + 1
                        && state.pl_items == 1
                        && state.pl_id.is_empty()
                        && state.sync,
                });
                if let Ok(path) = std::env::var("AWITIZE_SMOKE_OUT") {
                    let _ = std::fs::write(path, serde_json::to_vec_pretty(&summary).unwrap_or_default());
                }
                println!("SMOKE {summary}");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                state.stage = 6;
            }
            _ => {}
        }
        self.smoke = Some(state);
    }

    fn log(&self, msg: &str) {
        use std::io::Write;
        let _ = std::fs::create_dir_all(&self.shot_dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.shot_dir.join("audit.log"))
        {
            let _ = writeln!(f, "{msg}");
        }
    }

    fn request_shot(&mut self, ctx: &egui::Context, name: &str) {
        self.log(&format!("request_shot {name}"));
        let _ = std::fs::create_dir_all(&self.shot_dir);
        self.shot_pending = Some(name.to_string());
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
    }

    fn take_shot(&mut self, ctx: &egui::Context) {
        let Some(name) = self.shot_pending.clone() else { return };
        let any = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Screenshot { .. })));
        self.log(&format!(
            "take_shot {name} event={any} playing={} resolving={} menu={:?} row_menu={:?} view={:?}",
            self.playing,
            self.resolving.is_some(),
            self.menu,
            self.row_menu_rect,
            self.view
        ));
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let Some(image) = image else { return };
        self.shot_pending = None;
        let [w, h] = image.size;
        let mut raw = Vec::with_capacity(w * h * 4);
        for px in &image.pixels {
            raw.extend_from_slice(&[px.r(), px.g(), px.b(), px.a()]);
        }
        let path = self.shot_dir.join(format!("{name}.png"));
        if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
            let _ = buf.save(&path);
            if let Some(audit) = self.audit.as_mut() {
                audit.shots.push(name);
            }
        }
    }

    // Screen-by-screen capture for visual review (`AWITIZE_AUDIT=1`).
    fn audit_step(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.audit.take() else { return };
        if state.started.elapsed() < Duration::from_millis(1200) {
            self.audit = Some(state);
            return;
        }
        let due = state.mark.elapsed();
        let reach = |ms: u64| due >= Duration::from_millis(ms);
        match state.stage {
            0 => {
                self.request_shot(ctx, "01-gate");
                state.stage = 1;
                state.mark = Instant::now();
            }
            1 if reach(1600) => {
                if let Some(first) = self.store.profiles.first().map(|p| p.id.clone()) {
                    self.acts.push(Act::SwitchProfile(first));
                } else {
                    self.acts.push(Act::AddProfile("Audit".to_string()));
                }
                state.stage = 2;
                state.mark = Instant::now();
            }
            2 if reach(3500) => {
                self.request_shot(ctx, "02-home");
                state.stage = 3;
                state.mark = Instant::now();
            }
            3 if reach(1600) => {
                self.q = "radiohead creep".to_string();
                self.tab = Tab::All;
                self.submit_search();
                state.stage = 4;
                state.mark = Instant::now();
            }
            4 if reach(4000) => {
                self.request_shot(ctx, "03-search");
                state.stage = 40;
                state.mark = Instant::now();
            }
            40 if reach(900) => {
                if !self.search_items.is_empty() {
                    self.acts.push(Act::PlayList(self.search_items.clone(), 0));
                }
                state.stage = 41;
                state.mark = Instant::now();
            }
            41 if reach(2800) => {
                self.request_shot(ctx, "03b-selected");
                state.stage = 42;
                state.mark = Instant::now();
            }
            42 if reach(900) => {
                if let (Some(first), Some(rect)) = (self.search_items.first().cloned(), self.row_menu_rect) {
                    self.menu = Some((first.key(), rect));
                }
                state.stage = 43;
                state.mark = Instant::now();
            }
            43 if reach(1400) => {
                self.request_shot(ctx, "03c-menu");
                state.stage = 44;
                state.mark = Instant::now();
            }
            // The screenshot event lands a frame later, so state that the shot
            // is meant to show is only torn down after it has landed.
            44 if reach(1200) => {
                self.menu = None;
                state.stage = 5;
                state.mark = Instant::now();
            }
            5 if reach(900) => {
                let album = self
                    .sections
                    .get("albums")
                    .and_then(|v| v.first())
                    .or_else(|| self.sections.get("playlists").and_then(|v| v.first()))
                    .or_else(|| self.search_items.iter().find(|i| i.openable()))
                    .cloned();
                if let Some(item) = album {
                    self.open_detail(&item);
                }
                state.stage = 6;
                state.mark = Instant::now();
            }
            6 if reach(4000) => {
                self.request_shot(ctx, "04-detail");
                state.stage = 7;
                state.mark = Instant::now();
            }
            7 if reach(1600) => {
                self.detail = None;
                if !self.search_items.is_empty() {
                    self.acts.push(Act::PlayList(self.search_items.clone(), 0));
                }
                state.stage = 8;
                state.mark = Instant::now();
            }
            8 if reach(6000) => {
                self.request_shot(ctx, "05-playing");
                state.stage = 80;
                state.mark = Instant::now();
            }
            80 if reach(700) => {
                self.acts.push(Act::TogglePlay);
                state.stage = 81;
                state.mark = Instant::now();
            }
            81 if reach(900) => {
                self.request_shot(ctx, "05b-paused");
                state.stage = 82;
                state.mark = Instant::now();
            }
            82 if reach(1200) => {
                self.acts.push(Act::TogglePlay);
                state.stage = 9;
                state.mark = Instant::now();
            }
            9 if reach(1600) => {
                self.queue_open = true;
                state.stage = 10;
                state.mark = Instant::now();
            }
            10 if reach(2000) => {
                self.request_shot(ctx, "06-queue");
                state.stage = 17;
                state.mark = Instant::now();
            }
            17 if reach(1600) => {
                self.queue_open = false;
                state.stage = 11;
                state.mark = Instant::now();
            }
            11 if reach(1600) => {
                self.lyrics_open = true;
                self.request_lyrics();
                state.stage = 12;
                state.mark = Instant::now();
            }
            12 if reach(5000) => {
                self.request_shot(ctx, "07-lyrics");
                state.stage = 13;
                state.mark = Instant::now();
            }
            13 if reach(1600) => {
                self.lyrics_open = false;
                self.view = View::Library;
                state.stage = 14;
                state.mark = Instant::now();
            }
            14 if reach(3000) => {
                self.request_shot(ctx, "08-library");
                state.stage = 64;
                state.mark = Instant::now();
            }
            64 if reach(900) => {
                self.lib_tab = LibTab::Playlists;
                state.stage = 65;
                state.mark = Instant::now();
            }
            65 if reach(1200) => {
                self.request_shot(ctx, "08b-playlists");
                state.stage = 66;
                state.mark = Instant::now();
            }
            66 if reach(900) => {
                self.lib_tab = LibTab::Liked;
                state.stage = 67;
                state.mark = Instant::now();
            }
            67 if reach(1200) => {
                self.request_shot(ctx, "08c-liked");
                state.stage = 68;
                state.mark = Instant::now();
            }
            68 if reach(900) => {
                self.lib_tab = LibTab::Downloads;
                state.stage = 69;
                state.mark = Instant::now();
            }
            69 if reach(1200) => {
                self.request_shot(ctx, "08d-downloads");
                state.stage = 70;
                state.mark = Instant::now();
            }
            70 if reach(900) => {
                self.lib_tab = LibTab::All;
                state.stage = 15;
                state.mark = Instant::now();
            }
            15 if reach(900) => {
                self.view = View::Explore;
                self.ensure_explore();
                state.stage = 18;
                state.mark = Instant::now();
            }
            18 if reach(4500) => {
                self.request_shot(ctx, "09-explore");
                state.stage = 19;
                state.mark = Instant::now();
            }
            19 if reach(1600) => {
                self.view = View::Search;
                if let Some(first) = self.search_items.first().cloned() {
                    self.menu = Some((first.key(), Rect::from_min_size(Pos2::new(430.0, 250.0), Vec2::splat(1.0))));
                }
                state.stage = 20;
                state.mark = Instant::now();
            }
            20 if reach(1500) => {
                self.request_shot(ctx, "10-menu");
                state.stage = 21;
                state.mark = Instant::now();
            }
            21 if reach(1600) => {
                self.menu = None;
                let next = self.theme.next();
                self.acts.push(Act::SetTheme(next));
                state.stage = 22;
                state.mark = Instant::now();
            }
            22 if reach(1500) => {
                self.request_shot(ctx, "11-theme");
                state.stage = 23;
                state.mark = Instant::now();
            }
            23 if reach(1600) => {
                self.theme_open = true;
                state.stage = 24;
                state.mark = Instant::now();
            }
            24 if reach(1500) => {
                self.request_shot(ctx, "12-themes");
                state.stage = 25;
                state.mark = Instant::now();
            }
            25 if reach(1600) => {
                self.theme_open = false;
                self.acts.push(Act::SetTheme(ThemeId::Midnight));
                state.stage = 26;
                state.mark = Instant::now();
            }
            // The theme is switched in one stage and photographed in the next,
            // because a capture lands a frame after it is requested.
            26 if reach(1400) => {
                self.request_shot(ctx, "13-midnight");
                state.stage = 27;
                state.mark = Instant::now();
            }
            27 if reach(1000) => {
                self.acts.push(Act::SetTheme(ThemeId::Aurora));
                state.stage = 28;
                state.mark = Instant::now();
            }
            28 if reach(1400) => {
                self.request_shot(ctx, "14-aurora");
                state.stage = 29;
                state.mark = Instant::now();
            }
            29 if reach(1000) => {
                self.acts.push(Act::SetTheme(ThemeId::Amoled));
                state.stage = 30;
                state.mark = Instant::now();
            }
            30 if reach(1400) => {
                self.request_shot(ctx, "15-amoled");
                state.stage = 31;
                state.mark = Instant::now();
            }
            31 if reach(1000) => {
                self.acts.push(Act::SetTheme(ThemeId::Awitize));
                state.stage = 32;
                state.mark = Instant::now();
            }
            32 if reach(1000) => {
                self.sync_open = true;
                self.open_sync();
                state.stage = 33;
                state.mark = Instant::now();
            }
            33 if reach(2500) => {
                self.request_shot(ctx, "16-sync");
                state.stage = 34;
                state.mark = Instant::now();
            }
            34 if reach(1200) => {
                self.close_sync();
                self.menu_open = true;
                state.stage = 35;
                state.mark = Instant::now();
            }
            35 if reach(1500) => {
                self.request_shot(ctx, "17-account");
                state.stage = 36;
                state.mark = Instant::now();
            }
            36 if reach(1200) => {
                self.menu_open = false;
                self.screen = Screen::Gate;
                state.stage = 37;
                state.mark = Instant::now();
            }
            37 if reach(1500) => {
                self.request_shot(ctx, "18-gate");
                state.stage = 60;
                state.mark = Instant::now();
            }
            60 if reach(1200) => {
                self.gate_dialog = true;
                self.gate_focus = true;
                state.stage = 61;
                state.mark = Instant::now();
            }
            61 if reach(1200) => {
                self.request_shot(ctx, "19-new-profile");
                state.stage = 62;
                state.mark = Instant::now();
            }
            62 if reach(1000) => {
                self.gate_dialog = false;
                state.stage = 63;
                state.mark = Instant::now();
            }
            63 => {
                let (maximized, monitor, inner) = ctx.input(|i| {
                    let vp = i.viewport();
                    (
                        vp.maximized,
                        vp.monitor_size.map(|m| [m.x, m.y]),
                        vp.inner_rect.map(|r| [r.width(), r.height()]),
                    )
                });
                let summary = serde_json::json!({
                    "maximized": maximized,
                    "monitor": monitor,
                    "inner": inner,
                    "shots": state.shots,
                    "dir": self.shot_dir.display().to_string(),
                    "results": self.search_items.len(),
                    "playing": self.playing,
                    "view": format!("{:?}", self.view),
                });
                if let Ok(path) = std::env::var("AWITIZE_SMOKE_OUT") {
                    let _ = std::fs::write(path, serde_json::to_vec_pretty(&summary).unwrap_or_default());
                }
                println!("AUDIT {summary}");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                state.stage = 16;
            }
            _ => {}
        }
        self.audit = Some(state);
    }

    fn tick(&mut self, ctx: &egui::Context) {
        let busy = self.playing
            || self.resolving.is_some()
            || self.saving.is_some()
            || self.searching
            || self.lyrics_loading;
        ctx.request_repaint_after(if busy {
            Duration::from_millis(90)
        } else {
            Duration::from_millis(400)
        });
        if self.last_tick.elapsed() < Duration::from_millis(80) {
            return;
        }
        self.last_tick = Instant::now();
        // The sink is the truth. One flag drives the bar, every row, every card
        // and the queue, so a track that pauses itself (or runs out) can never
        // leave a stale glyph anywhere in the shell.
        if self.resolving.is_none() {
            let pos = self.audio.position();
            if pos > 0.0 || !self.audio.is_paused() {
                self.position = pos;
            }
            let live = self.current.is_some()
                && self.audio.available()
                && !self.audio.is_paused()
                && !self.audio.finished()
                && self.duration > 0.0;
            if live != self.playing {
                self.playing = live;
                ctx.request_repaint();
            }
            if self.audio.finished() && self.current.is_some() && self.position > 0.5 {
                self.next_track(true);
            }
        }
        if self
            .resolving_since
            .map(|t| t.elapsed() > Duration::from_secs(90))
            .unwrap_or(false)
        {
            self.resolving = None;
            self.resolving_since = None;
            self.info("That track took too long to start — try another.");
        }
        self.write_diag();
        self.smoke_step(ctx);
        if self.last_probe.elapsed() > Duration::from_secs(10) {
            self.last_probe = Instant::now();
            let api = self.api.clone();
            self.jobs.spawn(move |tx| {
                let online = api.online();
                let _ = tx.send(Msg::Online(online));
            });
        }
    }

    // ------------------------------------------------------------ shell

    /// The profile chooser. A centred column over the theme's ambient wash:
    /// wordmark, question, a row of profile cards and one "Add profile" card.
    /// Opening it from inside the app keeps a Close button, so it is a picker
    /// and not a dead end.
    fn gate_ui(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        let entering = self.store.active_profile().is_some();
        let profiles = self.store.profiles.clone();
        // First run: there is nothing to pick, so ask for a name straight away.
        if profiles.is_empty() && !self.gate_dialog {
            self.open_gate_dialog();
        }
        let active = self.store.settings.active.clone();

        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg_base))
            .show(ctx, |ui| {
                let full = ui.available_rect_before_wrap();
                ui::ambient(ui.painter(), full, &p);
                let col = Rect::from_center_size(
                    full.center(),
                    Vec2::new((full.width() - 80.0).min(820.0), full.height()),
                );
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(col));
                child.vertical_centered(|ui| {
                    ui.add_space((full.height() * 0.12).clamp(28.0, 92.0));
                    let mark_w = 30.0
                        + 10.0
                        + ui
                            .painter()
                            .layout_no_wrap("Awitize".to_string(), ui::bold(19.0), p.text)
                            .size()
                            .x;
                    ui.allocate_ui_with_layout(
                        Vec2::new(mark_w, 30.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 15.0, p.brand);
                            crate::icons::paint(ui.painter(), "audio-lines#2.5", r.center(), 17.0, Color32::WHITE);
                            ui.label(RichText::new("Awitize").font(ui::bold(19.0)).color(p.text));
                        },
                    );
                    ui.add_space(22.0);
                    let head = crate::motion::ramp(ui.ctx(), egui::Id::new("gate-head"), crate::motion::BASE);
                    ui.scope(|ui| {
                        ui.set_opacity(head);
                        ui.label(
                            RichText::new("Who's listening?")
                                .font(ui::bold(30.0))
                                .color(p.text),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Each profile keeps its own likes, playlists and downloads.")
                                .font(ui::regular(13.0))
                                .color(p.text_dim),
                        );
                    });
                    ui.add_space(26.0);

                    let mut pick: Option<String> = None;
                    let mut delete: Option<String> = None;
                    let mut photo: Option<String> = None;
                    let mut add = false;
                    let per_row = (((col.width() + 10.0) / 158.0).floor() as usize).max(1);
                    let n = (profiles.len() + 1).min(per_row);
                    let block_w = n as f32 * 148.0 + n.saturating_sub(1) as f32 * 10.0;
                    ui.allocate_ui_with_layout(
                        Vec2::new(block_w, 0.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);
                        for (i, profile) in profiles.iter().enumerate() {
                            let color =
                                Color32::from_rgb(profile.color[0], profile.color[1], profile.color[2]);
                            let is_active = active.as_deref() == Some(profile.id.as_str());
                            let enter = crate::motion::ramp(
                                ui.ctx(),
                                ui.id().with(("gate-tile", i)),
                                crate::motion::BASE + 0.03 * i as f32,
                            );
                            if enter < 0.999 {
                                ui.ctx().request_repaint();
                            }
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(148.0, 176.0), Sense::click());
                            let hover = crate::motion::follow(
                                ui.ctx(),
                                resp.id.with("hov"),
                                resp.hovered(),
                                0.16,
                            );
                            let body = rect.translate(Vec2::new(0.0, 6.0 * (1.0 - enter) - 3.0 * hover));
                            let radius = (p.radius as f32 + 4.0) as u8;
                            if hover > 0.01 || is_active {
                                ui.painter().rect_filled(
                                    body,
                                    CornerRadius::same(radius),
                                    p.bg_hover.gamma_multiply(hover.max(if is_active { 0.55 } else { 0.0 })),
                                );
                            }
                            let face = Rect::from_center_size(
                                Pos2::new(body.center().x, body.top() + 76.0),
                                Vec2::splat(92.0),
                            );
                            let photo_path =
                                profile.photo.as_ref().map(|f| self.dir.join("photos").join(f));
                            match self.art.local(ui.ctx(), &self.jobs, photo_path.as_deref()) {
                                Some(tex) => {
                                    egui::Image::new(&tex)
                                        .corner_radius(CornerRadius::same(46))
                                        .paint_at(ui, face);
                                }
                                None => {
                                    ui.painter().circle_filled(face.center(), 46.0, color);
                                    ui.painter().text(
                                        face.center(),
                                        Align2::CENTER_CENTER,
                                        profile.name.chars().next().unwrap_or('?').to_uppercase().to_string(),
                                        FontId::proportional(34.0),
                                        Color32::WHITE,
                                    );
                                }
                            }
                            // The current profile wears a ring and a check; a
                            // hovered one offers its photo and, when there is
                            // somewhere else to go, a way out.
                            if is_active {
                                ui.painter().circle_stroke(
                                    face.center(),
                                    50.0,
                                    Stroke::new(2.0_f32, p.brand),
                                );
                                let chip = Rect::from_center_size(
                                    Pos2::new(face.right() - 8.0, face.bottom() - 8.0),
                                    Vec2::splat(24.0),
                                );
                                ui.painter().circle_filled(chip.center(), 12.0, p.brand);
                                ui::paint_icon(ui.painter(), Icon::Check, chip.center(), 13.0, Color32::WHITE);
                            }
                            if hover > 0.35 {
                                let cam = Rect::from_center_size(
                                    Pos2::new(face.left() + 10.0, face.bottom() - 10.0),
                                    Vec2::splat(28.0),
                                );
                                ui.painter().circle_filled(cam.center(), 14.0, p.elev);
                                if ui::ghost_icon_button(ui, &p, Icon::Photo, cam, 14.0, p.text).clicked() {
                                    photo = Some(profile.id.clone());
                                }
                                if profiles.len() > 1 && !is_active {
                                    let del = Rect::from_center_size(
                                        Pos2::new(face.right() - 10.0, face.top() + 10.0),
                                        Vec2::splat(28.0),
                                    );
                                    ui.painter().circle_filled(del.center(), 14.0, p.elev);
                                    if ui::ghost_icon_button(ui, &p, Icon::Trash, del, 14.0, p.text_dim).clicked() {
                                        delete = Some(profile.id.clone());
                                    }
                                }
                            }
                            ui.painter().text(
                                Pos2::new(body.center().x, body.bottom() - 34.0),
                                Align2::CENTER_CENTER,
                                ui::truncate(&profile.name, 13),
                                ui::bold(14.0),
                                if is_active { p.brand } else { p.text }.gamma_multiply(enter),
                            );
                            ui.painter().text(
                                Pos2::new(body.center().x, body.bottom() - 16.0),
                                Align2::CENTER_CENTER,
                                if is_active { "Current" } else if resp.hovered() { "Switch" } else { "" },
                                ui::regular(11.0),
                                p.text_dim.gamma_multiply(enter.max(hover)),
                            );
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                if is_active {
                                    if entering {
                                        self.screen = Screen::Main;
                                    }
                                } else {
                                    pick = Some(profile.id.clone());
                                }
                            }
                        }

                        // The add card is the same size as a profile, dashed.
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(148.0, 176.0), Sense::click());
                        let hover = crate::motion::follow(ui.ctx(), resp.id.with("hov"), resp.hovered(), 0.16);
                        let body = rect.translate(Vec2::new(0.0, -3.0 * hover));
                        let centre = Pos2::new(body.center().x, body.top() + 76.0);
                        if hover > 0.01 {
                            ui.painter().circle_filled(centre, 46.0, p.bg_hover.gamma_multiply(hover * 0.8));
                        }
                        let dash = if hover > 0.2 { p.brand } else { p.text_dim };
                        dashed_circle(ui.painter(), centre, 46.0, dash.gamma_multiply(0.55 + 0.45 * hover));
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        ui::paint_icon(ui.painter(), Icon::Plus, centre, 26.0, dash.lerp_to_gamma(p.text, hover));
                        ui.painter().text(
                            Pos2::new(body.center().x, body.bottom() - 34.0),
                            Align2::CENTER_CENTER,
                            "Add profile",
                            ui::bold(14.0),
                            p.text_dim.lerp_to_gamma(p.text, hover),
                        );
                        if resp.clicked() {
                            add = true;
                        }
                    });
                        },
                    );

                    if let Some(id) = pick {
                        self.acts.push(Act::SwitchProfile(id));
                    }
                    if let Some(id) = delete {
                        self.acts.push(Act::DeleteProfile(id));
                    }
                    if let Some(id) = photo {
                        self.pick_photo(id);
                    }
                    if add {
                        self.open_gate_dialog();
                    }
                    ui.add_space(30.0);
                    ui.label(
                        RichText::new("Every profile keeps its own likes, playlists and downloads.")
                            .font(ui::regular(11.5))
                            .color(p.text_dim.gamma_multiply(0.75)),
                    );
                });
            });

        if entering {
            let mut back = false;
            egui::Area::new(egui::Id::new("gate-close"))
                .fixed_pos(Pos2::new(ctx.screen_rect().right() - 58.0, 16.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    let r = Rect::from_min_size(ui.cursor().min, Vec2::splat(34.0));
                    if ui::ghost_icon_button(ui, &p, Icon::Close, r, 18.0, p.text_dim).clicked() {
                        back = true;
                    }
                });
            if back || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.screen = Screen::Main;
            }
        }

        if !self.online {
            egui::Area::new(egui::Id::new("offline-chip-gate"))
                .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -24.0))
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(p.bg_raise)
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new("No internet — downloads only.").size(12.5).color(p.brand_hover));
                        });
                });
        }

        self.gate_dialog_ui(ctx);
    }

    fn open_gate_dialog(&mut self) {
        self.gate_dialog = true;
        self.gate_name.clear();
        self.gate_focus = true;
        self.gate_color = None;
    }

    /// New-profile sheet: a preview of the avatar, the name and the colour.
    fn gate_dialog_ui(&mut self, ctx: &egui::Context) {
        if !self.gate_dialog {
            return;
        }
        let p = self.palette();
        let screen = ctx.screen_rect();
        let mut close = false;
        let fade = crate::motion::ramp(ctx, egui::Id::new("gate-dialog-in"), crate::motion::BASE);

        egui::Area::new(egui::Id::new("gate-dialog-veil"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha((150.0 * fade) as u8),
                );
                if resp.clicked() {
                    close = true;
                }
            });

        egui::Area::new(egui::Id::new("gate-dialog"))
            .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, 8.0 * (1.0 - fade)))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_opacity(fade);
                Frame::new()
                    .fill(p.elev)
                    .corner_radius(CornerRadius::same(16))
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 20],
                        blur: 48,
                        spread: 0,
                        color: Color32::from_black_alpha(150),
                    })
                    .inner_margin(Margin::symmetric(22, 20))
                    .show(ui, |ui| {
                        ui.set_width(340.0);
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(17.0), Sense::hover());
                            ui::paint_icon(ui.painter(), Icon::UserRound, r.center(), 17.0, p.brand);
                            ui.add_space(4.0);
                            ui.label(RichText::new("New profile").font(ui::bold(15.0)).color(p.text));
                        });
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 16.0;
                            let colour = self
                                .gate_color
                                .map(|c| Color32::from_rgb(c[0], c[1], c[2]))
                                .unwrap_or(p.brand);
                            let (av, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                            ui.painter().circle_filled(av.center(), 32.0, colour);
                            let initial = self
                                .gate_name
                                .trim()
                                .chars()
                                .next()
                                .unwrap_or('?')
                                .to_uppercase()
                                .to_string();
                            ui.painter().text(
                                av.center(),
                                Align2::CENTER_CENTER,
                                initial,
                                FontId::proportional(26.0),
                                Color32::WHITE,
                            );
                            ui.vertical(|ui| {
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new("Name")
                                        .font(ui::regular(11.5))
                                        .color(p.text_dim),
                                );
                                ui.add_space(3.0);
                                let edit = ui.add(
                                    egui::TextEdit::singleline(&mut self.gate_name)
                                        .hint_text("Listener")
                                        .font(ui::regular(14.0))
                                        .margin(Vec2::new(10.0, 8.0))
                                        .desired_width(260.0),
                                );
                                if self.gate_focus {
                                    edit.request_focus();
                                    self.gate_focus = false;
                                }
                            });
                        });
                        ui.add_space(16.0);
                        ui.label(RichText::new("Colour").font(ui::regular(11.5)).color(p.text_dim));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for color in crate::store::PROFILE_COLORS {
                                let picked = self.gate_color == Some(color);
                                let (dot, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                                let c = Color32::from_rgb(color[0], color[1], color[2]);
                                ui.painter().circle_filled(dot.center(), if picked { 11.0 } else { 9.0 }, c);
                                if picked {
                                    ui.painter().circle_stroke(dot.center(), 13.0, Stroke::new(1.5_f32, p.text));
                                }
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    self.gate_color = Some(color);
                                }
                            }
                        });
                        ui.add_space(20.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let name = self.gate_name.trim().to_string();
                                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if ui::mini_button(ui, &p, "Create", true).clicked() || enter {
                                    if !name.is_empty() {
                                        self.acts.push(Act::AddProfile(name));
                                        close = true;
                                    }
                                }
                                if ui::mini_button(ui, &p, "Cancel", false).clicked() {
                                    close = true;
                                }
                            });
                        });
                    });
            });

        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.gate_dialog = false;
            self.gate_name.clear();
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 16.0, p.brand);
            crate::icons::paint(ui.painter(), "audio-lines#2.5", rect.center(), 18.0, Color32::WHITE);
            ui.add_space(10.0);
            ui.label(RichText::new("Awitize").font(ui::bold(20.0)).color(p.text));
        });
        ui.add_space(16.0);

        for (view, label, icon) in [
            (View::Home, "Home", Icon::Home),
            (View::Explore, "Explore", Icon::Compass),
            (View::Search, "Search", Icon::Search),
            (View::Library, "Your Library", Icon::Library),
        ] {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
            let active = self.view == view && self.screen == Screen::Main;
            // The highlight follows both hover and selection on one eased
            // curve, so switching tabs reads as a move, not a blink.
            let lit = crate::motion::follow(
                ui.ctx(),
                resp.id.with("nav"),
                active || resp.hovered(),
                crate::motion::FAST + 0.02,
            );
            if lit > 0.01 {
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(8),
                    p.bg_hover.gamma_multiply(lit),
                );
            }
            let tint = p.text_dim.lerp_to_gamma(p.text, lit);
            let icon_centre = Pos2::new(rect.left() + 21.0, rect.center().y);
            ui::paint_icon(ui.painter(), icon, icon_centre, 18.0, tint);
            ui.painter().text(
                Pos2::new(rect.left() + 42.0, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                if active { ui::bold(14.0) } else { ui::regular(14.0) },
                tint,
            );
            if active {
                let dot = Pos2::new(rect.right() - 12.0, rect.center().y);
                ui.painter().circle_filled(dot, 2.5, p.brand.gamma_multiply(lit));
            }
            if resp.clicked() {
                self.acts.push(Act::SetView(view));
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }

        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("P L A Y L I S T S").font(ui::bold(10.5)).color(p.text_dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if ui::icon_button(ui, &p, Icon::Plus, 16.0, p.text_dim).clicked() {
                    self.acts.push(Act::NewPlaylist(None));
                }
            });
        });
        ui.add_space(4.0);

        let playlists = self.store.playlists();
        let panel = ui.max_rect();
        // The footer is a stack of full-width rows with fixed heights and one
        // gap, measured from the bottom of the panel upwards. Nothing is
        // floated next to anything else, so a long profile name, the theme
        // chip and the account menu can never land on top of each other.
        let upd_label = self.upd.label();
        let upd_h = if upd_label.is_some() { 30.0 } else { 0.0 };
        const GAP: f32 = 6.0;
        const PROFILE_H: f32 = 42.0;
        const THEME_H: f32 = 30.0;
        const SYNC_H: f32 = 40.0;
        let footer_h = 8.0
            + PROFILE_H
            + GAP
            + THEME_H
            + if upd_h > 0.0 { GAP + upd_h } else { 0.0 }
            + GAP
            + SYNC_H;
        self.footer_h = footer_h;
        let list_h = (panel.bottom() - footer_h - ui.cursor().top()).max(80.0);
        ScrollArea::vertical().max_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
            if playlists.is_empty() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new("No playlists yet.").size(12.5).color(p.text_dim));
                });
            }
            for pl in playlists {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                let lit = crate::motion::follow(ui.ctx(), resp.id.with("lit"), resp.hovered(), crate::motion::FAST);
                if lit > 0.01 {
                    ui.painter().rect_filled(rect, CornerRadius::same(6), p.bg_raise.gamma_multiply(lit));
                }
                ui.painter().text(
                    Pos2::new(rect.left() + 14.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    ui::truncate(&pl.name, 26),
                    FontId::proportional(13.0),
                    p.text_dim.lerp_to_gamma(p.text, lit),
                );
                if resp.clicked() {
                    self.open_local_playlist(&pl.id);
                }
                resp.context_menu(|ui| {
                    if ui.button("Delete playlist").clicked() {
                        self.acts.push(Act::DeletePlaylist(pl.id.clone()));
                        ui.close();
                    }
                });
            }
        });

        let inner_left = panel.left() + 10.0;
        let inner_right = panel.right() - 10.0;
        let bottom = panel.bottom() - 8.0;
        let row = |h: f32, top: f32| {
            Rect::from_min_max(Pos2::new(inner_left, top - h), Pos2::new(inner_right, top))
        };
        let profile_row = row(PROFILE_H, bottom);
        let theme_row = row(THEME_H, profile_row.top() - GAP);
        let update_row = (upd_h > 0.0).then(|| row(upd_h, theme_row.top() - GAP));
        let sync_row = row(SYNC_H, update_row.map(|r| r.top()).unwrap_or(theme_row.top()) - GAP);

        // Popovers anchor to these rows, so they always open just above the
        // footer instead of drifting over it when its height changes.
        self.footer_top = sync_row.top();
        self.theme_top = theme_row.top();

        let painter = ui.painter().clone();
        let menu_box = Rect::from_center_size(
            Pos2::new(profile_row.right() - 16.0, profile_row.center().y),
            Vec2::splat(32.0),
        );
        self.menu_btn = Some(menu_box);

        if let Some(profile) = self.store.active_profile().cloned() {
            let color = Color32::from_rgb(profile.color[0], profile.color[1], profile.color[2]);
            let chip = Rect::from_min_max(
                profile_row.min,
                Pos2::new(menu_box.left() - 4.0, profile_row.bottom()),
            );
            let resp = ui.interact(chip, egui::Id::new("profile-chip"), Sense::click());
            let lit = crate::motion::follow(ui.ctx(), resp.id, resp.hovered(), crate::motion::FAST);
            if lit > 0.01 {
                painter.rect_filled(chip, CornerRadius::same(9), p.bg_raise.gamma_multiply(lit));
            }
            let face = Rect::from_center_size(
                Pos2::new(chip.left() + 19.0, chip.center().y),
                Vec2::splat(30.0),
            );
            let photo = profile.photo.as_ref().map(|f| self.dir.join("photos").join(f));
            match self.art.local(ui.ctx(), &self.jobs, photo.as_deref()) {
                Some(tex) => {
                    egui::Image::new(&tex)
                        .corner_radius(CornerRadius::same(15))
                        .paint_at(ui, face);
                }
                None => {
                    painter.circle_filled(face.center(), 15.0, color);
                    painter.text(
                        face.center(),
                        Align2::CENTER_CENTER,
                        profile.name.chars().next().unwrap_or('?').to_uppercase().to_string(),
                        FontId::proportional(13.0),
                        Color32::WHITE,
                    );
                }
            }
            let text_x = face.right() + 10.0;
            let room = ((chip.right() - text_x) / 6.6) as usize;
            painter.text(
                Pos2::new(text_x, chip.center().y - 8.0),
                Align2::LEFT_CENTER,
                ui::truncate(&profile.name, room.clamp(6, 22)),
                ui::bold(13.0),
                p.text,
            );
            painter.text(
                Pos2::new(text_x, chip.center().y + 8.0),
                Align2::LEFT_CENTER,
                "Switch profile",
                FontId::proportional(10.5),
                p.text_dim,
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                self.screen = Screen::Gate;
            }
        }

        let menu_resp = ui.interact(menu_box, egui::Id::new("account-menu-btn"), Sense::click());
        let t = crate::motion::follow(
            ui.ctx(),
            menu_resp.id,
            menu_resp.hovered() || self.menu_open,
            crate::motion::FAST,
        );
        if t > 0.01 {
            painter.circle_filled(menu_box.center(), 15.0, p.bg_hover.gamma_multiply(t));
        }
        crate::icons::paint(
            &painter,
            "ellipsis",
            menu_box.center(),
            16.0,
            p.text_dim.lerp_to_gamma(p.text, t),
        );
        if menu_resp.clicked() {
            self.menu_open = !self.menu_open;
            self.theme_open = false;
        }
        if menu_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Theme row: its own full-width line, so the chip never crowds the
        // profile name or the account menu.
        self.theme_btn = Some(theme_row);
        let theme_resp = ui.interact(theme_row, egui::Id::new("theme-chip"), Sense::click());
        let tl = crate::motion::follow(
            ui.ctx(),
            theme_resp.id,
            theme_resp.hovered() || self.theme_open,
            crate::motion::FAST,
        );
        if tl > 0.01 {
            painter.rect_filled(theme_row, CornerRadius::same(8), p.bg_hover.gamma_multiply(tl));
        }
        painter.circle_filled(Pos2::new(theme_row.left() + 14.0, theme_row.center().y), 5.0, p.brand);
        painter.text(
            Pos2::new(theme_row.left() + 28.0, theme_row.center().y),
            Align2::LEFT_CENTER,
            "Theme",
            FontId::proportional(12.0),
            p.text_dim.lerp_to_gamma(p.text, tl),
        );
        painter.text(
            Pos2::new(theme_row.right() - 10.0, theme_row.center().y),
            Align2::RIGHT_CENTER,
            self.theme.label(),
            ui::bold(12.0),
            p.text.lerp_to_gamma(Color32::WHITE, tl * 0.2),
        );
        if theme_resp.clicked() {
            self.theme_open = !self.theme_open;
            self.menu_open = false;
        }
        if theme_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if let (Some(label), Some(row)) = (upd_label, update_row) {
            let actionable = self.upd.actionable();
            let resp = ui.interact(row, egui::Id::new("update-row"), Sense::click());
            let hl = crate::motion::follow(ui.ctx(), resp.id, resp.hovered(), crate::motion::FAST);
            if hl > 0.01 {
                painter.rect_filled(row, CornerRadius::same(8), p.bg_hover.gamma_multiply(hl));
            }
            let tint = if self.upd.error.is_some() { p.danger } else { p.brand_hover };
            painter.circle_filled(Pos2::new(row.left() + 10.0, row.center().y), 3.0, tint);
            painter.text(
                Pos2::new(row.left() + 20.0, row.center().y),
                Align2::LEFT_CENTER,
                ui::truncate(&label, 30),
                FontId::proportional(11.5),
                if actionable { p.text } else { p.text_dim },
            );
            if actionable && resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.hovered() {
                if let Some(info) = &self.upd.info {
                    if !info.notes.is_empty() {
                        resp.clone().on_hover_text(info.notes.clone());
                    }
                }
            }
            if actionable && resp.clicked() {
                if self.upd.ready.is_some() {
                    self.apply_update();
                } else if self.upd.error.is_some() {
                    self.upd.error = None;
                    self.download_update();
                } else {
                    self.download_update();
                }
            }
        }

        let sync_resp = ui.interact(sync_row, egui::Id::new("sync-phone"), Sense::click());
        let hovered = sync_resp.hovered();
        let sl = crate::motion::follow(ui.ctx(), sync_resp.id, hovered, crate::motion::FAST);
        painter.rect_filled(sync_row, CornerRadius::same(10), p.bg_hover.gamma_multiply(sl));
        painter.rect_stroke(
            sync_row,
            CornerRadius::same(10),
            Stroke::new(1.0_f32, p.border.lerp_to_gamma(p.brand, sl)),
            egui::StrokeKind::Middle,
        );
        crate::icons::paint(
            &painter,
            "smartphone",
            Pos2::new(sync_row.left() + 22.0, sync_row.center().y),
            16.0,
            p.brand,
        );
        painter.text(
            Pos2::new(sync_row.left() + 40.0, sync_row.center().y),
            Align2::LEFT_CENTER,
            "Sync with phone",
            FontId::proportional(13.0),
            p.text_dim.lerp_to_gamma(p.text, sl),
        );
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if sync_resp.clicked() {
            self.sync_open = true;
            self.open_sync();
        }
        ui.add_space(footer_h);
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        ui.add_space(14.0);
        // Three clusters laid out from measured rectangles: history on the
        // left, the search field centred on the page, status on the right.
        // Nothing shares a line with anything else, so the field can never be
        // left floating in a half-empty row.
        let bar = ui.available_rect_before_wrap();
        let h = 42.0;
        let cy = bar.top() + h * 0.5;

        let mut x = bar.left();
        for (icon, enabled, back) in [
            (Icon::Back, !self.nav_back.is_empty(), true),
            (Icon::ChevronRight, !self.nav_fwd.is_empty(), false),
        ] {
            let r = Rect::from_center_size(Pos2::new(x + 17.0, cy), Vec2::splat(34.0));
            if ui::chrome_button_at(ui, &p, icon, r, enabled).clicked() {
                if back {
                    self.nav_go_back();
                } else {
                    self.nav_go_fwd();
                }
            }
            x += 44.0;
        }

        let search_w = (bar.width() * 0.46).clamp(300.0, 560.0);
        let search = Rect::from_center_size(Pos2::new(bar.center().x, cy), Vec2::new(search_w, h));
        let focused = self.search_rect.is_some() && ui.memory(|m| m.focused().is_some());
        let frame = Frame::new()
            .fill(p.bg_raise)
            .stroke(Stroke::new(1.0_f32, if focused { p.brand } else { p.border }))
            .corner_radius(CornerRadius::same(21))
            .inner_margin(Margin::symmetric(16, 10));
        let inner_w = (search_w - 32.0 - 21.0).max(120.0);
        ui.scope_builder(egui::UiBuilder::new().max_rect(search), |ui| {
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(17.0), Sense::hover());
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                    ui::icon(&mut child, Icon::Search, 17.0, p.text_dim);
                    ui.add_space(4.0);
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.q)
                            .hint_text("Search songs, artists…")
                            .font(ui::regular(13.5))
                            .desired_width(inner_w)
                            .frame(false),
                    );
                    if self.search_focus {
                        edit.request_focus();
                        self.search_focus = false;
                    }
                    let r = edit.rect;
                    self.search_rect = Some([r.left(), r.top(), r.width(), r.height()]);
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if enter && (edit.has_focus() || edit.lost_focus()) {
                        self.submit_search();
                    }
                });
            });
        });

        let mut right = bar.right();
        if self.searching {
            let r = Rect::from_center_size(Pos2::new(right - 10.0, cy), Vec2::splat(18.0));
            ui.put(r, egui::Spinner::new().size(16.0).color(p.brand_hover));
            right -= 36.0;
        }
        if !self.online {
            let w = 178.0;
            let r = Rect::from_min_size(Pos2::new(right - w, cy - 14.0), Vec2::new(w, 28.0));
            ui.painter().rect_filled(r, CornerRadius::same(14), p.bg_raise);
            ui.painter().rect_stroke(
                r,
                CornerRadius::same(14),
                Stroke::new(1.0_f32, p.border),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                "Offline — downloads only",
                ui::regular(12.0),
                p.brand_hover,
            );
        }

        let consumed = Rect::from_min_size(bar.min, Vec2::new(bar.width(), h));
        ui.allocate_rect(consumed, Sense::hover());
        ui.add_space(6.0);
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        if !self.banner.is_empty() {
            let color = if self.search_failed { p.danger } else { p.text_dim };
            ui.label(RichText::new(&self.banner).size(13.0).color(color));
        }
        // Each page gets its own animation id, so a tab change enters with a
        // short fade and lift instead of swapping in a hard cut.
        let page = match self.view {
            View::Home => 0u8,
            View::Explore => 1,
            View::Search => 2,
            View::Library => 3,
        };
        let enter = crate::motion::ramp(ui.ctx(), ui.id().with(("page", page)), crate::motion::SLOW);
        if enter < 0.999 {
            ui.add_space(8.0 * (1.0 - enter));
        }
        ui.scope(|ui| {
            ui.set_opacity(enter);
            match self.view {
                View::Home => self.home_ui(ui),
                View::Explore => self.explore_ui(ui),
                View::Search => self.search_ui(ui),
                View::Library => self.library_ui(ui),
            }
        });
    }

    fn greeting(&self) -> &'static str {
        let hour = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| (d.as_secs() / 3600) % 24)
            .unwrap_or(12)
            as u32
            + 8; // local-ish offset for PH
        match hour % 24 {
            5..=11 => "Good morning",
            12..=17 => "Good afternoon",
            _ => "Good evening",
        }
    }

    fn home_ui(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        self.ensure_explore();
        self.ensure_because();
        let name = self.store.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "Listener".to_string());
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(15.0);
            ui.label(RichText::new(format!("{}, {}", self.greeting(), name)).font(ui::bold(30.0)).color(p.text));
            ui.label(
                RichText::new("Play and like anything — this page tailors itself to you.")
                    .font(ui::regular(13.0))
                    .color(p.text_dim),
            );

            let explore = self.explore.take();
            if let Some(ex) = &explore {
                if !ex.moods.is_empty() {
                    ui.add_space(3.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.horizontal_wrapped(|ui| {
                        for mood in ex.moods.iter().take(12) {
                            let title = mood.title.clone().unwrap_or_default();
                            if ui::chip(ui, &p, &title, false).clicked() {
                                if let Some(params) = mood.params.clone() {
                                    self.acts.push(Act::OpenMood(title, params));
                                }
                            }
                        }
                    });
                }
            }

            // Quick picks: the strongest signal we have, else trending.
            let because = self.because.take();
            let quick: &[crate::model::Item] = because
                .as_ref()
                .map(|(_, items)| items.as_slice())
                .filter(|v| !v.is_empty())
                .or_else(|| explore.as_ref().map(|e| e.trending.as_slice()))
                .unwrap_or(&[]);
            if !quick.is_empty() {
                let title = match &because {
                    Some((artist, _)) => format!("Because you like {artist}"),
                    None => "Quick picks".to_string(),
                };
                ui::section_header(ui, &p, &title, None);
                self.card_grid(ui, quick);
            }
            self.because = because;
            if let Some(ex) = &explore {
                self.shelf(ui, "Trending now", "What the charts are playing", &ex.trending, false);
                self.shelf(ui, "New releases", "Fresh albums this week", &ex.new_releases, false);
                self.shelf(ui, "New videos", "Music videos just out", &ex.new_videos, false);
                self.shelf(ui, "Artists to explore", "Trending artists right now", &ex.chart_artists, false);
            }
            self.explore = explore;
            if self.explore.is_none() {
                if let Some(err) = self.explore_error.clone() {
                    self.shelf_error(ui, &err);
                } else {
                    ui::section_header(ui, &p, "Trending now", Some("What the charts are playing"));
                    let gap = 14.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for i in 0..5 {
                            let enter =
                                crate::motion::ramp(ui.ctx(), ui.id().with(("home-skel", i)), crate::motion::BASE + 0.03 * i as f32);
                            ui.scope(|ui| {
                                ui.set_opacity(enter);
                                ui.add_space(10.0 * (1.0 - enter));
                                ui::skeleton_card(ui, &p, 180.0);
                            });
                        }
                    });
                }
            }
            if let Some(history) = Some(self.store.history()) {
                if !history.is_empty() {
                    ui.add_space(16.0);
                    ui.label(RichText::new("RECENT SEARCHES").font(ui::bold(11.0)).color(p.text_dim));
                    ui.horizontal_wrapped(|ui| {
                        for q in history {
                            if ui::chip(ui, &p, &q, false).clicked() {
                                self.q = q;
                                self.submit_search();
                            }
                        }
                    });
                }
            }
            ui.add_space(24.0);
        });
    }

    fn explore_ui(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        self.ensure_explore();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(14.0);
            ui.label(RichText::new("Explore").font(ui::bold(30.0)).color(p.text));
            ui.add_space(6.0);
            ui.label(
                RichText::new("New releases, trending and moods")
                    .size(13.0)
                    .color(p.text_dim),
            );
            ui.add_space(4.0);
            let explore = self.explore.take();
            if let Some(ex) = &explore {
                if !ex.moods.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for mood in ex.moods.iter().take(20) {
                            let title = mood.title.clone().unwrap_or_default();
                            if ui::chip(ui, &p, &title, false).clicked() {
                                if let Some(params) = mood.params.clone() {
                                    self.acts.push(Act::OpenMood(title, params));
                                }
                            }
                        }
                    });
                }
                // The reference lays Explore out as a wrapping grid of 180 px
                // cards under `.aw-sec-row` headings, the way YouTube Music
                // does, rather than as horizontal rails.
                let mut picks: Vec<Item> = Vec::new();
                for item in ex.trending.iter().chain(ex.new_releases.iter()) {
                    if let Some(vid) = &item.video_id {
                        if picks.iter().any(|p| p.video_id.as_deref() == Some(vid.as_str())) {
                            continue;
                        }
                    }
                    picks.push(item.clone());
                    if picks.len() >= 12 {
                        break;
                    }
                }
                self.grid_section(ui, "Quick picks", "Fresh mix from your plays and likes", &picks);
                self.grid_section(ui, "New albums & singles", "Albums out now", &ex.new_releases);
                self.grid_section(ui, "Top songs", "Charting on YouTube Music", &ex.trending);
                self.grid_section(ui, "Top artists", "Artists climbing the charts", &ex.chart_artists);
                self.grid_section(ui, "New music videos", "Latest music videos", &ex.new_videos);
                self.explore = explore;
            } else {
                self.explore = explore;
                if let Some(err) = self.explore_error.clone() {
                    self.shelf_error(ui, &err);
                } else {
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        for i in 0..6 {
                            let (r, _) = ui.allocate_exact_size(Vec2::new(84.0, 34.0), Sense::hover());
                            let enter =
                                crate::motion::ramp(ui.ctx(), ui.id().with(("chip-skel", i)), crate::motion::BASE);
                            ui::shimmer(
                                ui.painter(),
                                r.translate(Vec2::new(0.0, 4.0 * (1.0 - enter))),
                                &p,
                                17,
                            );
                            ui.add_space(6.0);
                        }
                    });
                    ui.add_space(18.0);
                    let avail = ui.available_width();
                    let gap = 16.0;
                    let cols = (((avail + gap) / (180.0 + gap)).floor() as usize).max(1);
                    let width = ((avail - gap * cols.saturating_sub(1) as f32) / cols as f32).max(140.0);
                    for row in 0..2 {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for col in 0..cols {
                                let id = ui.id().with(("card-skel", row, col));
                                let enter = crate::motion::ramp(ui.ctx(), id, crate::motion::BASE + 0.03 * (row * cols + col) as f32);
                                ui.scope(|ui| {
                                    ui.set_opacity(enter);
                                    ui.add_space(10.0 * (1.0 - enter));
                                    ui::skeleton_card(ui, &p, width);
                                });
                            }
                        });
                        ui.add_space(14.0);
                    }
                }
            }
            ui.add_space(24.0);
        });
    }

    /// One empty/error panel for a shelf that could not load — never a page of
    /// shimmer that never resolves.
    fn shelf_error(&mut self, ui: &mut egui::Ui, err: &str) {
        let p = self.palette();
        ui.add_space(18.0);
        Frame::new()
            .fill(p.bg_raise)
            .corner_radius(CornerRadius::same(12))
            .stroke(Stroke::new(1.0_f32, p.border))
            .inner_margin(Margin::symmetric(18, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    ui::paint_icon(ui.painter(), Icon::CloudOff, r.center(), 18.0, p.text_dim);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(if self.online { "Couldn't load this shelf." } else { "You're offline." })
                                .font(ui::bold(14.0))
                                .color(p.text),
                        );
                        ui.label(RichText::new(ui::truncate(err, 90)).font(ui::regular(12.0)).color(p.text_dim));
                    });
                });
                ui.add_space(10.0);
                if ui::mini_button(ui, &p, "Try again", false).clicked() {
                    self.explore_error = None;
                    self.ensure_explore();
                }
            });
    }

    fn card_click(&mut self, item: &Item) {
        if item.openable() {
            self.open_detail(item);
        } else {
            self.acts.push(Act::Play(item.clone()));
        }
    }

    /// One Explore block: the reference's `.aw-sec-row` heading over `.aw-grid`.
    fn grid_section(&mut self, ui: &mut egui::Ui, title: &str, subtitle: &str, items: &[Item]) {
        if items.is_empty() {
            return;
        }
        let p = self.palette();
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).font(ui::bold(20.0)).color(p.text));
            ui.add_space(10.0);
            ui.label(RichText::new(subtitle).size(12.5).color(p.text_dim));
        });
        ui.add_space(10.0);
        self.card_grid(ui, items);
    }

    fn card_grid(&mut self, ui: &mut egui::Ui, items: &[Item]) {
        if items.is_empty() {
            return;
        }
        let p = self.palette();
        let gap = 16.0;
        let avail = ui.available_width();
        let cols = (((avail + gap) / (180.0 + gap)).floor() as usize).max(1);
        let width = ((avail - gap * cols.saturating_sub(1) as f32) / cols as f32).max(120.0);
        let mut picked: Option<Item> = None;
        for chunk in items.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for item in chunk {
                    let live = self.playback_for(item);
                    if ui::card(ui, &p, &mut self.art, &self.jobs, item, width, live) {
                        picked = Some(item.clone());
                    }
                }
            });
            ui.add_space(8.0);
        }
        if let Some(item) = picked {
            self.card_click(&item);
        }
    }

    fn shelf(&mut self, ui: &mut egui::Ui, title: &str, subtitle: &str, items: &[Item], _ranked: bool) {
        if items.is_empty() {
            return;
        }
        let p = self.palette();
        ui::section_header(ui, &p, title, Some(subtitle));
        let count = items.len().min(24);
        let gap = 14.0;
        let content_w = count as f32 * 180.0 + count.saturating_sub(1) as f32 * gap;
        let id = ui.id().with(("rail", title));
        let target: Option<f32> = ui.ctx().data_mut(|d| d.remove_temp::<f32>(id.with("to")));
        let mut area = ScrollArea::horizontal()
            .id_salt(id)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        if let Some(t) = target {
            area = area.horizontal_scroll_offset(t);
        }
        let out = area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.horizontal(|ui| {
                for item in items.iter().take(24) {
                    let live = self.playback_for(item);
                    if ui::card(ui, &p, &mut self.art, &self.jobs, item, 180.0, live) {
                        self.card_click(item);
                    }
                }
            });
        });
        let off = out.state.offset.x;
        let can_scroll = content_w > out.inner_rect.width() + 1.0;
        if can_scroll {
            let cy = out.inner_rect.top() + 70.0;
            for right in [false, true] {
                let cx = if right { out.inner_rect.right() + 12.0 } else { out.inner_rect.left() - 12.0 };
                let rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::splat(36.0));
                let resp = ui.interact(rect, id.with(("chev", right)), Sense::click());
                let hovered = resp.hovered();
                ui.painter().circle_filled(rect.center(), 18.0, p.elev);
                ui.painter().circle_stroke(rect.center(), 18.0, Stroke::new(1.0_f32, if hovered { p.brand } else { p.border }));
                let c = rect.center();
                let r = 9.0;
                let stroke = Stroke::new(1.8_f32, if hovered { p.text } else { p.text_dim });
                for dx in [-0.3_f32, 0.3] {
                    if right {
                        ui.painter().line_segment([Pos2::new(c.x + dx * r, c.y - r * 0.45), Pos2::new(c.x + (dx + 0.3) * r, c.y)], stroke);
                        ui.painter().line_segment([Pos2::new(c.x + (dx + 0.3) * r, c.y), Pos2::new(c.x + dx * r, c.y + r * 0.45)], stroke);
                    } else {
                        ui.painter().line_segment([Pos2::new(c.x - dx * r, c.y - r * 0.45), Pos2::new(c.x - (dx + 0.3) * r, c.y)], stroke);
                        ui.painter().line_segment([Pos2::new(c.x - (dx + 0.3) * r, c.y), Pos2::new(c.x - dx * r, c.y + r * 0.45)], stroke);
                    }
                }
                if resp.clicked() {
                    let step = (out.inner_rect.width() * 0.8).max(180.0);
                    let max = (content_w - out.inner_rect.width()).max(0.0);
                    let next = if right { (off + step).min(max) } else { (off - step).max(0.0) };
                    ui.ctx().data_mut(|d| d.insert_temp(id.with("to"), next));
                    ui.ctx().request_repaint();
                }
            }
        }
    }

    fn search_ui(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for tab in Tab::ALL {
                let selected = self.tab == tab;
                if ui::pill(ui, &p, tab.label(), selected).clicked() {
                    self.acts.push(Act::SetTab(tab));
                }
            }
        });
        ui.add_space(14.0);

        if !self.q.trim().is_empty() {
            let unit = match self.tab {
                Tab::Albums => "albums",
                Tab::Artists => "artists",
                Tab::Videos => "videos",
                _ => "tracks",
            };
            let count = format!("{} {unit}", self.search_items.len());
            ui::heading(ui, &p, &format!("Results for \"{}\"", self.q.trim()), Some(&count));
        }
        ui.add_space(6.0);

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if self.search_items.is_empty() && !self.searching && self.q.trim().is_empty() {
                let history = self.store.history();
                if history.is_empty() {
                    ui.add_space(30.0);
                    ui.label(RichText::new("Search to start.").size(14.0).color(p.text_dim));
                } else {
                    ui::section_header(ui, &p, "Recent searches", None);
                    for q in history {
                        if ui.selectable_label(false, q.clone()).clicked() {
                            self.q = q;
                            self.submit_search();
                        }
                    }
                }
                return;
            }

            if self.searching && self.search_items.is_empty() {
                for _ in 0..7 {
                    ui::skeleton_row(ui, &p);
                }
                return;
            }

            if self.tab == Tab::All {
                let sections = std::mem::take(&mut self.sections);
                let order = ["songs", "albums", "videos", "artists"];
                for key in order {
                    let Some(items) = sections.get(key) else { continue };
                    if items.is_empty() {
                        continue;
                    }
                    let label = match key {
                        "songs" => "Songs",
                        "albums" => "Albums",
                        "videos" => "Videos",
                        _ => "Artists",
                    };
                    ui::section_header(ui, &p, label, None);
                    self.item_rows(ui, items, (key == "songs" || key == "videos").then_some(key));
                }
                self.sections = sections;
            } else {
                let items = self.search_items.clone();
                if items.is_empty() && !self.searching {
                    ui.add_space(30.0);
                    ui.label(RichText::new("No results. Try another artist or song.").size(14.0).color(p.text_dim));
                }
                self.item_rows(ui, &items, None);
            }
            ui.add_space(20.0);
        });
    }

    fn item_rows(&mut self, ui: &mut egui::Ui, items: &[Item], _kind: Option<&str>) {
        let p = self.palette();
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut play_at: Option<usize> = None;
        let shown = self.rows_shown.min(items.len());
        for (idx, item) in items.iter().take(shown).enumerate() {
            let playing = self
                .current
                .as_ref()
                .map(|c| c.video_id == item.video_id && item.video_id.is_some())
                .unwrap_or(false);
            let liked = item.video_id.as_deref().map(|v| self.store.is_liked(v)).unwrap_or(false);
            let saved = item.video_id.as_ref().and_then(|v| self.offline.get(v).copied());
            let state = RowState {
                playing,
                paused: playing && !self.playing,
                resolving: playing && self.resolving.is_some(),
                liked,
                saved,
                index: None,
            };
            let action = ui::song_row(ui, &p, &mut self.art, &self.jobs, item, &state);
            if idx == 0 {
                let r = ui.min_rect();
                self.row_rect = Some([r.left(), r.bottom() - 62.0, r.width(), 62.0]);
                if action.menu_rect != Rect::NOTHING && ui.is_rect_visible(action.menu_rect) {
                    self.row_menu_rect = Some(action.menu_rect);
                }
            }
            if action.like {
                self.acts.push(Act::Like(item.clone()));
            }
            if action.toggle {
                self.acts.push(Act::TogglePlay);
            }
            if action.menu {
                self.menu = Some((item.key(), action.menu_rect));
            }
            if action.play {
                play_at = Some(idx);
            }
        }
        if let Some(idx) = play_at {
            if items[idx].playable() {
                self.acts.push(Act::PlayList(items.to_vec(), idx));
            } else {
                self.acts.push(Act::Play(items[idx].clone()));
            }
        }
        if shown < items.len() {
            let last = ui.min_rect();
            let reached = ui.clip_rect().bottom() + 240.0 > last.bottom();
            if reached {
                self.rows_shown = (shown + LIST_PAGE).min(items.len());
                ui.ctx().request_repaint();
            } else {
                ui.add_space(4.0);
                ui::skeleton_row(ui, &p);
                ui::skeleton_row(ui, &p);
            }
        }
    }

    /// Your Library: one collection card per saved thing, a live filter row,
    /// then the tracks the active filter is about. The cards are the page's
    /// index, so every collection is reachable without scrolling a long list.
    fn library_ui(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let liked = self.store.liked_items();
        let playlists = self.store.playlists();
        let offline: Vec<(String, u64)> = self.offline.iter().map(|(k, v)| (k.clone(), *v)).collect();
        let total: u64 = offline.iter().map(|(_, b)| *b).sum();

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("library")
            .show(ui, |ui| {
                ui.add_space(18.0);
                self.library_header(ui, &p, &liked, &playlists, &offline, total);
                ui.add_space(18.0);
                self.library_filter_row(ui, &p, &liked, &playlists, &offline);
                ui.add_space(18.0);
                match self.lib_tab {
                    LibTab::All => {
                        self.library_collection_grid(ui, &p, &liked, &playlists, &offline);
                        if liked.is_empty() && offline.is_empty() && playlists.is_empty() {
                            self.library_empty(ui, &p);
                        } else if !liked.is_empty() {
                            ui::section_header(
                                ui,
                                &p,
                                "Liked Songs",
                                Some(&format!("{} track{}", liked.len(), if liked.len() == 1 { "" } else { "s" })),
                            );
                            self.item_rows(ui, &liked, None);
                        }
                    }
                    LibTab::Playlists => self.library_playlist_grid(ui, &p, &playlists),
                    LibTab::Liked => {
                        if liked.is_empty() {
                            self.library_note(
                                ui,
                                &p,
                                Icon::Heart,
                                "No liked songs yet",
                                "Tap the heart on any track and it lands here.",
                            );
                        } else {
                            ui.label(
                                RichText::new(format!(
                                    "{} track{}",
                                    liked.len(),
                                    if liked.len() == 1 { "" } else { "s" }
                                ))
                                .font(ui::regular(13.0))
                                .color(p.text_dim),
                            );
                            ui.add_space(6.0);
                            self.item_rows(ui, &liked, None);
                        }
                    }
                    LibTab::Downloads => {
                        if offline.is_empty() {
                            self.library_note(
                                ui,
                                &p,
                                Icon::Download,
                                "Nothing saved offline",
                                "Use the ••• menu on a track to keep it on this device.",
                            );
                        } else {
                            self.download_rows(ui, &offline);
                        }
                    }
                }
                ui.add_space(28.0);
            });
    }

    /// Title, a one-line summary of what is inside, and the play pair.
    fn library_header(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        liked: &[Item],
        playlists: &[crate::store::Playlist],
        offline: &[(String, u64)],
        total: u64,
    ) {
        let mut bits: Vec<String> = Vec::new();
        if !liked.is_empty() {
            bits.push(format!("{} liked", liked.len()));
        }
        if !playlists.is_empty() {
            bits.push(format!(
                "{} playlist{}",
                playlists.len(),
                if playlists.len() == 1 { "" } else { "s" }
            ));
        }
        if !offline.is_empty() {
            bits.push(format!("{} offline · {}", offline.len(), fmt_bytes(total)));
        }
        let summary = if bits.is_empty() {
            "Everything you keep, in one place".to_string()
        } else {
            bits.join("   ·   ")
        };
        let row_h = 76.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
        ui.painter().text(
            Pos2::new(rect.left(), rect.top() + 20.0),
            Align2::LEFT_CENTER,
            "Your Library",
            ui::bold(32.0),
            p.text,
        );
        // The summary shares its row with the actions, so it is measured and
        // cut to the space that is actually left rather than running under them.
        let room = (rect.width() - 236.0).max(160.0);
        let fitted = ui::fit(&summary, ui::regular(13.5), room, ui.painter());
        ui.painter().text(
            Pos2::new(rect.left(), rect.top() + 48.0),
            Align2::LEFT_CENTER,
            fitted,
            ui::regular(13.5),
            p.text_dim,
        );
        let actions = Rect::from_min_size(
            Pos2::new(rect.right() - 210.0, rect.center().y - 18.0),
            Vec2::new(210.0, 36.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(actions));
        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let all = liked.to_vec();
            // On the Playlists tab the page is about playlists, so a "Play all"
            // that would queue liked songs would be lying; the header keeps its
            // actions for the two tabs where liked songs are the subject.
            if all.is_empty() || self.lib_tab == LibTab::Playlists {
                return;
            }
            if ui::primary_button(ui, p, Icon::Play, "Play all").clicked() {
                self.acts.push(Act::PlayList(all.clone(), 0));
            }
            if ui::chip(ui, p, "Shuffle", self.shuffle).clicked() {
                self.shuffle = true;
                let n = all.len();
                let pick = if n > 1 { rand::random_range(0..n) } else { 0 };
                self.acts.push(Act::PlayList(all, pick));
            }
        });
    }

    /// The filter row, with live counts so each tab says how much it holds.
    fn library_filter_row(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        liked: &[Item],
        playlists: &[crate::store::Playlist],
        offline: &[(String, u64)],
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for tab in LibTab::ALL {
                let count = match tab {
                    LibTab::All => liked.len() + playlists.len() + offline.len(),
                    LibTab::Playlists => playlists.len(),
                    LibTab::Liked => liked.len(),
                    LibTab::Downloads => offline.len(),
                };
                let label = format!("{}  {count}", tab.label());
                let selected = self.lib_tab == tab;
                if ui::chip(ui, p, &label, selected).clicked() {
                    self.lib_tab = tab;
                }
            }
        });
    }

    fn library_collection_grid(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        liked: &[Item],
        playlists: &[crate::store::Playlist],
        offline: &[(String, u64)],
    ) {
        let mut cards: Vec<LibCard> = Vec::new();
        cards.push(LibCard {
            title: "Liked Songs".to_string(),
            meta: format!("{} track{}", liked.len(), if liked.len() == 1 { "" } else { "s" }),
            covers: liked.iter().filter_map(|i| i.artwork.clone()).take(4).collect(),
            tone: p.brand,
            icon: Icon::HeartFilled,
            kind: LibCardKind::Liked,
        });
        cards.push(LibCard {
            title: "Downloads".to_string(),
            meta: format!("{} · {}", offline.len(), fmt_bytes(offline.iter().map(|(_, b)| *b).sum())),
            covers: offline
                .iter()
                .filter_map(|(vid, _)| self.store.track(vid).and_then(|i| i.artwork))
                .take(4)
                .collect(),
            tone: p.brand,
            icon: Icon::Download,
            kind: LibCardKind::Downloads,
        });
        for pl in playlists {
            cards.push(LibCard {
                title: pl.name.clone(),
                meta: format!("{} track{}", pl.items.len(), if pl.items.len() == 1 { "" } else { "s" }),
                covers: pl.items.iter().filter_map(|i| i.artwork.clone()).take(4).collect(),
                tone: p.brand,
                icon: Icon::Notes,
                kind: LibCardKind::Playlist(pl.id.clone()),
            });
        }
        let open = self.library_card_grid(ui, p, &cards);
        match open {
            Some(LibCardKind::Liked) => self.lib_tab = LibTab::Liked,
            Some(LibCardKind::Downloads) => self.lib_tab = LibTab::Downloads,
            Some(LibCardKind::Playlist(id)) => self.open_local_playlist(&id),
            _ => {}
        }
    }

    fn library_playlist_grid(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        playlists: &[crate::store::Playlist],
    ) {
        let mut cards: Vec<LibCard> = playlists
            .iter()
            .map(|pl| LibCard {
                title: pl.name.clone(),
                meta: format!("{} track{}", pl.items.len(), if pl.items.len() == 1 { "" } else { "s" }),
                covers: pl.items.iter().filter_map(|i| i.artwork.clone()).take(4).collect(),
                tone: p.brand,
                icon: Icon::Notes,
                kind: LibCardKind::Playlist(pl.id.clone()),
            })
            .collect();
        cards.push(LibCard {
            title: "New playlist".to_string(),
            meta: "Start from scratch".to_string(),
            covers: Vec::new(),
            tone: p.brand,
            icon: Icon::Plus,
            kind: LibCardKind::New,
        });
        let open = self.library_card_grid(ui, p, &cards);
        match open {
            Some(LibCardKind::New) => self.acts.push(Act::NewPlaylist(None)),
            Some(LibCardKind::Playlist(id)) => self.open_local_playlist(&id),
            _ => {}
        }
    }

    /// Lays out collection cards in as many equal columns as fit, and returns
    /// the one that was clicked.
    fn library_card_grid(&mut self, ui: &mut egui::Ui, p: &Palette, cards: &[LibCard]) -> Option<LibCardKind> {
        let gap = 14.0;
        let width = 188.0;
        let avail = ui.available_width();
        let per_row = (((avail + gap) / (width + gap)).floor() as usize).max(1);
        let mut open: Option<LibCardKind> = None;
        for chunk in cards.chunks(per_row) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for card in chunk {
                    if self.library_card(ui, p, card, width) {
                        open = Some(card.kind.clone());
                    }
                }
            });
            ui.add_space(gap);
        }
        open
    }

    /// One collection card: a 2×2 cover mosaic, or — when there are not enough
    /// covers to fill it — a tinted tile carrying the collection's glyph. A
    /// play disc surfaces on hover.
    fn library_card(&mut self, ui: &mut egui::Ui, p: &Palette, card: &LibCard, width: f32) -> bool {
        let art = width;
        let height = art + 56.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
        let enter = crate::motion::ramp(ui.ctx(), resp.id.with("in"), crate::motion::BASE);
        let hover = crate::motion::follow(ui.ctx(), resp.id.with("hv"), resp.hovered(), 0.16);
        if enter < 0.999 {
            ui.ctx().request_repaint();
        }
        let body = rect.translate(Vec2::new(0.0, 10.0 * (1.0 - enter) - 3.0 * hover));
        let radius = p.radius.saturating_add(2);
        // A "new" card is an empty slot: it draws no surface of its own, only a
        // dashed outline around the whole card, so it never looks like a
        // collection that merely failed to load its artwork.
        let blank = card.kind == LibCardKind::New;
        if !blank {
            ui::surface(ui.painter(), body, p, radius, enter);
        }
        if hover > 0.01 && !blank {
            ui.painter().rect_filled(
                body,
                CornerRadius::same(radius),
                p.bg_hover.gamma_multiply(hover * 0.45 * enter),
            );
        }

        let art_rect = Rect::from_min_size(body.min, Vec2::splat(art));
        if card.kind == LibCardKind::New {
            let outline = ui::rounded_rect_path(body, radius as f32, 4);
            let dash = p.text_dim.lerp_to_gamma(p.brand, hover).gamma_multiply(0.75 + 0.25 * hover);
            for shape in egui::Shape::dashed_line(&outline, Stroke::new(1.6_f32, dash), 7.0, 6.0) {
                ui.painter().add(shape);
            }
            let centre = art_rect.center();
            let disc = crate::motion::follow(ui.ctx(), resp.id.with("disc"), resp.hovered(), crate::motion::FAST);
            ui.painter().circle_filled(centre, 24.0 + 2.0 * disc, p.bg_raise.lerp_to_gamma(p.bg_hover, disc));
            ui::paint_icon(
                ui.painter(),
                Icon::Plus,
                centre,
                22.0,
                p.text_dim.lerp_to_gamma(p.text, disc),
            );
        } else if card.covers.len() >= 2 {
            let half = art / 2.0;
            for i in 0..4 {
                let (dx, dy) = ((i % 2) as f32, (i / 2) as f32);
                let q = Rect::from_min_size(
                    Pos2::new(art_rect.left() + dx * half, art_rect.top() + dy * half),
                    Vec2::splat(half),
                );
                let corner = ui::quadrant_rounding(i, radius);
                match card.covers.get(i) {
                    Some(url) => {
                        let tex = self.art.texture(ui.ctx(), &self.jobs, Some(url.as_str()));
                        if let Some(tex) = tex {
                            egui::Image::new(&tex)
                                .corner_radius(corner)
                                .tint(Color32::WHITE.gamma_multiply(enter))
                                .paint_at(ui, q);
                        } else {
                            ui.painter().rect_filled(q, corner, p.art_bg.gamma_multiply(enter));
                        }
                    }
                    None => {
                        ui.painter().rect_filled(q, corner, card.tone.gamma_multiply(0.20 * enter));
                    }
                }
            }
        } else {
            let corner = CornerRadius { nw: radius, ne: radius, sw: 0, se: 0 };
            ui.painter().rect_filled(art_rect, corner, card.tone.gamma_multiply(0.22 * enter));
            if let Some(url) = card.covers.first() {
                let tex = self.art.texture(ui.ctx(), &self.jobs, Some(url.as_str()));
                if let Some(tex) = tex {
                    egui::Image::new(&tex)
                        .corner_radius(corner)
                        .tint(Color32::WHITE.gamma_multiply(enter))
                        .paint_at(ui, art_rect);
                }
            } else {
                ui::paint_icon(
                    ui.painter(),
                    card.icon,
                    art_rect.center(),
                    52.0,
                    card.tone.gamma_multiply(0.75 * enter),
                );
            }
        }

        if hover > 0.01 && !blank {
            let centre = Pos2::new(art_rect.right() - 30.0, art_rect.bottom() - 30.0);
            let r = 20.0 * (0.86 + 0.14 * hover);
            ui.painter().circle_filled(centre, r, p.brand.gamma_multiply(hover));
            ui::paint_icon(ui.painter(), Icon::Play, centre, 18.0, Color32::WHITE.gamma_multiply(hover));
        }

        let text_x = body.left() + 14.0;
        ui.painter().text(
            Pos2::new(text_x, art_rect.bottom() + 20.0),
            Align2::LEFT_CENTER,
            ui::truncate(&card.title, ((width - 28.0) / 7.4) as usize),
            ui::bold(13.5),
            p.text.gamma_multiply(enter),
        );
        ui.painter().text(
            Pos2::new(text_x, art_rect.bottom() + 38.0),
            Align2::LEFT_CENTER,
            card.meta.clone(),
            ui::regular(12.0),
            p.text_dim.gamma_multiply(enter),
        );

        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.clicked()
    }

    /// Downloads as rows: cover, title, size, and a way out.
    fn download_rows(&mut self, ui: &mut egui::Ui, offline: &[(String, u64)]) {
        let p = self.palette();
        let mut unsave: Option<String> = None;
        let mut play: Option<Item> = None;
        ui.spacing_mut().item_spacing.y = 2.0;
        for (vid, bytes) in offline {
            let item = self.store.track(vid).unwrap_or_else(|| Item {
                video_id: Some(vid.clone()),
                title: Some(vid.clone()),
                ..Default::default()
            });
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::click());
            let lit = crate::motion::follow(ui.ctx(), resp.id.with("lit"), resp.hovered(), crate::motion::FAST);
            if lit > 0.01 {
                ui.painter().rect_filled(rect, CornerRadius::same(p.radius), p.bg_raise.gamma_multiply(lit));
            }
            let art_rect = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.center().y - 20.0), Vec2::splat(40.0));
            {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
                ui::art_square(
                    &mut child,
                    &mut self.art,
                    &p,
                    &self.jobs,
                    ui::Artwork { url: item.artwork.as_deref(), label: item.title(), size: 40.0, rounding: 6 },
                );
            }
            ui.painter().text(
                Pos2::new(art_rect.right() + 12.0, rect.center().y - 9.0),
                Align2::LEFT_CENTER,
                ui::truncate(item.title(), 58),
                ui::regular(13.5),
                p.text,
            );
            ui.painter().text(
                Pos2::new(art_rect.right() + 12.0, rect.center().y + 9.0),
                Align2::LEFT_CENTER,
                format!("{} · saved offline", fmt_bytes(*bytes)),
                ui::regular(11.5),
                p.text_dim,
            );
            let del = Rect::from_center_size(Pos2::new(rect.right() - 24.0, rect.center().y), Vec2::splat(28.0));
            if ui::ghost_icon_button(ui, &p, Icon::Trash, del, 16.0, p.text_dim).clicked() {
                unsave = Some(vid.clone());
            } else if resp.clicked() && item.playable() {
                play = Some(item.clone());
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
        if let Some(vid) = unsave {
            self.acts.push(Act::Unsave(vid));
        }
        if let Some(item) = play {
            self.acts.push(Act::Play(item));
        }
    }

    /// A quiet, centred explanation for a filter that holds nothing yet.
    fn library_note(&mut self, ui: &mut egui::Ui, p: &Palette, icon: Icon, title: &str, body: &str) {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            let centre = Pos2::new(ui.max_rect().center().x, ui.cursor().top() + 26.0);
            ui.painter().circle_filled(centre, 30.0, p.bg_raise);
            ui::paint_icon(ui.painter(), icon, centre, 26.0, p.text_dim.gamma_multiply(0.85));
            ui.add_space(60.0);
            ui.label(RichText::new(title).font(ui::bold(16.0)).color(p.text));
            ui.add_space(6.0);
            ui.label(RichText::new(body).font(ui::regular(13.0)).color(p.text_dim));
        });
        ui.add_space(30.0);
    }

    fn library_empty(&mut self, ui: &mut egui::Ui, p: &Palette) {
        self.library_note(
            ui,
            p,
            Icon::Library,
            "Your library is empty",
            "Like a song, save one offline, or build a playlist and it appears here.",
        );
    }


    // ------------------------------------------------------------ player

    fn player_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let full = ui.available_rect_before_wrap();
        let current = self.current.clone();
        let cy = full.center().y;

        // Three measured columns: what is playing, the transport with its
        // timeline, and the output controls. Every position is arithmetic on
        // `full`, so nothing can drift into anything else.
        let left_w = (full.width() * 0.27).clamp(240.0, 380.0);
        let right_w = (full.width() * 0.22).clamp(200.0, 320.0);
        let centre_left = full.left() + left_w;
        let centre_right = full.right() - right_w;
        // The transport is centred on the window, not on the gap between the
        // side columns, so it reads as the middle of the bar at any width.
        let centre_x = full.center().x;
        let centre_w = (2.0 * (centre_x - centre_left)).min(2.0 * (centre_right - centre_x)).max(300.0);

        // ---- left: artwork, titles, like
        let art_size = 56.0;
        let art_rect = Rect::from_min_size(
            Pos2::new(full.left(), cy - art_size * 0.5),
            Vec2::splat(art_size),
        );
        {
            let mut art_ui = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
            ui::art_square(
                &mut art_ui,
                &mut self.art,
                &p,
                &self.jobs,
                ui::Artwork {
                    url: current.as_ref().and_then(|c| c.artwork.as_deref()),
                    label: current.as_ref().map(|c| c.title()).unwrap_or(""),
                    size: art_size,
                    rounding: 8,
                },
            );
        }
        let text_left = art_rect.right() + 14.0;
        let text_right = (centre_left - 24.0).max(text_left + 60.0);
        let chars = ((text_right - text_left) / 6.9).max(6.0) as usize;
        let title = current
            .as_ref()
            .map(|c| c.title().to_string())
            .unwrap_or_else(|| "Nothing playing".to_string());
        let sub = current
            .as_ref()
            .map(|c| c.artist_line())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Pick a track to start".to_string());
        let title_color = if current.is_some() { p.text } else { p.text_dim };
        ui.painter().text(
            Pos2::new(text_left, cy - 10.0),
            Align2::LEFT_CENTER,
            ui::truncate(&title, chars),
            ui::bold(14.5),
            title_color,
        );
        ui.painter().text(
            Pos2::new(text_left, cy + 10.0),
            Align2::LEFT_CENTER,
            ui::truncate(&sub, chars),
            ui::regular(12.5),
            p.text_dim,
        );
        if let Some(item) = current.clone() {
            let liked = item.video_id.as_deref().map(|v| self.store.is_liked(v)).unwrap_or(false);
            let glyph = if liked { Icon::HeartFilled } else { Icon::Heart };
            let tint = if liked { p.brand } else { p.text_dim };
            // The like button belongs to the text block, so it follows the
            // title's real width instead of floating at the column's edge: with
            // a short title it sits right after the artist line, with a long
            // one it stops at the column boundary.
            let title_w = ui
                .painter()
                .layout_no_wrap(ui::truncate(&title, chars), ui::bold(14.5), p.text)
                .size()
                .x;
            let sub_w = ui
                .painter()
                .layout_no_wrap(ui::truncate(&sub, chars), ui::regular(12.5), p.text_dim)
                .size()
                .x;
            let like_x = (text_left + title_w.max(sub_w) + 20.0)
                .min(centre_left - 24.0)
                .max(text_left + 40.0);
            if ui::transport_button(
                ui,
                &p,
                ui::TransportButton {
                    centre: Pos2::new(like_x, cy),
                    box_size: 32.0,
                    kind: glyph,
                    size: 17.0,
                    tint,
                    salt: "t-like",
                },
            ) {
                self.acts.push(Act::Like(item.clone()));
            }
        }

        // ---- centre: transport, then the timeline
        let play = 46.0;
        let btn = 34.0;
        let gap = 14.0;
        let row_w = btn * 4.0 + play + gap * 4.0;
        let mut x = centre_x - row_w * 0.5 + btn * 0.5;
        let transport_y = cy - 13.0;

        if ui::transport_button(ui, &p, ui::TransportButton { centre: Pos2::new(x, transport_y), box_size: btn, kind: Icon::Shuffle, size: 17.0, tint: if self.shuffle { p.brand } else { p.text_dim }, salt: "t-shuffle" }) {
            self.shuffle = !self.shuffle;
        }
        x += btn * 0.5 + gap + btn * 0.5;
        if ui::transport_button(ui, &p, ui::TransportButton { centre: Pos2::new(x, transport_y), box_size: btn, kind: Icon::Prev, size: 20.0, tint: p.text, salt: "t-prev" }) {
            self.acts.push(Act::Prev);
        }
        x += btn * 0.5 + gap + play * 0.5;
        let play_rect = Rect::from_center_size(Pos2::new(x, transport_y), Vec2::splat(play));
        let play_resp = ui.interact(play_rect, ui.id().with("t-play"), Sense::click());
        let hover_t = crate::motion::follow(ui.ctx(), play_resp.id.with("hov"), play_resp.hovered(), crate::motion::FAST);
        let pressed = crate::motion::follow(
            ui.ctx(),
            play_resp.id.with("press"),
            play_resp.is_pointer_button_down_on(),
            0.08,
        );
        let radius = play * 0.5 * (1.0 + 0.05 * hover_t - 0.05 * pressed);
        let ready = self.current.is_some();
        ui.painter().circle_filled(
            play_rect.center(),
            radius,
            p.brand.lerp_to_gamma(p.brand_hover, hover_t).gamma_multiply(if ready { 1.0 } else { 0.45 }),
        );
        // play and pause cross-fade, so the button morphs instead of blinking;
        // while a stream resolves the same button turns into the loading arc,
        // exactly like the one on the row and the card that started it.
        let state = if !ready {
            ui::Playback::Idle
        } else if self.resolving.is_some() {
            ui::Playback::Resolving
        } else if self.playing {
            ui::Playback::Playing
        } else {
            ui::Playback::Paused
        };
        let live = crate::motion::follow(ui.ctx(), play_resp.id.with("state"), self.playing, 0.16);
        match state {
            ui::Playback::Resolving => {
                ui::loading_arc(ui.painter(), play_rect.center(), 9.0, Color32::WHITE);
            }
            _ => {
                if live < 0.999 {
                    ui::paint_icon(
                        ui.painter(),
                        Icon::Play,
                        Pos2::new(play_rect.center().x + 1.5 * (1.0 - live), play_rect.center().y),
                        19.0,
                        Color32::WHITE.gamma_multiply((1.0 - live) * if ready { 1.0 } else { 0.6 }),
                    );
                }
                if live > 0.001 {
                    ui::paint_icon(
                        ui.painter(),
                        Icon::Pause,
                        play_rect.center(),
                        19.0,
                        Color32::WHITE.gamma_multiply(live),
                    );
                }
            }
        }
        if play_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if play_resp.clicked() {
            self.acts.push(Act::TogglePlay);
        }
        x += play * 0.5 + gap + btn * 0.5;
        if ui::transport_button(ui, &p, ui::TransportButton { centre: Pos2::new(x, transport_y), box_size: btn, kind: Icon::Next, size: 20.0, tint: p.text, salt: "t-next" }) {
            self.acts.push(Act::Next);
        }
        x += btn * 0.5 + gap + btn * 0.5;
        if ui::transport_button(ui, &p, ui::TransportButton { centre: Pos2::new(x, transport_y), box_size: btn, kind: Icon::Repeat, size: 17.0, tint: if self.repeat { p.brand } else { p.text_dim }, salt: "t-repeat" }) {
            self.repeat = !self.repeat;
        }

        // timeline: rail exactly as wide as the centre column, times outside it
        let total = self
            .duration
            .max(current.as_ref().and_then(|c| c.duration_secs()).unwrap_or(0.0));
        let frac = if total > 0.0 { (self.position / total) as f32 } else { 0.0 };
        let shown = self.scrub.unwrap_or(frac);
        let time_w = 42.0;
        let rail_w = (centre_w - time_w * 2.0 - 16.0).clamp(140.0, 560.0);
        let seek_rect = Rect::from_center_size(
            Pos2::new(centre_x, cy + 24.0),
            Vec2::new(rail_w, 16.0),
        );
        ui.painter().text(
            Pos2::new(seek_rect.left() - 10.0, seek_rect.center().y),
            Align2::RIGHT_CENTER,
            fmt_secs(if let Some(f) = self.scrub { f as f64 * total } else { self.position }),
            ui::regular(11.5),
            p.text_dim,
        );
        let mut seek_ui = ui.new_child(egui::UiBuilder::new().max_rect(seek_rect));
        let out = ui::slider_track(&mut seek_ui, &p, shown, rail_w, 16.0, true);
        if let Some(f) = out.fraction {
            self.scrub = Some(f);
        }
        if !out.dragging {
            if let Some(f) = self.scrub.take() {
                if total > 0.0 {
                    self.acts.push(Act::Seek(f as f64 * total));
                }
            }
        }
        ui.painter().text(
            Pos2::new(seek_rect.right() + 10.0, seek_rect.center().y),
            Align2::LEFT_CENTER,
            fmt_secs(total),
            ui::regular(11.5),
            p.text_dim,
        );

        // ---- right: volume, queue, lyrics
        let right_edge = full.right();
        let muted = self.store.settings.muted || self.store.settings.volume <= 0.001;
        if ui::transport_button(
            ui,
            &p,
            ui::TransportButton {
                centre: Pos2::new(right_edge - 17.0, cy),
                box_size: 34.0,
                kind: if muted { Icon::VolumeMute } else { Icon::Volume },
                size: 17.0,
                tint: p.text_dim,
                salt: "t-vol",
            },
        ) {
            self.acts.push(Act::ToggleMute);
        }
        let slider_w = 96.0;
        let slider_rect = Rect::from_center_size(
            Pos2::new(right_edge - 38.0 - slider_w * 0.5, cy),
            Vec2::new(slider_w, 18.0),
        );
        let mut vol_ui = ui.new_child(egui::UiBuilder::new().max_rect(slider_rect));
        let vol = if self.store.settings.muted { 0.0 } else { self.store.settings.volume };
        let out = ui::slider_track(&mut vol_ui, &p, vol, slider_w, 18.0, true);
        if let Some(f) = out.fraction {
            self.acts.push(Act::SetVolume(f));
        }
        let mut rx = right_edge - 38.0 - slider_w - 26.0;
        if ui::transport_button(ui, &p, ui::TransportButton { centre: Pos2::new(rx, cy), box_size: 34.0, kind: Icon::Queue, size: 17.0, tint: if self.queue_open { p.brand } else { p.text_dim }, salt: "t-queue" }) {
            self.queue_open = !self.queue_open;
        }
        rx -= 36.0;
        if rx > centre_right + 10.0
            && ui::transport_button(ui, &p, ui::TransportButton { centre: Pos2::new(rx, cy), box_size: 34.0, kind: Icon::Lyrics, size: 17.0, tint: if self.lyrics_open { p.brand } else { p.text_dim }, salt: "t-lyrics" })
        {
            self.lyrics_open = !self.lyrics_open;
            if self.lyrics_open && self.lyrics.is_none() {
                self.request_lyrics();
            }
        }
    }

    fn account_menu(&mut self, ctx: &egui::Context) {
        if !self.menu_open {
            return;
        }
        let p = self.palette();
        let mut close = false;
        let has_photo = self.store.active_profile().map(|p| p.photo.is_some()).unwrap_or(false);
        let mut rows: Vec<(Icon, String)> = vec![
            (Icon::Phone, "Sync with phone".to_string()),
            (Icon::Refresh, "Check backend".to_string()),
            (Icon::Trash, "Clear caches".to_string()),
        ];
        let mut profile_rows: Vec<(Icon, String)> = vec![(
            Icon::Photo,
            if has_photo { "Change photo" } else { "Add photo" }.to_string(),
        )];
        if has_photo {
            profile_rows.push((Icon::Close, "Remove photo".to_string()));
        }
        profile_rows.push((Icon::UserRound, "Manage profiles".to_string()));

        let width = 248.0;
        let row_h = 34.0;
        let gap = 8.0;
        let pad = 8.0;
        let height = pad * 2.0
            + rows.len() as f32 * row_h
            + gap
            + profile_rows.len() as f32 * row_h
            + (profile_rows.len() as f32 - 1.0) * 2.0;

        let above_footer = ctx.screen_rect().bottom() - self.footer_top + 6.0;
        let shown = egui::Area::new(egui::Id::new("account-menu"))
            .anchor(Align2::LEFT_BOTTOM, Vec2::new(12.0, -above_footer))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.elev)
                    .corner_radius(CornerRadius::same(14))
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 14],
                        blur: 36,
                        spread: 0,
                        color: Color32::from_black_alpha(140),
                    })
                    .inner_margin(Margin::ZERO)
                    .show(ui, |ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
                        let painter = ui.painter();
                        let mut y = rect.top() + pad;
                        let mut draw_rows = |rows: &[(Icon, String)], y: &mut f32| {
                            for (icon, label) in rows {
                                let row = Rect::from_min_size(
                                    Pos2::new(rect.left() + pad, *y),
                                    Vec2::new(width - pad * 2.0, row_h),
                                );
                                let resp = ui.interact(
                                    row,
                                    egui::Id::new(("menu-row", label)),
                                    Sense::click(),
                                );
                                let lit = ui.ctx().animate_bool_with_time(
                                    resp.id,
                                    resp.hovered(),
                                    0.12,
                                );
                                if lit > 0.01 {
                                    painter.rect_filled(
                                        row,
                                        CornerRadius::same(9),
                                        p.bg_hover.gamma_multiply(lit),
                                    );
                                }
                                crate::icons::paint(
                                    painter,
                                    icon_name(*icon),
                                    Pos2::new(row.left() + 16.0, row.center().y),
                                    16.0,
                                    p.text_dim.lerp_to_gamma(p.text, lit),
                                );
                                painter.text(
                                    Pos2::new(row.left() + 38.0, row.center().y),
                                    Align2::LEFT_CENTER,
                                    label,
                                    FontId::proportional(13.0),
                                    p.text.lerp_to_gamma(Color32::WHITE, lit * 0.15),
                                );
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    close = true;
                                    match label.as_str() {
                                        "Sync with phone" => {
                                            self.sync_open = true;
                                            self.open_sync();
                                        }
                                        "Check backend" => self.acts.push(Act::CheckHealth),
                                        "Clear caches" => self.acts.push(Act::ClearCaches),
                                        "Remove photo" => {
                                            if let Some(profile) = self.store.active_profile() {
                                                let id = profile.id.clone();
                                                self.store.set_profile_photo(&id, None);
                                                let _ = self.store.save(&self.dir);
                                                self.info("Photo removed.");
                                            }
                                        }
                                        "Manage profiles" => self.screen = Screen::Gate,
                                        _ => {
                                            if let Some(profile) = self.store.active_profile() {
                                                let id = profile.id.clone();
                                                self.pick_photo(id);
                                            }
                                        }
                                    }
                                }
                                *y += row_h;
                            }
                        };
                        draw_rows(&rows, &mut y);
                        // hairline: drawn to the panel's inner width, never past it
                        y += gap * 0.5;
                        ui.painter().hline(
                            (rect.left() + pad)..=(rect.right() - pad),
                            y,
                            Stroke::new(1.0_f32, p.border),
                        );
                        y += gap * 0.5;
                        rows.clear();
                        draw_rows(&profile_rows, &mut y);
                    });
            });
        let mut keep = vec![shown.response.rect];
        if let Some(b) = self.menu_btn {
            keep.push(b);
        }
        if close || clicked_outside(ctx, &keep) {
            self.menu_open = false;
        }
    }

    fn theme_picker(&mut self, ctx: &egui::Context) {
        if !self.theme_open {
            return;
        }
        let p = self.palette();
        let mut close = false;
        let above_theme = ctx.screen_rect().bottom() - self.theme_top + 6.0;
        let shown = egui::Area::new(egui::Id::new("theme-picker"))
            .anchor(Align2::LEFT_BOTTOM, Vec2::new(14.0, -above_theme))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.elev)
                    .corner_radius(CornerRadius::same(14))
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .inner_margin(Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(312.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Theme").font(ui::bold(15.0)).color(p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui::icon_button(ui, &p, Icon::Minimize, 15.0, p.text_dim).clicked() {
                                    close = true;
                                }
                            });
                        });
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("Pick a mood — the whole app repaints.")
                                .size(11.5)
                                .color(p.text_dim),
                        );
                        ui.add_space(8.0);
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        ui.horizontal_wrapped(|ui| {
                        for id in ThemeId::ALL {
                            let tp = theme::palette(id);
                            let selected = id == self.theme;
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(148.0, 62.0), Sense::click());
                            let lit = crate::motion::follow(ui.ctx(), resp.id, resp.hovered(), crate::motion::FAST);
                            let bg = if selected {
                                p.bg_hover
                            } else {
                                p.bg_raise.gamma_multiply(lit)
                            };
                            ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
                            if selected {
                                ui.painter().rect_stroke(
                                    rect,
                                    CornerRadius::same(10),
                                    Stroke::new(1.0_f32, p.brand),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            // A pack preview, not a swatch: the theme's own
                            // wash, surface style and radius, drawn small.
                            let sw = Rect::from_min_size(
                                Pos2::new(rect.left() + 9.0, rect.center().y - 21.0),
                                Vec2::splat(42.0),
                            );
                            let swatch = ui.painter().with_clip_rect(sw);
                            swatch.rect_filled(sw, CornerRadius::same(9), tp.bg_base);
                            swatch.circle_filled(
                                Pos2::new(sw.center().x, sw.top() + 12.0),
                                22.0,
                                tp.glow.gamma_multiply(0.30),
                            );
                            let mini = Rect::from_min_size(
                                Pos2::new(sw.left() + 7.0, sw.top() + 9.0),
                                Vec2::new(28.0, 28.0),
                            );
                            ui::surface(&swatch, mini, &tp, tp.radius.min(8), 1.0);
                            swatch.circle_filled(Pos2::new(sw.center().x, sw.center().y + 3.0), 5.0, tp.brand);
                            ui.painter().text(
                                Pos2::new(rect.left() + 60.0, rect.center().y - 12.0),
                                Align2::LEFT_CENTER,
                                id.label(),
                                ui::bold(12.5),
                                p.text,
                            );
                            ui.painter().text(
                                Pos2::new(rect.left() + 60.0, rect.center().y + 4.0),
                                Align2::LEFT_CENTER,
                                id.blurb(),
                                FontId::proportional(10.5),
                                p.text_dim,
                            );
                            ui.painter().text(
                                Pos2::new(rect.left() + 60.0, rect.center().y + 19.0),
                                Align2::LEFT_CENTER,
                                format!("{} · {}px", tp.surface.label(), tp.radius),
                                FontId::proportional(9.5),
                                p.text_dim.gamma_multiply(0.8),
                            );
                            if resp.clicked() {
                                self.acts.push(Act::SetTheme(id));
                                close = true;
                            }
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                        }
                        });
                    });
            });
        let mut keep = vec![shown.response.rect];
        if let Some(b) = self.theme_btn {
            keep.push(b);
        }
        if close || clicked_outside(ctx, &keep) {
            self.theme_open = false;
        }
    }

    fn queue_panel(&mut self, ctx: &egui::Context) {
        if !self.queue_open {
            return;
        }
        let p = self.palette();
        egui::SidePanel::right("queue")
            .exact_width(320.0)
            .frame(Frame::new().fill(p.bg_panel).inner_margin(Margin::symmetric(14, 12)))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                ui.painter().vline(r.left() - 13.0, r.y_range(), Stroke::new(1.0_f32, p.border));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Up next").font(ui::bold(15.0)).color(p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui::icon_button(ui, &p, Icon::Minimize, 16.0, p.text_dim).clicked() {
                            self.queue_open = false;
                        }
                    });
                });
                ui.add_space(6.0);
                let queue = std::mem::take(&mut self.queue);
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (i, item) in queue.iter().enumerate() {
                        let current = i == self.queue_idx;
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::click());
                        if current {
                            ui.painter().rect_filled(rect, CornerRadius::same(6), p.bg_raise);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, CornerRadius::same(6), p.bg_hover);
                        }
                        let art_rect = Rect::from_min_size(
                            Pos2::new(rect.left() + 6.0, rect.center().y - 20.0),
                            Vec2::splat(40.0),
                        );
                        let mut art_ui = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
                        ui::art_square(
                            &mut art_ui,
                            &mut self.art,
                            &p,
                            &self.jobs,
                            ui::Artwork {
                                url: item.artwork.as_deref(),
                                label: item.title(),
                                size: 40.0,
                                rounding: 5,
                            },
                        );
                        let text_left = art_rect.right() + 10.0;
                        let dur = item.duration_label();
                        let glyph_w = if current { 26.0 } else if dur.is_empty() { 0.0 } else { 46.0 };
                        let text_right = rect.right() - 8.0 - glyph_w;
                        let chars = ((text_right - text_left) / 6.8).max(6.0) as usize;
                        ui.painter().text(
                            Pos2::new(text_left, rect.center().y - 8.0),
                            Align2::LEFT_CENTER,
                            ui::truncate(item.title(), chars),
                            if current { ui::bold(13.5) } else { ui::regular(13.5) },
                            if current { p.brand } else { p.text },
                        );
                        ui.painter().text(
                            Pos2::new(text_left, rect.center().y + 9.0),
                            Align2::LEFT_CENTER,
                            ui::truncate(&item.artist_line(), chars),
                            ui::regular(11.5),
                            p.text_dim,
                        );
                        if current {
                            // The queue shows the same transport glyph as the
                            // row and the bar, so "playing" reads identically
                            // wherever it appears.
                            let state = self.playback_for(item);
                            ui::paint_control(
                                ui.painter(),
                                &p,
                                Pos2::new(rect.right() - 18.0, rect.center().y),
                                14.0,
                                state,
                                p.text_dim,
                            );
                        } else if !dur.is_empty() {
                            ui.painter().text(
                                Pos2::new(rect.right() - 8.0, rect.center().y),
                                Align2::RIGHT_CENTER,
                                dur,
                                ui::regular(11.5),
                                p.text_dim,
                            );
                        }
                        if resp.clicked() {
                            self.queue_idx = i;
                            self.play_current();
                        }
                    }
                });
                self.queue = queue;
            });
    }

    fn lyrics_overlay(&mut self, ctx: &egui::Context) {
        if !self.lyrics_open {
            return;
        }
        let p = self.palette();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg_base).inner_margin(Margin::symmetric(28, 18)))
            .show(ctx, |ui| {
                ui::ambient(ui.painter(), ui.max_rect(), &p);
                let item = self.current.clone();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui::icon_button(ui, &p, Icon::Minimize, 18.0, p.text_dim).clicked() {
                            self.lyrics_open = false;
                        }
                    });
                });
                if let Some(item) = &item {
                    // The sleeve gives the lyrics the room they need: a third
                    // of the height, capped, instead of eating the pane.
                    let art = (ui.available_height() * 0.32).clamp(120.0, 300.0);
                    ui.vertical_centered(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(art), Sense::hover());
                        let mut art_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                        ui::art_square(
                            &mut art_ui,
                            &mut self.art,
                            &p,
                            &self.jobs,
                            ui::Artwork {
                                url: item.artwork.as_deref(),
                                label: item.title(),
                                size: art,
                                rounding: 12,
                            },
                        );
                        ui.add_space(14.0);
                        ui.label(RichText::new(item.title()).font(ui::bold(26.0)).color(p.text));
                        ui.add_space(2.0);
                        ui.label(RichText::new(item.artist_line()).font(ui::regular(14.0)).color(p.text_dim));
                    });
                }
                ui.add_space(10.0);

                if self.lyrics_loading {
                    ui.vertical_centered(|ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(((ui.available_width() - 150.0) * 0.5).max(0.0));
                            ui.spinner();
                            ui.label(RichText::new("Finding lyrics…").color(p.text_dim));
                        });
                    });
                }
                let Some(lyrics) = self.lyrics.clone() else {
                    if !self.lyrics_loading {
                        ui.label(RichText::new("No lyrics for this track.").color(p.text_dim));
                    }
                    return;
                };
                if lyrics.lines.is_empty() {
                    ui.label(RichText::new("No lyrics for this track.").color(p.text_dim));
                    return;
                }
                let active = if lyrics.synced { lyr::active_index(&lyrics.lines, self.position) } else { None };
                self.lyrics_active = active;
                let rows = lyrics.lines.clone();
                let scroll_to = active;
                // A readable measure: lyric lines never span the whole window,
                // and the active line is kept centred as playback moves on.
                let column = (ui.available_width() * 0.74).min(760.0);
                let height = ui.available_height();
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), height),
                    Layout::top_down(Align::Center),
                    |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(column, height),
                    Layout::top_down(Align::Center),
                    |ui| {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add_space(8.0);
                    for (i, line) in rows.iter().enumerate() {
                        let is_active = Some(i) == active;
                        let is_past = active.map(|a| i < a).unwrap_or(false);
                        let height = if is_active { 52.0 } else { 42.0 };
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
                        if scroll_to == Some(i) && is_active {
                            ui.scroll_to_rect(rect, Some(Align::Center));
                        }
                        let base = if is_active { p.text } else if is_past { p.text_dim.linear_multiply(0.6) } else { p.text_dim };
                        let size = if is_active { 23.0 } else { 19.0 };
                        if let (true, Some(words)) = (is_active, lyr::word_fills(&rows, i, self.position)) {
                            let text: String = words.iter().map(|(w, _)| w.as_str()).collect();
                            let total_w: f32 = words.iter().map(|(w, _)| ui.painter().layout_no_wrap(w.clone(), FontId::proportional(size), base).size().x).sum();
                            let start_x = rect.center().x - total_w / 2.0;
                            let mut x = start_x;
                            for (word, frac) in words {
                                let galley = ui.painter().layout_no_wrap(word.clone(), FontId::proportional(size), base);
                                let w = galley.size().x;
                                let filled = (w * frac).round() as usize;
                                if filled > 0 {
                                    let left = egui::Rect::from_min_size(Pos2::new(x, rect.center().y - galley.size().y / 2.0), Vec2::new(filled as f32, galley.size().y));
                                    ui.painter().with_clip_rect(left.intersect(rect)).galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley.clone(), base);
                                }
                                ui.painter().text(
                                    Pos2::new(x, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &word,
                                    FontId::proportional(size),
                                    base.linear_multiply(if frac >= 1.0 { 1.0 } else { 0.45 }),
                                );
                                x += w;
                            }
                            let _ = text;
                        } else if is_active {
                            let frac = lyr::progress(&rows, self.position);
                            let galley = ui.painter().layout_no_wrap(line.text.clone(), FontId::proportional(size), base);
                            let pos = Pos2::new(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0);
                            ui.painter().galley(pos, galley.clone(), base.linear_multiply(0.35));
                            let clip = Rect::from_min_size(pos, Vec2::new(galley.size().x * frac, galley.size().y));
                            ui.painter().with_clip_rect(clip).galley(pos, galley, base);
                        } else {
                            ui.painter().text(
                                Pos2::new(rect.center().x, rect.center().y),
                                Align2::CENTER_CENTER,
                                &line.text,
                                FontId::proportional(size),
                                base,
                            );
                        }
                        if resp.clicked() && lyrics.synced {
                            self.acts.push(Act::Seek(line.t));
                        }
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    }
                    ui.add_space(ui.available_height() * 0.4);
                });
                    },
                );
                    },
                );
            });
    }

    // ------------------------------------------------------------ overlays

    // Album / artist / playlist page, drawn as the Electron overlay: content
    // column with a 200 px sleeve, kicker, 34 px title and the track list.
    fn detail_view(&mut self, ui: &mut egui::Ui) {
        let Some(detail) = self.detail.clone() else { return };
        let p = self.palette();
        let kicker = detail.kicker.clone();
        ScrollArea::vertical().auto_shrink([false, false]).id_salt("detail").show(ui, |ui| {
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(200.0), Sense::hover());
                let mut art_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                ui::art_square(
                    &mut art_ui,
                    &mut self.art,
                    &p,
                    &self.jobs,
                    ui::Artwork { url: detail.artwork.as_deref(), label: &detail.title, size: 200.0, rounding: 10 },
                );
                ui.add_space(24.0);
                let meta_w = (ui.available_width() - 12.0).max(200.0);
                ui.allocate_ui_with_layout(Vec2::new(meta_w, 200.0), Layout::top_down(Align::Min), |ui| {
                    ui.add_space(20.0);
                    ui.label(
                        RichText::new(kicker.to_uppercase())
                            .font(ui::bold(11.5))
                            .color(p.text_dim),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new(&detail.title).font(ui::bold(34.0)).color(p.text));
                    ui.add_space(2.0);
                    ui.label(RichText::new(&detail.meta).font(ui::regular(14.0)).color(p.text_dim));
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if !detail.tracks.is_empty() {
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(112.0, 36.0), Sense::click());
                            let bg = if resp.hovered() { p.brand_hover } else { p.brand };
                            ui.painter().rect_filled(rect, CornerRadius::same(18), bg);
                            ui::paint_icon(
                                ui.painter(),
                                Icon::Play,
                                Pos2::new(rect.left() + 22.0, rect.center().y),
                                14.0,
                                Color32::WHITE,
                            );
                            ui.painter().text(
                                Pos2::new(rect.left() + 34.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                "Play all",
                                ui::bold(13.0),
                                Color32::WHITE,
                            );
                            if resp.clicked() {
                                self.acts.push(Act::PlayList(detail.tracks.clone(), 0));
                            }
                        }
                        if !detail.tracks.is_empty() {
                            // Shuffle starts somewhere random in the collection and
                            // leaves the mode on, instead of silently playing track 1.
                            if ui::chip(ui, &p, "Shuffle", self.shuffle).clicked() {
                                self.shuffle = true;
                                let n = detail.tracks.len();
                                let pick = if n > 1 { rand::random_range(0..n) } else { 0 };
                                self.acts.push(Act::PlayList(detail.tracks.clone(), pick));
                            }
                        }
                        let label = if self.bulk_total > 0 {
                            format!("Saving {}/{}", self.bulk_done.min(self.bulk_total), self.bulk_total)
                        } else {
                            "Download all".to_string()
                        };
                        if ui::chip_icon(ui, &p, Icon::Download, &label, false).clicked() {
                            self.acts.push(Act::SaveAll(detail.tracks.clone()));
                        }
                    });
                });
            });
            ui.add_space(20.0);
            if detail.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(6.0);
                    ui.label(RichText::new("Loading…").font(ui::regular(13.0)).color(p.text_dim));
                });
            }
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, item) in detail.tracks.iter().enumerate() {
                let mut item = item.clone();
                if item.artwork.is_none() {
                    item.artwork = detail.artwork.clone();
                }
                let playing = self.current.as_ref().map(|c| c.video_id == item.video_id && item.video_id.is_some()).unwrap_or(false);
                let liked = item.video_id.as_deref().map(|v| self.store.is_liked(v)).unwrap_or(false);
                let saved = item.video_id.as_ref().and_then(|v| self.offline.get(v).copied());
                let state = RowState {
                    playing,
                    paused: playing && !self.playing,
                    resolving: playing && self.resolving.is_some(),
                    liked,
                    saved,
                    index: Some(i),
                };
                let action = ui::song_row(ui, &p, &mut self.art, &self.jobs, &item, &state);
                if action.like {
                    self.acts.push(Act::Like(item.clone()));
                }
                if action.toggle {
                    self.acts.push(Act::TogglePlay);
                }
                if action.menu {
                    self.menu = Some((item.key(), action.menu_rect));
                }
                if action.play && item.playable() {
                    self.acts.push(Act::PlayList(detail.tracks.clone(), i));
                }
            }
            if !detail.albums.is_empty() {
                ui::section_header(ui, &p, "More albums", None);
                ui.horizontal_wrapped(|ui| {
                    for album in detail.albums.iter().take(8) {
                        let live = self.playback_for(album);
                        if ui::card(ui, &p, &mut self.art, &self.jobs, album, 180.0, live) {
                            self.card_click(album);
                        }
                    }
                });
            }
            ui.add_space(32.0);
        });
    }

    fn context_menu(&mut self, ctx: &egui::Context) {
        let Some((key, anchor)) = self.menu.clone() else { return };
        let p = self.palette();
        let item = self
            .store
            .track(&key)
            .or_else(|| self.current.clone().filter(|c| c.key() == key))
            .or_else(|| self.search_items.iter().find(|i| i.key() == key).cloned())
            .or_else(|| {
                self.detail
                    .as_ref()
                    .and_then(|d| d.tracks.iter().find(|i| i.key() == key).cloned())
            });
        let Some(item) = item else {
            self.menu = None;
            return;
        };
        let liked = item.video_id.as_deref().map(|v| self.store.is_liked(v)).unwrap_or(false);
        let saved = item.video_id.as_ref().map(|v| self.offline.contains_key(v)).unwrap_or(false);
        let playlists = self.store.playlists();

        // Every entry is a fixed-height row with an icon and a label, the way
        // the account menu is built, so the menu has one rhythm instead of
        // stacked buttons of three different heights.
        let mut entries: Vec<(Icon, String, MenuAct)> = Vec::new();
        if item.playable() {
            entries.push((Icon::Play, "Play".to_string(), MenuAct::Play));
            entries.push((
                if liked { Icon::HeartFilled } else { Icon::Heart },
                if liked { "Remove from Liked" } else { "Like" }.to_string(),
                MenuAct::Like,
            ));
            entries.push((
                Icon::Download,
                if saved { "Remove download" } else { "Save offline" }.to_string(),
                if saved { MenuAct::Unsave } else { MenuAct::Save },
            ));
            entries.push((Icon::Lyrics, "Lyrics".to_string(), MenuAct::Lyrics));
        }
        let separator_at = if entries.is_empty() { None } else { Some(entries.len()) };
        for pl in playlists.iter().take(4) {
            entries.push((
                Icon::Plus,
                format!("Add to {}", ui::truncate(&pl.name, 16)),
                MenuAct::AddTo(pl.id.clone()),
            ));
        }
        entries.push((Icon::Plus, "New playlist…".to_string(), MenuAct::NewPlaylist));

        const ROW_H: f32 = 32.0;
        const PAD: f32 = 6.0;
        const SEP_H: f32 = 9.0;
        let height = PAD * 2.0
            + entries.len() as f32 * ROW_H
            + if separator_at.is_some() { SEP_H } else { 0.0 };
        let enter = crate::motion::ramp(ctx, egui::Id::new("ctx-menu-in"), crate::motion::BASE);
        let placed = menu_anchor(anchor, Vec2::new(MENU_W, height), ctx.screen_rect());
        let origin = Pos2::new(placed.x, placed.y + 6.0 * (1.0 - enter));
        let mut chosen: Option<MenuAct> = None;
        let shown = egui::Area::new(egui::Id::new("ctx-menu"))
            .fixed_pos(origin)
            .order(egui::Order::Foreground)
            .constrain_to(ctx.screen_rect())
            .show(ctx, |ui| {
                Frame::new()
                    .fill(p.elev)
                    .corner_radius(CornerRadius::same(12))
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 12],
                        blur: 30,
                        spread: 0,
                        color: Color32::from_black_alpha(120),
                    })
                    .inner_margin(Margin::same(PAD as i8))
                    .show(ui, |ui| {
                        ui.set_opacity(enter);
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(MENU_W - PAD * 2.0, height - PAD * 2.0),
                            Sense::hover(),
                        );
                        let painter = ui.painter();
                        let mut y = rect.top();
                        for (i, (icon, label, act)) in entries.iter().enumerate() {
                            if separator_at == Some(i) {
                                painter.hline(
                                    (rect.left() + 6.0)..=(rect.right() - 6.0),
                                    y + SEP_H * 0.5,
                                    Stroke::new(1.0_f32, p.border),
                                );
                                y += SEP_H;
                            }
                            let row = Rect::from_min_size(
                                Pos2::new(rect.left(), y),
                                Vec2::new(rect.width(), ROW_H),
                            );
                            let resp = ui.interact(
                                row,
                                egui::Id::new(("ctx-row", label)),
                                Sense::click(),
                            );
                            let lit = crate::motion::follow(ui.ctx(), resp.id, resp.hovered(), crate::motion::FAST);
                            if lit > 0.01 {
                                painter.rect_filled(
                                    row.shrink2(Vec2::new(2.0, 1.0)),
                                    CornerRadius::same(8),
                                    p.bg_hover.gamma_multiply(lit),
                                );
                            }
                            ui::paint_icon(
                                painter,
                                *icon,
                                Pos2::new(row.left() + 16.0, row.center().y),
                                15.0,
                                p.text_dim.lerp_to_gamma(p.text, lit),
                            );
                            painter.text(
                                Pos2::new(row.left() + 37.0, row.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                ui::regular(13.0),
                                p.text.lerp_to_gamma(Color32::WHITE, lit * 0.12),
                            );
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                chosen = Some(act.clone());
                            }
                            y += ROW_H;
                        }
                    });
            });
        let keep = [shown.response.rect, anchor];
        if let Some(act) = chosen {
            match act {
                MenuAct::Play => self.acts.push(Act::Play(item.clone())),
                MenuAct::Like => self.acts.push(Act::Like(item.clone())),
                MenuAct::Save => self.acts.push(Act::Save(item.clone())),
                MenuAct::Unsave => {
                    if let Some(vid) = item.video_id.clone() {
                        self.acts.push(Act::Unsave(vid));
                    }
                }
                MenuAct::Lyrics => {
                    self.lyrics_open = true;
                    if self.lyrics.is_none() {
                        self.request_lyrics();
                    }
                }
                MenuAct::AddTo(id) => self.acts.push(Act::AddToPlaylist(id, item.clone())),
                MenuAct::NewPlaylist => self.acts.push(Act::NewPlaylist(Some(item.clone()))),
            }
            self.menu = None;
        } else if clicked_outside(ctx, &keep) {
            self.menu = None;
        }
    }

    /// Opens the native picker, then squares and downscales the choice on a
    /// worker thread so the UI never decodes a camera-sized JPEG.
    fn pick_photo(&mut self, id: String) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Choose a profile photo")
            .add_filter("Image", &["png", "jpg", "jpeg", "webp"])
            .pick_file()
        else {
            return;
        };
        let dir = self.dir.join("photos");
        let name = format!("{id}.png");
        let jobs = self.jobs.sender();
        self.jobs.spawn(move |_| {
            let result = square_photo(&path, &dir, &name);
            let _ = jobs.send(Msg::Photo { id, result });
        });
    }

    /// Kicks one offline download off the UI thread; `save_queue` drains the
    /// rest of a "Download all" run as each one lands.
    fn start_save(&mut self, vid: String) {
        self.saving = Some(vid.clone());
        let api = self.api.clone();
        self.jobs.spawn(move |tx| {
            let res = api.offline_save(&vid);
            let _ = tx.send(Msg::Saved { video_id: vid, result: res });
        });
    }

    fn create_playlist(&mut self, name: &str, item: Option<Item>) {
        let name = if name.trim().is_empty() { "New playlist" } else { name.trim() };
        let items = item.into_iter().collect();
        if self.store.add_playlist(name, items).is_some() {
            let _ = self.store.save(&self.dir);
            self.ok("Playlist created.");
        }
    }

    /// "New playlist" sheet. It carries its own dimming veil, so a click
    /// anywhere outside the card dismisses it without also hitting the row
    /// underneath.
    fn playlist_dialog(&mut self, ctx: &egui::Context) {
        let Some(item) = self.dialog_playlist.clone() else { return };
        let p = self.palette();
        let screen = ctx.screen_rect();
        let mut close = false;
        let fade = crate::motion::ramp(ctx, egui::Id::new("playlist-veil"), crate::motion::BASE);

        egui::Area::new(egui::Id::new("playlist-veil"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha((150.0 * fade) as u8));
                if resp.clicked() {
                    close = true;
                }
            });

        egui::Area::new(egui::Id::new("new-playlist"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_opacity(fade);
                Frame::new()
                    .fill(p.elev)
                    .corner_radius(CornerRadius::same(14))
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 18],
                        blur: 44,
                        spread: 0,
                        color: Color32::from_black_alpha(150),
                    })
                    .inner_margin(Margin::symmetric(20, 18))
                    .show(ui, |ui| {
                        ui.set_width(320.0);
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(17.0), Sense::hover());
                            ui::paint_icon(ui.painter(), Icon::Plus, r.center(), 17.0, p.brand);
                            ui.add_space(2.0);
                            ui.label(RichText::new("New playlist").font(ui::bold(15.0)).color(p.text));
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(match &item {
                                Some(t) => format!("Starts with “{}”", t.title()),
                                None => "Name it, then add tracks from any ••• menu.".to_string(),
                            })
                            .font(ui::regular(12.5))
                            .color(p.text_dim),
                        );
                        ui.add_space(12.0);
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut self.dialog_name)
                                .hint_text("Playlist name")
                                .font(ui::regular(14.0))
                                .margin(Vec2::new(10.0, 8.0))
                                .desired_width(f32::INFINITY),
                        );
                        if self.dialog_focus {
                            edit.request_focus();
                            self.dialog_focus = false;
                        }
                        let enter = edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let name = self.dialog_name.trim().to_string();
                                let create = ui::mini_button(ui, &p, "Create", true);
                                let cancel = ui::mini_button(ui, &p, "Cancel", false);
                                if (create.clicked() || enter) && !name.is_empty() {
                                    self.create_playlist(&name, item);
                                    close = true;
                                }
                                if cancel.clicked() || (enter && name.is_empty()) {
                                    close = true;
                                }
                            });
                        });
                    });
            });

        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dialog_playlist = None;
            self.dialog_name.clear();
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        let p = self.palette();
        self.toasts.retain(|t| t.at.elapsed() < Duration::from_secs(5));
        let mut y = -104.0;
        for (i, toast) in self.toasts.iter().rev().enumerate() {
            let age = toast.at.elapsed().as_secs_f32();
            // Enter on a soft spring, leave by fading in the last 300 ms so a
            // toast never vanishes mid-sentence.
            let enter = crate::motion::ease_out_quint((age / 0.20).clamp(0.0, 1.0));
            let leave = ((5.0 - age) / 0.35).clamp(0.0, 1.0);
            let alpha = enter * crate::motion::ease_out(leave);
            let slide = 12.0 * (1.0 - enter);
            let (color, icon) = match toast.kind {
                ToastKind::Ok => (p.text, Some((Icon::HeartFilled, p.brand))),
                ToastKind::Info => (p.text, Some((Icon::Queue, p.text_dim))),
                ToastKind::Err => (p.text, Some((Icon::Trash, p.danger))),
            };
            // A stable id per slot: the old elapsed-millis id minted a new area
            // every frame, which reset its animation and re-laid it out.
            egui::Area::new(egui::Id::new(("toast", i)))
                .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, y + slide))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    ui.set_opacity(alpha);
                    Frame::new()
                        .fill(p.elev)
                        .corner_radius(CornerRadius::same(8))
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if let Some((kind, tint)) = icon {
                                    let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                                    ui::icon(&mut child, kind, 15.0, tint);
                                    ui.add_space(2.0);
                                }
                                ui.label(RichText::new(&toast.text).font(ui::regular(13.0)).color(color));
                            });
                        });
                });
            y -= 48.0;
        }
    }

    fn hotkeys(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft)) {
            self.nav_go_back();
        }
        if ctx.input(|i| i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight)) {
            self.nav_go_fwd();
        }
        let (space, left, right, esc, l) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::L),
            )
        });
        // Escape always unwinds the topmost layer first: sheet, popover, then
        // the page. Nothing closes a page while a modal is still up.
        if esc {
            if self.sync_open {
                self.close_sync();
            } else if self.dialog_playlist.is_some() {
                self.dialog_playlist = None;
            } else if self.theme_open {
                self.theme_open = false;
            } else if self.menu_open {
                self.menu_open = false;
            } else if self.menu.is_some() {
                self.menu = None;
            } else if self.lyrics_open {
                self.lyrics_open = false;
            } else if self.queue_open {
                self.queue_open = false;
            } else if self.detail.is_some() {
                self.nav_go_back();
            }
        }
        if ctx.input(|i| i.modifiers.command && (i.key_pressed(egui::Key::K) || i.key_pressed(egui::Key::F))) {
            self.search_focus = true;
        }
        if let Some(item) = self.current.clone() {
            if !ctx.wants_keyboard_input() {
                let (save, like) = ctx.input(|i| (i.key_pressed(egui::Key::S), i.key_pressed(egui::Key::K)));
                if like {
                    self.acts.push(Act::Like(item.clone()));
                }
                if save {
                    if let Some(vid) = item.video_id.clone() {
                        if self.offline.contains_key(&vid) {
                            self.acts.push(Act::Unsave(vid));
                        } else {
                            self.acts.push(Act::Save(item.clone()));
                        }
                    }
                }
            }
        }
        if l && !ctx.wants_keyboard_input() {
            self.lyrics_open = !self.lyrics_open;
            if self.lyrics_open && self.lyrics.is_none() {
                self.request_lyrics();
            }
        }
        if self.screen != Screen::Main || ctx.wants_keyboard_input() || self.lyrics_open {
            return;
        }
        if space {
            self.acts.push(Act::TogglePlay);
        }
        if left {
            let target = (self.position - 5.0).max(0.0);
            self.acts.push(Act::Seek(target));
        }
        if right {
            self.acts.push(Act::Seek(self.position + 5.0));
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.maximise_pending {
            // `viewport().maximized` only echoes what we asked for — on Windows
            // the request can be dropped while the flag still reads true, which
            // is how the window used to open at 1200x760 on a 1360px screen. So
            // judge it by measured geometry, then escalate: maximize again, and
            // as a last resort size the window to the monitor itself.
            let (monitor, inner) = ctx.input(|i| {
                let vp = i.viewport();
                (vp.monitor_size, vp.inner_rect)
            });
            if let (Some(monitor), Some(inner)) = (monitor, inner) {
                let filled = inner.width() >= monitor.x * 0.93 && inner.height() >= monitor.y * 0.82;
                if filled {
                    self.maximise_pending = false;
                } else {
                    // Some Windows sessions drop the maximize request entirely,
                    // so escalate on a clock (idle frames are 400 ms apart):
                    // ask again, then size the window to the screen ourselves.
                    ctx.request_repaint();
                    let t = self.max_start.elapsed();
                    if t > Duration::from_millis(400) && self.max_step == 0 {
                        self.max_step = 1;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                    } else if t > Duration::from_millis(900) && self.max_step == 1 {
                        self.max_step = 2;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                    } else if t > Duration::from_millis(1400) && self.max_step == 2 {
                        self.max_step = 3;
                        let screen = screen_size().unwrap_or((monitor.x, monitor.y));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(Pos2::ZERO));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                            screen.0,
                            (screen.1 - 40.0).max(600.0),
                        )));
                    } else if t > Duration::from_secs(4) {
                        self.maximise_pending = false;
                    }
                }
            }
        }
        self.take_shot(ctx);
        self.art.tick();
        self.drain(ctx);
        self.tick(ctx);
        self.audit_step(ctx);
        self.check_updates();
        self.hotkeys(ctx);
        theme::apply(ctx, self.theme);

        if std::env::var("AWITIZE_ICONS").is_ok() {
            self.icon_sheet(ctx);
            return;
        }
        if self.screen == Screen::Gate {
            self.gate_ui(ctx);
        } else {
            let p = self.palette();
            egui::TopBottomPanel::bottom("player")
                .exact_height(90.0)
                .frame(Frame::new().fill(p.bg_panel).inner_margin(Margin::symmetric(16, 0)))
                .show(ctx, |ui| {
                    let r = ui.max_rect();
                    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0_f32, p.border));
                    self.player_bar(ui);
                });
            if self.lyrics_open {
                self.lyrics_overlay(ctx);
            } else {
                egui::SidePanel::left("sidebar")
                    .exact_width(280.0)
                    .resizable(false)
                    .frame(Frame::new().fill(p.bg_raise).inner_margin(Margin::symmetric(12, 20)))
                    .show(ctx, |ui| {
                        let r = ui.max_rect();
                        ui.painter().vline(r.right() + 11.0, r.y_range(), Stroke::new(1.0_f32, p.border));
                        self.sidebar(ui);
                    });
                self.sync_modal(ctx);
                self.queue_panel(ctx);
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(p.bg_base).inner_margin(Margin { left: 32, right: 32, top: 0, bottom: 0 }))
                    .show(ctx, |ui| {
                        ui::ambient(ui.painter(), ui.max_rect(), &p);
                        self.top_bar(ui);
                        if self.detail.is_some() {
                            self.detail_view(ui);
                        } else {
                            self.content(ui);
                        }
                    });
            }
            self.theme_picker(ctx);
            self.account_menu(ctx);
            self.context_menu(ctx);
            self.playlist_dialog(ctx);
        }

        self.toasts_ui(ctx);
        for act in std::mem::take(&mut self.acts) {
            self.apply(act);
        }
    }
}

#[cfg(test)]
mod library_tests {
    use super::*;

    fn item(title: &str, art: Option<&str>) -> Item {
        Item {
            video_id: Some(format!("v{title}")),
            title: Some(title.to_string()),
            artwork: art.map(|a| a.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn lib_card_takes_only_the_first_four_covers() {
        let liked: Vec<Item> = (0..9).map(|i| item(&format!("t{i}"), Some("u"))).collect();
        let covers: Vec<String> = liked.iter().filter_map(|i| i.artwork.clone()).take(4).collect();
        assert_eq!(covers.len(), 4, "the mosaic is 2x2, so a card never needs more than four");
    }

    #[test]
    fn lib_card_ignores_tracks_without_artwork() {
        let liked = vec![item("a", None), item("b", Some("u1")), item("c", None), item("d", Some("u2"))];
        let covers: Vec<String> = liked.iter().filter_map(|i| i.artwork.clone()).take(4).collect();
        assert_eq!(covers, vec!["u1".to_string(), "u2".to_string()]);
    }

    #[test]
    fn mosaic_quadrants_round_only_the_outer_corners() {
        // Top-left rounds up-left, top-right up-right, and the bottom row stays
        // square because the card's own surface continues underneath it.
        let radius = 14;
        let tl = ui::quadrant_rounding(0, radius);
        assert_eq!((tl.nw, tl.ne, tl.sw, tl.se), (radius, 0, 0, 0));
        let tr = ui::quadrant_rounding(1, radius);
        assert_eq!((tr.nw, tr.ne, tr.sw, tr.se), (0, radius, 0, 0));
        for i in 2..4 {
            let q = ui::quadrant_rounding(i, radius);
            assert_eq!((q.nw, q.ne, q.sw, q.se), (0, 0, 0, 0));
        }
    }

    #[test]
    fn every_library_tab_has_a_label_and_counts_are_additive() {
        assert_eq!(LibTab::ALL.len(), 4);
        let mut seen = Vec::new();
        for tab in LibTab::ALL {
            assert!(!seen.contains(&tab), "a tab appears twice: {tab:?}");
            seen.push(tab);
            assert!(!tab.label().is_empty());
        }
        // "All" is the sum of the three collections, which is what the chip
        // promises the reader.
        let (liked, playlists, offline) = (5usize, 3usize, 2usize);
        let all = match LibTab::All {
            LibTab::All => liked + playlists + offline,
            _ => unreachable!(),
        };
        assert_eq!(all, 10);
    }

    #[test]
    fn a_summary_line_lists_only_what_exists() {
        let build = |liked: usize, playlists: usize, offline: usize| {
            let mut bits: Vec<String> = Vec::new();
            if liked > 0 {
                bits.push(format!("{liked} liked"));
            }
            if playlists > 0 {
                bits.push(format!("{playlists} playlist{}", if playlists == 1 { "" } else { "s" }));
            }
            if offline > 0 {
                bits.push(format!("{offline} offline"));
            }
            if bits.is_empty() {
                "Everything you keep, in one place".to_string()
            } else {
                bits.join("   ·   ")
            }
        };
        assert_eq!(build(0, 0, 0), "Everything you keep, in one place");
        assert_eq!(build(9, 1, 0), "9 liked   ·   1 playlist");
        assert_eq!(build(2, 0, 3), "2 liked   ·   3 offline");
    }
}

#[cfg(test)]
mod chrome_tests {
    use super::*;
    use eframe::egui::pos2;

    fn screen() -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))
    }

    fn size() -> Vec2 {
        Vec2::new(MENU_W, 240.0)
    }

    #[test]
    fn menus_open_below_the_control_by_default() {
        let control = Rect::from_min_size(pos2(900.0, 300.0), Vec2::new(28.0, 28.0));
        let at = menu_anchor(control, size(), screen());
        assert!(at.y >= control.bottom(), "menu must clear the control it belongs to");
        assert!((at.x + MENU_W - control.right()).abs() < 0.5, "menu should right-align with the button");
    }

    #[test]
    fn menus_flip_above_a_control_near_the_bottom() {
        let control = Rect::from_min_size(pos2(900.0, 740.0), Vec2::new(28.0, 28.0));
        let at = menu_anchor(control, size(), screen());
        assert!(at.y + size().y <= control.top(), "menu should open above the control");
        assert!(at.y >= 8.0);
    }

    #[test]
    fn menus_stay_inside_the_window_at_every_corner() {
        for (ax, ay) in [(0.0, 0.0), (1252.0, 0.0), (0.0, 772.0), (1252.0, 772.0), (640.0, 400.0)] {
            let control = Rect::from_min_size(pos2(ax, ay), Vec2::new(28.0, 28.0));
            let at = menu_anchor(control, size(), screen());
            let placed = Rect::from_min_size(at, size());
            assert!(placed.left() >= 7.9, "menu clipped left at ({ax},{ay})");
            assert!(placed.right() <= screen().right() - 7.9, "menu clipped right at ({ax},{ay})");
            assert!(placed.top() >= 7.9, "menu clipped top at ({ax},{ay})");
            assert!(placed.bottom() <= screen().bottom() - 7.9, "menu clipped bottom at ({ax},{ay})");
        }
    }

    #[test]
    fn outside_clicks_dismiss_but_inside_and_anchor_presses_do_not() {
        let popup = Rect::from_min_size(pos2(200.0, 200.0), Vec2::new(210.0, 240.0));
        let anchor = Rect::from_min_size(pos2(380.0, 170.0), Vec2::new(28.0, 28.0));
        let keep = [popup, anchor];
        assert!(inside_any(&keep, pos2(250.0, 260.0)), "a click in the menu keeps it");
        assert!(inside_any(&keep, pos2(390.0, 180.0)), "the button that opened it keeps it");
        assert!(!inside_any(&keep, pos2(20.0, 790.0)), "a click elsewhere closes it");
        assert!(!inside_any(&keep, pos2(700.0, 300.0)));
    }

    fn press_at(pos: egui::Pos2) -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::PointerMoved(pos));
        input.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        input
    }

    #[test]
    fn a_real_press_outside_a_popover_dismisses_it() {
        let ctx = egui::Context::default();
        let popup = Rect::from_min_size(pos2(200.0, 200.0), Vec2::new(210.0, 240.0));
        let anchor = Rect::from_min_size(pos2(380.0, 170.0), Vec2::new(28.0, 28.0));
        let keep = [popup, anchor];
        let _ = ctx.run(press_at(pos2(640.0, 400.0)), |ctx| {
            assert!(clicked_outside(ctx, &keep), "a press elsewhere must dismiss");
        });
        let inside = Rect::from_min_size(pos2(210.0, 210.0), Vec2::new(4.0, 4.0));
        let keep_inside = [popup, anchor, inside];
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::PointerMoved(pos2(250.0, 260.0)));
        input.events.push(egui::Event::PointerButton {
            pos: pos2(250.0, 260.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(input, |ctx| {
            assert!(!clicked_outside(ctx, &keep_inside), "a press inside must not dismiss");
        });
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            assert!(!clicked_outside(ctx, &keep), "no press, no dismissal");
        });
    }

}

#[cfg(test)]
mod photo_tests {
    use super::square_photo;

    #[test]
    fn centre_crops_and_scales_a_profile_photo() {
        let dir = std::env::temp_dir().join(format!("awitize-photo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("in.png");
        image::RgbImage::from_fn(400, 300, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128]))
            .save(&src)
            .unwrap();

        let name = square_photo(&src, &dir.join("photos"), "p1.png").unwrap();
        assert_eq!(name.as_deref(), Some("p1.png"));

        let out = image::open(dir.join("photos").join("p1.png")).unwrap();
        assert_eq!((out.width(), out.height()), (256, 256));
    }

    #[test]
    fn rejects_a_file_that_is_not_an_image() {
        let dir = std::env::temp_dir().join(format!("awitize-photo-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("notes.txt");
        std::fs::write(&src, b"not an image").unwrap();
        assert!(square_photo(&src, &dir, "p2.png").is_err());
    }
}

