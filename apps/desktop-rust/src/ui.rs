// Drawing primitives for the native shell: vector icons, artwork thumbnails,
// progress/volume bars, chips and list rows. Everything is painted from the
// active palette, so theme swaps repaint every widget.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, TextureHandle,
    FontFamily, RichText, TextureOptions, Ui, Vec2,
};

use crate::jobs::{Jobs, Msg};
use crate::model::Item;
use crate::theme::Palette;

pub const RADIUS: u8 = 8;

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

// ---------------------------------------------------------------- artwork

/// Artwork never needs more than the largest place it is drawn (lyrics focus,
/// ~380 px), so textures are capped and the cache is a bounded LRU: browsing
/// shelves used to keep every cover ever seen resident as a full-size RGBA
/// texture, which is what made the app's working set climb without limit.
const ART_PX: u32 = 224;
const ART_CACHE: usize = 24;

pub fn http() -> &'static reqwest::blocking::Client {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("http client")
    })
}

#[derive(Default)]
pub struct Art {
    textures: HashMap<String, Option<TextureHandle>>,
    pending: HashSet<String>,
    used: HashMap<String, u64>,
    frame: u64,
    bytes: usize,
}

impl Art {
    pub fn texture(&mut self, ctx: &egui::Context, jobs: &Jobs, url: Option<&str>) -> Option<TextureHandle> {
        let url = url.filter(|u| !u.is_empty())?;
        self.used.insert(url.to_string(), self.frame);
        if let Some(hit) = self.textures.get(url) {
            return hit.clone();
        }
        // Cap downloads in flight: a grid of fifty covers otherwise decodes
        // fifty full-size images at once, which is what put the peak footprint
        // an order of magnitude above the covers actually kept on screen.
        if !self.pending.contains(url) && self.pending.len() < 4 {
            self.pending.insert(url.to_string());
            let url_owned = url.to_string();
            let ctx = ctx.clone();
            jobs.spawn(move |tx| {
                let bytes = http().get(&url_owned).send().ok().and_then(|r| r.bytes().ok()).map(|b| b.to_vec());
                if let Some(bytes) = bytes {
                    let ctx = ctx.clone();
                    ctx.request_repaint();
                    let _ = tx.send(Msg::Artwork { url: url_owned, bytes });
                }
            });
        }
        None
    }

    /// A cover straight off disk (profile photos), sharing the network covers'
    /// cache and eviction so a photo costs no extra bookkeeping.
    pub fn local(&mut self, ctx: &egui::Context, jobs: &Jobs, path: Option<&Path>) -> Option<TextureHandle> {
        let path = path.filter(|p| p.exists())?;
        let key = format!("file:{}", path.display());
        self.used.insert(key.clone(), self.frame);
        if let Some(hit) = self.textures.get(&key) {
            return hit.clone();
        }
        if !self.pending.contains(&key) {
            self.pending.insert(key.clone());
            let file = path.to_path_buf();
            let ctx = ctx.clone();
            jobs.spawn(move |tx| {
                if let Ok(bytes) = std::fs::read(&file) {
                    ctx.request_repaint();
                    let _ = tx.send(Msg::Artwork { url: key.clone(), bytes });
                }
            });
        }
        None
    }

    /// Drops every decoded cover; the next frame refetches what is on screen.
    pub fn clear(&mut self) {
        self.textures.clear();
        self.used.clear();
        self.pending.clear();
        self.bytes = 0;
    }

    /// Once a frame: ages the cache and frees the least recently drawn covers.
    pub fn tick(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if !self.frame.is_multiple_of(120) || self.textures.len() <= ART_CACHE {
            return;
        }
        self.evict();
    }

    fn evict(&mut self) {
        if self.textures.len() <= ART_CACHE {
            return;
        }
        let mut order: Vec<(String, u64)> = self.used.iter().map(|(k, v)| (k.clone(), *v)).collect();
        order.sort_by_key(|(_, stamp)| *stamp);
        let excess = self.textures.len() - ART_CACHE;
        for (url, _) in order.into_iter().take(excess) {
            if let Some(Some(tex)) = self.textures.remove(&url) {
                let [w, h] = tex.size();
                self.bytes = self.bytes.saturating_sub(w * h * 4);
            }
            self.used.remove(&url);
        }
    }

    /// `(cached covers, megabytes of RGBA they hold)` — reported by the diag trace.
    pub fn stats(&self) -> (usize, f64) {
        (self.textures.len(), self.bytes as f64 / (1024.0 * 1024.0))
    }

    pub fn insert(&mut self, ctx: &egui::Context, url: &str, bytes: &[u8]) {
        self.pending.remove(url);
        let tex = image::load_from_memory(bytes).ok().map(|img| {
            let img = if img.width().max(img.height()) > ART_PX {
                img.thumbnail(ART_PX, ART_PX)
            } else {
                img
            };
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            self.bytes = self.bytes.saturating_add(size[0] * size[1] * 4);
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
            ctx.load_texture(url, image, TextureOptions::LINEAR)
        });
        self.textures.insert(url.to_string(), tex);
        if self.textures.len() > ART_CACHE {
            self.evict();
        }
    }
}

pub struct Artwork<'a> {
    pub url: Option<&'a str>,
    pub label: &'a str,
    pub size: f32,
    pub rounding: u8,
}

pub fn art_square(ui: &mut Ui, art: &mut Art, palette: &Palette, jobs: &Jobs, spec: Artwork) {
    let Artwork { url, label, size, rounding } = spec;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    // Lazy: nothing is fetched or decoded for a cover that is scrolled out of
    // view or clipped by a panel, so a long shelf only loads what you see.
    let visible = ui.is_rect_visible(rect) && rect.width() > 1.0;
    let tex = if visible { art.texture(ui.ctx(), jobs, url) } else { None };
    match tex {
        Some(tex) => {
            let appear = ui.ctx().animate_bool_with_time(
                egui::Id::new("cover-fade").with(ui.id()).with(label),
                true,
                0.22,
            );
            egui::Image::new(&tex)
                .corner_radius(CornerRadius::same(rounding))
                .tint(Color32::WHITE.gamma_multiply(appear))
                .paint_at(ui, rect);
            if appear < 1.0 {
                ui.ctx().request_repaint();
            }
        }
        None => {
            ui.painter().rect_filled(rect, CornerRadius::same(rounding), palette.art_bg);
            if visible && url.is_some() {
                // pending: a soft sweep stands in for the missing cover
                let t = ui.input(|i| i.time) as f32;
                let phase = (t * 0.9).fract();
                let sweep = rect.left() + rect.width() * (phase * 1.6 - 0.3);
                let band = Rect::from_min_max(
                    Pos2::new(sweep - rect.width() * 0.18, rect.top()),
                    Pos2::new(sweep + rect.width() * 0.18, rect.bottom()),
                );
                let clip = ui.painter().with_clip_rect(rect);
                clip.rect_filled(band, CornerRadius::same(rounding), palette.bg_hover.linear_multiply(0.55));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(90));
            } else if let Some(c) = label.chars().next() {
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    c.to_uppercase().to_string(),
                    FontId::proportional(size * 0.42),
                    palette.brand_hover.linear_multiply(0.8),
                );
            }
        }
    }
}

// ---------------------------------------------------------------- icons

/// Every glyph is the lucide drawing the Electron build used, so the Rust
/// window and the reference share one icon set rather than an imitation of it.
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Icon {
    ChevronRight,
    Close,
    Phone,
    Play,
    Pause,
    Prev,
    Next,
    Heart,
    HeartFilled,
    Download,
    Dots,
    Search,
    Shuffle,
    Repeat,
    Volume,
    VolumeMute,
    Lyrics,
    Queue,
    Back,
    Home,
    Compass,
    Library,
    Trash,
    Plus,
    Minimize,
    Maximize,
    Check,
    Alert,
    Loader,
    TrendUp,
    Sparkles,
    Palette,
    UserRound,
    CloudOff,
    Refresh,
    Notes,
    Clock,
    Photo,
    Pencil,
    Logo,
}

pub fn icon_name(icon: Icon) -> &'static str {
    icon.name()
}

impl Icon {
    fn name(self) -> &'static str {
        match self {
            Icon::ChevronRight => "chevron-right",
            Icon::Close => "x",
            Icon::Phone => "smartphone",
            Icon::Play => "play",
            Icon::Pause => "pause",
            Icon::Prev => "skip-back",
            Icon::Next => "skip-forward",
            Icon::Heart => "heart",
            Icon::HeartFilled => "heart-fill",
            Icon::Download => "download",
            Icon::Dots => "ellipsis",
            Icon::Search => "search",
            Icon::Shuffle => "shuffle",
            Icon::Repeat => "repeat",
            Icon::Volume => "volume-2",
            Icon::VolumeMute => "volume-x",
            Icon::Lyrics => "mic-vocal",
            Icon::Queue => "list-music",
            Icon::Back => "chevron-left",
            Icon::Home => "house",
            Icon::Compass => "compass",
            Icon::Library => "library-big",
            Icon::Trash => "trash",
            Icon::Plus => "plus",
            Icon::Minimize => "minimize-2",
            Icon::Maximize => "maximize-2",
            Icon::Check => "check",
            Icon::Alert => "triangle-alert",
            Icon::Loader => "loader-circle",
            Icon::TrendUp => "trending-up",
            Icon::Sparkles => "sparkles",
            Icon::Palette => "palette",
            Icon::UserRound => "circle-user-round",
            Icon::CloudOff => "cloud-off",
            Icon::Refresh => "refresh-cw",
            Icon::Notes => "eighth-note",
            Icon::Clock => "clock-3",
            Icon::Photo => "image-plus",
            Icon::Pencil => "pencil",
            Icon::Logo => "audio-lines",
        }
    }
}

pub fn paint_icon(painter: &egui::Painter, kind: Icon, centre: Pos2, size: f32, color: Color32) {
    crate::icons::paint(painter, kind.name(), centre, size, color);
}

pub fn icon(ui: &mut Ui, kind: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    paint_icon(ui.painter(), kind, rect.center(), size, color);
    resp
}

/// 32 px hit target with the glyph centred, matching `.aw-icon-btn`: the box is
/// always there and hover only brightens the glyph (no pill behind it).
pub fn icon_button(ui: &mut Ui, palette: &Palette, kind: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
    let tint = color.lerp_to_gamma(palette.text, t);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    paint_icon(ui.painter(), kind, rect.center(), size, tint);
    resp
}

pub fn chrome_button(ui: &mut Ui, palette: &Palette, kind: Icon, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    let hovered = resp.hovered() && enabled;
    let fill = if hovered { palette.bg_hover } else { palette.bg_raise };
    ui.painter().circle_filled(rect.center(), 17.0, fill);
    if hovered {
        ui.painter()
            .circle_stroke(rect.center(), 17.0, Stroke::new(1.0_f32, palette.border));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let tint = if enabled {
        if hovered {
            palette.text
        } else {
            palette.text_dim
        }
    } else {
        palette.border
    };
    paint_icon(ui.painter(), kind, rect.center(), 18.0, tint);
    resp
}

pub fn mini_button(ui: &mut Ui, palette: &Palette, label: &str, primary: bool) -> Response {
    let font = bold(13.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), palette.text);
    let size = Vec2::new(galley.size().x + 30.0, 36.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let (fill, stroke, text) = if primary {
        let fill = if resp.hovered() { palette.brand_hover } else { palette.brand };
        (fill, Stroke::NONE, Color32::WHITE)
    } else {
        let fill = if resp.hovered() { palette.bg_hover } else { Color32::TRANSPARENT };
        (fill, Stroke::new(1.0_f32, palette.border), palette.text)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    if stroke != Stroke::NONE {
        ui.painter().rect_stroke(rect, CornerRadius::same(8), stroke, egui::StrokeKind::Middle);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, font, text);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub struct TransportButton<'a> {
    pub centre: Pos2,
    pub box_size: f32,
    pub kind: Icon,
    pub size: f32,
    pub tint: Color32,
    pub salt: &'a str,
}

/// Circular icon hit target centred on an explicit point, so a row of buttons
/// shares one optical baseline regardless of each glyph's own size.
pub fn transport_button(ui: &mut Ui, palette: &Palette, spec: TransportButton<'_>) -> bool {
    let TransportButton { centre, box_size, kind, size, tint, salt } = spec;
    let rect = Rect::from_center_size(centre, Vec2::splat(box_size));
    let resp = ui.interact(rect, ui.id().with(salt), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let colour = tint.lerp_to_gamma(palette.text, t);
    paint_icon(ui.painter(), kind, rect.center(), size, colour);
    resp.clicked()
}

// ---------------------------------------------------------------- widgets

pub fn chip_icon(ui: &mut Ui, palette: &Palette, icon: Icon, text: &str, selected: bool) -> Response {
    let width = ui.painter().layout_no_wrap(text.to_string(), regular(13.0), palette.text).size().x + 58.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let lift = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
    let bg = if selected {
        palette.brand
    } else {
        palette.bg_raise.lerp_to_gamma(palette.bg_hover, lift)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(18), bg);
    if !selected {
        let stroke = if resp.hovered() { palette.brand } else { palette.border };
        ui.painter().rect_stroke(rect, CornerRadius::same(18), Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
    }
    let ink = if selected { Color32::WHITE } else { palette.text };
    paint_icon(ui.painter(), icon, Pos2::new(rect.left() + 22.0, rect.center().y), 14.0, ink);
    let galley = ui.painter().layout_no_wrap(text.to_string(), regular(13.0), ink);
    ui.painter().galley(
        Pos2::new(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn chip(ui: &mut Ui, palette: &Palette, text: &str, selected: bool) -> Response {
    let font = regular(13.0);
    let width = ui.painter().layout_no_wrap(text.to_string(), font.clone(), palette.text).size().x + 30.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let lift = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
    let bg = if selected {
        palette.brand
    } else {
        palette.bg_raise.lerp_to_gamma(palette.bg_hover, lift)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(18), bg);
    if !selected {
        let stroke = if resp.hovered() { palette.brand } else { palette.border };
        ui.painter().rect_stroke(rect, CornerRadius::same(18), Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
    }
    let ink = if selected { Color32::WHITE } else { palette.text };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, ink);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

// Search-result tabs in the Electron shell: 8px radius, white when active.
pub fn pill(ui: &mut Ui, palette: &Palette, text: &str, selected: bool) -> Response {
    let font = bold(13.5);
    let width = ui.painter().layout_no_wrap(text.to_string(), font.clone(), palette.text).size().x + 34.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let lift = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
    let (bg, fg, border) = if selected {
        (palette.brand, Color32::WHITE, palette.brand)
    } else {
        (
            palette.bg_raise.lerp_to_gamma(palette.bg_hover, lift),
            palette.text.lerp_to_gamma(Color32::WHITE, lift * 0.2),
            palette.border,
        )
    };
    ui.painter().rect_filled(rect, CornerRadius::same(9), bg);
    ui.painter().rect_stroke(rect, CornerRadius::same(9), Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Section heading in the shell: 22px extra-bold with an optional count.
pub fn heading(ui: &mut Ui, palette: &Palette, title: &str, count: Option<&str>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(bold(22.0)).color(palette.text));
        if let Some(count) = count {
            ui.add_space(2.0);
            ui.label(RichText::new(count).font(regular(13.0)).color(palette.text_dim));
        }
    });
}

pub fn section_header(ui: &mut Ui, palette: &Palette, title: &str, subtitle: Option<&str>) {
    ui.add_space(18.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).font(bold(22.0)).color(palette.text));
        if let Some(sub) = subtitle {
            ui.add_space(10.0);
            ui.label(egui::RichText::new(sub).font(regular(13.0)).color(palette.text_dim));
        }
    });
    ui.add_space(10.0);
}

/// The reference's `.aw-progress` / `.aw-vol`: a 4 px rail with a brand fill
/// and a knob that appears on hover or drag. Returns the position the pointer
/// asks for, so seeking and volume share one interaction model.
pub struct SliderOut {
    pub fraction: Option<f32>,
    pub dragging: bool,
}

pub fn slider_track(
    ui: &mut Ui,
    palette: &Palette,
    frac: f32,
    width: f32,
    height: f32,
    thumb: bool,
) -> SliderOut {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height.max(18.0)), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 4.0));
    let f = frac.clamp(0.0, 1.0);
    ui.painter().rect_filled(track, CornerRadius::same(2), palette.track);
    let filled = Rect::from_min_size(track.min, Vec2::new(track.width() * f, track.height()));
    ui.painter().rect_filled(filled, CornerRadius::same(2), palette.brand);
    let live = resp.hovered() || resp.dragged();
    if thumb {
        let knob_x = track.left() + track.width() * f;
        let r = if live { 6.0 } else { 4.0 };
        let colour = if live { palette.text } else { palette.brand };
        ui.painter().circle_filled(Pos2::new(knob_x, track.center().y), r, colour);
    }
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fraction = if resp.clicked() || resp.dragged() {
        resp.interact_pointer_pos().map(|pos| {
            ((pos.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0)
        })
    } else {
        None
    };
    SliderOut { fraction, dragging: resp.dragged() }
}


pub struct RowAction {
    pub play: bool,
    pub toggle: bool,
    pub menu: bool,
    pub like: bool,
}

pub struct RowState {
    /// This row is the track loaded in the player.
    pub playing: bool,
    /// ...and playback is paused, so the control offers resume.
    pub paused: bool,
    /// The stream is still resolving, so the control shows a spinner.
    pub resolving: bool,
    pub liked: bool,
    pub saved: Option<u64>,
    pub index: Option<usize>,
}

pub fn song_row(
    ui: &mut Ui,
    palette: &Palette,
    art: &mut Art,
    jobs: &Jobs,
    item: &Item,
    state: &RowState,
) -> RowAction {
    let mut action = RowAction { play: false, toggle: false, menu: false, like: false };
    let height = 60.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    // `.aw-row:hover, .aw-row.current { background: var(--aw-bg-raise) }`,
    // faded in over the reference's 0.15 s instead of snapping on.
    let lit = ui.ctx().animate_bool_with_time(resp.id.with("lit"), resp.hovered() || state.playing, 0.15);
    if lit > 0.01 {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(RADIUS),
            palette.bg_raise.gamma_multiply(lit),
        );
    }
    let mut left = rect.left() + 10.0;
    if let Some(idx) = state.index {
        ui.painter().text(
            Pos2::new(rect.left() + 24.0, rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{}", idx + 1),
            regular(14.0),
            palette.text_dim,
        );
        left = rect.left() + 40.0;
    }
    let art_size = 44.0;
    let art_rect = Rect::from_min_size(
        Pos2::new(left, rect.center().y - art_size / 2.0),
        Vec2::splat(art_size),
    );
    {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
        art_square(
            &mut child,
            art,
            palette,
            jobs,
            Artwork { url: item.artwork.as_deref(), label: item.title(), size: art_size, rounding: 5 },
        );
    }
    let text_left = art_rect.right() + 12.0;
    let right_pad = rect.right() - 10.0;
    let title_color = if state.playing { palette.brand } else { palette.text };
    let mut title_x = text_left;
    if state.playing {
        eq_bars(
            ui.painter(),
            Pos2::new(text_left + 7.0, rect.center().y - 9.0),
            13.0,
            palette.brand,
            true,
        );
        title_x += 22.0;
    }
    ui.painter().text(
        Pos2::new(title_x, rect.center().y - 9.0),
        Align2::LEFT_CENTER,
        truncate(item.title(), ((right_pad - title_x) / 7.4) as usize),
        bold(14.0),
        title_color,
    );
    ui.painter().text(
        Pos2::new(text_left, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        truncate(&item.subtitle(), ((right_pad - text_left) / 6.6) as usize),
        regular(12.5),
        palette.text_dim,
    );

    // Right cluster, as the reference's `.aw-row` has it: duration, like,
    // play/pause (which becomes the bouncing equaliser while this track plays)
    // and more — always present, brighter while the row is hovered.
    let reveal = ui.ctx().animate_bool_with_time(resp.id.with("reveal"), resp.hovered(), 0.15);
    let idle = 0.55;
    let alpha = idle + (1.0 - idle) * reveal;
    let right_pad = rect.right() - 10.0;
    let more_center = Pos2::new(right_pad - 15.0, rect.center().y);
    let play_center = Pos2::new(more_center.x - 30.0, rect.center().y);
    let like_center = Pos2::new(play_center.x - 30.0, rect.center().y);
    let dur = item.duration_label();
    if !dur.is_empty() {
        ui.painter().text(
            Pos2::new(like_center.x - 22.0, rect.center().y),
            Align2::RIGHT_CENTER,
            dur,
            regular(12.5),
            palette.text_dim.gamma_multiply(alpha),
        );
    }
    if state.saved.is_some() {
        paint_icon(
            ui.painter(),
            Icon::Download,
            Pos2::new(like_center.x - 30.0, rect.center().y),
            15.0,
            palette.brand,
        );
    }

    let like_rect = Rect::from_center_size(like_center, Vec2::splat(28.0));
    let like_hit = ui.interact(like_rect, ui.id().with(("row-like", rect.top() as i32)), Sense::click());
    if like_hit.hovered() {
        ui.painter().circle_filled(like_center, 13.0, palette.bg_hover);
    }
    paint_icon(
        ui.painter(),
        if state.liked { Icon::HeartFilled } else { Icon::Heart },
        like_center,
        15.0,
        if state.liked { palette.brand } else { palette.text_dim.gamma_multiply(alpha) },
    );
    if like_hit.clicked() {
        action.like = true;
    }

    let play_rect = Rect::from_center_size(play_center, Vec2::splat(28.0));
    let play_hit = ui.interact(play_rect, ui.id().with(("row-play", rect.top() as i32)), Sense::click());
    if play_hit.hovered() {
        ui.painter().circle_filled(play_center, 13.0, palette.bg_hover);
    }
    if state.resolving {
        ui.put(
            Rect::from_center_size(play_center, Vec2::splat(15.0)),
            egui::Spinner::new().size(14.0).color(palette.brand),
        );
    } else if state.playing {
        // the equaliser doubles as the pause control, exactly like `.aw-eq`
        eq_bars(
            ui.painter(),
            Pos2::new(play_center.x, play_center.y + 1.0),
            13.0,
            palette.brand,
            !state.paused,
        );
        if state.paused {
            ui.painter().text(
                Pos2::new(play_center.x, play_center.y + 10.0),
                Align2::CENTER_CENTER,
                "❙❙",
                regular(6.0),
                palette.brand,
            );
        }
    } else {
        paint_icon(
            ui.painter(),
            Icon::Play,
            play_center,
            16.0,
            palette.text_dim.gamma_multiply(alpha),
        );
    }
    if play_hit.clicked() {
        if state.playing {
            action.toggle = true;
        } else {
            action.play = true;
        }
    }
    if play_hit.hovered() && state.playing {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let more_rect = Rect::from_center_size(more_center, Vec2::splat(28.0));
    let more_hit = ui.interact(more_rect, ui.id().with(("row-menu", rect.top() as i32)), Sense::click());
    if more_hit.hovered() {
        ui.painter().circle_filled(more_center, 13.0, palette.bg_hover);
    }
    paint_icon(
        ui.painter(),
        Icon::Dots,
        more_center,
        17.0,
        palette.text_dim.gamma_multiply(alpha),
    );
    if more_hit.clicked() {
        action.menu = true;
    }
    for hit in [like_hit, play_hit, more_hit] {
        if hit.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    if resp.clicked() {
        action.play = true;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    action
}

pub fn card(
    ui: &mut Ui,
    palette: &Palette,
    art: &mut Art,
    jobs: &Jobs,
    item: &Item,
    width: f32,
    playing: bool,
) -> bool {
    let pad = 16.0;
    let art_size = width - pad * 2.0;
    let height = art_size + pad * 2.0 + 52.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let bg = if resp.hovered() { palette.bg_hover } else { palette.bg_raise };
    ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), bg);
    let art_rect = Rect::from_min_size(Pos2::new(rect.left() + pad, rect.top() + pad), Vec2::splat(art_size));
    {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
        art_square(
            &mut child,
            art,
            palette,
            jobs,
            Artwork { url: item.artwork.as_deref(), label: item.title(), size: art_size, rounding: 6 },
        );
    }
    ui.painter().text(
        Pos2::new(rect.left() + pad, art_rect.bottom() + 21.0),
        Align2::LEFT_CENTER,
        truncate(item.title(), ((width - pad * 2.0) / 7.4) as usize),
        bold(14.0),
        palette.text,
    );
    let sub = item
        .artists
        .first()
        .cloned()
        .unwrap_or_else(|| {
            if item.is_album() {
                "Album".to_string()
            } else if item.is_playlist() {
                "Playlist".to_string()
            } else if item.is_artist() {
                "Artist".to_string()
            } else {
                String::new()
            }
        });
    ui.painter().text(
        Pos2::new(rect.left() + pad, art_rect.bottom() + 40.0),
        Align2::LEFT_CENTER,
        truncate(&sub, ((width - pad * 2.0) / 6.8) as usize),
        regular(13.0),
        palette.text_dim,
    );
    let lift = ui.ctx().animate_bool_with_time(resp.id.with("fab"), resp.hovered() || playing, 0.15);
    if lift > 0.01 {
        let radius = 22.0 * (0.82 + 0.18 * lift);
        let fab = Rect::from_center_size(
            Pos2::new(art_rect.right() - 28.0, art_rect.bottom() - 30.0 + 10.0 * (1.0 - lift)),
            Vec2::splat(radius * 2.0),
        );
        ui.painter()
            .circle_filled(fab.center(), radius, palette.brand.gamma_multiply(lift));
        if playing {
            eq_bars(
                ui.painter(),
                Pos2::new(fab.center().x, fab.center().y + 1.0),
                13.0,
                Color32::WHITE.gamma_multiply(lift),
                true,
            );
        } else {
            paint_icon(
                ui.painter(),
                Icon::Play,
                fab.center(),
                20.0,
                Color32::WHITE.gamma_multiply(lift),
            );
        }
    }
    if playing {
        eq_bars(
            ui.painter(),
            Pos2::new(rect.left() + pad + 7.0, art_rect.bottom() + 21.0),
            11.0,
            palette.brand,
            true,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// A soft sweep across a placeholder block, the app's one loading idiom.
pub fn shimmer(painter: &egui::Painter, rect: Rect, palette: &Palette, rounding: u8) {
    painter.rect_filled(rect, CornerRadius::same(rounding), palette.art_bg);
    let t = painter.ctx().input(|i| i.time) as f32;
    let phase = (t * 0.75).fract();
    let sweep = rect.left() + rect.width() * (phase * 1.7 - 0.35);
    let band = Rect::from_min_max(
        Pos2::new(sweep - rect.width() * 0.22, rect.top()),
        Pos2::new(sweep + rect.width() * 0.22, rect.bottom()),
    );
    let tint = palette.bg_raise.gamma_multiply(0.55);
    painter.rect_filled(band.intersect(rect), CornerRadius::same(rounding), tint);
    painter.ctx().request_repaint_after(std::time::Duration::from_millis(50));
}

/// A card-shaped placeholder for a shelf that has not arrived yet.
pub fn skeleton_card(ui: &mut Ui, palette: &Palette, width: f32) {
    let pad = 16.0;
    let art = width - pad * 2.0;
    let height = art + pad * 2.0 + 52.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), palette.bg_raise);
    shimmer(
        ui.painter(),
        Rect::from_min_size(Pos2::new(rect.left() + pad, rect.top() + pad), Vec2::splat(art)),
        palette,
        6,
    );
    shimmer(
        ui.painter(),
        Rect::from_min_size(
            Pos2::new(rect.left() + pad, rect.top() + pad + art + 12.0),
            Vec2::new(art * 0.7, 12.0),
        ),
        palette,
        4,
    );
    shimmer(
        ui.painter(),
        Rect::from_min_size(
            Pos2::new(rect.left() + pad, rect.top() + pad + art + 32.0),
            Vec2::new(art * 0.45, 10.0),
        ),
        palette,
        4,
    );
}

/// A row-shaped placeholder for a list that is still loading.
pub fn skeleton_row(ui: &mut Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 60.0),
        Sense::hover(),
    );
    let art = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, rect.center().y - 22.0),
        Vec2::splat(44.0),
    );
    shimmer(ui.painter(), art, palette, 5);
    shimmer(
        ui.painter(),
        Rect::from_min_size(
            Pos2::new(art.right() + 12.0, rect.center().y - 14.0),
            Vec2::new((rect.width() * 0.28).min(320.0), 12.0),
        ),
        palette,
        4,
    );
    shimmer(
        ui.painter(),
        Rect::from_min_size(
            Pos2::new(art.right() + 12.0, rect.center().y + 4.0),
            Vec2::new((rect.width() * 0.18).min(200.0), 10.0),
        ),
        palette,
        4,
    );
}

/// The reference's `.aw-eq`: three bars bouncing while a track plays.
pub fn eq_bars(painter: &egui::Painter, centre: Pos2, height: f32, color: Color32, playing: bool) {
    let now = painter.ctx().input(|i| i.time) as f32;
    for (i, phase) in [0.0_f32, 0.25, 0.5].iter().enumerate() {
        let x = centre.x + (i as f32 - 1.0) * 5.5;
        let swing = if playing {
            let t = now * 2.2 + phase * std::f32::consts::TAU;
            0.35 + (t.sin() * 0.5 + 0.5) * 0.65
        } else {
            0.5
        };
        let h = (height * swing).max(3.0);
        let bar = Rect::from_min_size(
            Pos2::new(x - 1.5, centre.y + height * 0.5 - h),
            Vec2::new(3.0, h),
        );
        painter.rect_filled(bar, CornerRadius::same(1), color);
    }
    if playing {
        painter.ctx().request_repaint_after(std::time::Duration::from_millis(60));
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max.max(8) {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.max(8) - 1).collect();
        format!("{cut}…")
    }
}
