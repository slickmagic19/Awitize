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

// ---------------------------------------------------------------- atmosphere

/// A very low-alpha radial wash behind the page, tinted by the theme. One
/// mesh, one draw call, re-tinted on every theme swap — this is what makes a
/// pack feel like a place rather than a recolour.
pub fn ambient(painter: &egui::Painter, rect: Rect, palette: &Palette) {
    if palette.glow.a() == 0 || rect.width() < 8.0 || rect.height() < 8.0 {
        return;
    }
    const COLS: usize = 12;
    const ROWS: usize = 9;
    let centre = Pos2::new(rect.center().x, rect.top() + rect.height() * 0.06);
    let radius = (rect.width() * 0.62).max(rect.height() * 0.55);
    let mut mesh = egui::Mesh::default();
    for j in 0..=ROWS {
        for i in 0..=COLS {
            let p = Pos2::new(
                rect.left() + rect.width() * (i as f32 / COLS as f32),
                rect.top() + rect.height() * (j as f32 / ROWS as f32),
            );
            let d = (p.distance(centre) / radius).clamp(0.0, 1.0);
            let a = (1.0 - d) * (1.0 - d) * 0.11;
            mesh.colored_vertex(p, palette.glow.gamma_multiply(a));
        }
    }
    let stride = (COLS + 1) as u32;
    for j in 0..ROWS as u32 {
        for i in 0..COLS as u32 {
            let k = j * stride + i;
            mesh.add_triangle(k, k + 1, k + stride);
            mesh.add_triangle(k + 1, k + stride + 1, k + stride);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// The card's own surface for this theme: fill, hairline and an optional top
/// highlight, so Flat, Soft and Glass read differently at a glance.
pub fn surface(painter: &egui::Painter, rect: Rect, palette: &Palette, radius: u8, alpha: f32) {
    let corner = CornerRadius::same(radius);
    match palette.surface {
        crate::theme::Surface::Flat => {
            painter.rect_filled(rect, corner, palette.bg_raise.gamma_multiply(alpha));
            painter.rect_stroke(
                rect,
                corner,
                Stroke::new(1.0_f32, palette.border.gamma_multiply(alpha)),
                egui::StrokeKind::Inside,
            );
        }
        crate::theme::Surface::Soft => {
            painter.rect_filled(
                rect,
                corner,
                palette.bg_raise.lerp_to_gamma(palette.bg_hover, 0.25).gamma_multiply(alpha),
            );
            painter.rect_stroke(
                rect,
                corner,
                Stroke::new(1.0_f32, palette.border.gamma_multiply(alpha * 1.6)),
                egui::StrokeKind::Inside,
            );
            painter.hline(
                (rect.left() + radius as f32)..=(rect.right() - radius as f32),
                rect.top() + 1.0,
                Stroke::new(1.0_f32, Color32::from_white_alpha((14.0 * alpha) as u8)),
            );
        }
        crate::theme::Surface::Glass => {
            let c = palette.bg_raise;
            painter.rect_filled(
                rect,
                corner,
                Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (170.0 * alpha) as u8),
            );
            painter.rect_stroke(
                rect,
                corner,
                Stroke::new(1.0_f32, Color32::from_white_alpha((20.0 * alpha) as u8)),
                egui::StrokeKind::Inside,
            );
        }
    }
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
            if visible && url.is_some() {
                // pending: the same sweep the skeletons use, so a cover that is
                // still downloading reads as part of the page instead of a hole
                shimmer(ui.painter(), rect, palette, rounding);
            } else {
                ui.painter().rect_filled(rect, CornerRadius::same(rounding), palette.art_bg);
                if let Some(c) = label.chars().next() {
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
}

// ---------------------------------------------------------------- icons

/// Every glyph is the lucide drawing the Electron build used, so the Rust
/// window and the reference share one icon set rather than an imitation of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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

/// A 32 px icon hit target on an explicit rect, so a control placed inside a
/// measured row is centred on that row rather than on a child layout's origin.
pub fn ghost_icon_button(
    ui: &mut Ui,
    palette: &Palette,
    kind: Icon,
    rect: Rect,
    size: f32,
    color: Color32,
) -> Response {
    let rect = Rect::from_center_size(rect.center(), Vec2::splat(28.0));
    let resp = ui.interact(rect, ui.id().with(("ghost", icon_name(kind), rect.center().x as i32, rect.center().y as i32)), Sense::click());
    let t = crate::motion::follow(ui.ctx(), resp.id, resp.hovered(), crate::motion::FAST);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    paint_icon(ui.painter(), kind, rect.center(), size, color.lerp_to_gamma(palette.text, t));
    resp
}

/// The same history control on an explicit rect, for a bar that lays its
/// clusters out by measurement rather than by a linear layout.
pub fn chrome_button_at(
    ui: &mut Ui,
    palette: &Palette,
    kind: Icon,
    rect: Rect,
    enabled: bool,
) -> Response {
    let resp = ui.interact(
        rect,
        ui.id().with(("chrome", icon_name(kind), rect.left() as i32, rect.top() as i32)),
        Sense::click(),
    );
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
    let t = crate::motion::follow(ui.ctx(), resp.id, resp.hovered(), crate::motion::FAST);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let colour = tint.lerp_to_gamma(palette.text, t);
    paint_icon(ui.painter(), kind, rect.center(), size, colour);
    resp.clicked()
}

// ---------------------------------------------------------------- transport

/// What a track's control is showing. The player bar, every song row, every
/// card and the queue all derive their glyph from this one value, so a paused
/// track can never look like it is still playing in one place and not another.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Playback {
    Idle,
    Resolving,
    Playing,
    Paused,
}

impl Playback {
    /// `loaded` — this item is the one in the player; `paused` — the sink is
    /// paused; `resolving` — the stream is still being fetched.
    pub fn of(loaded: bool, paused: bool, resolving: bool) -> Self {
        if resolving {
            Playback::Resolving
        } else if !loaded {
            Playback::Idle
        } else if paused {
            Playback::Paused
        } else {
            Playback::Playing
        }
    }

    /// The glyph a *control* shows: the action it would take.
    pub fn control(self) -> Icon {
        match self {
            Playback::Idle | Playback::Paused => Icon::Play,
            Playback::Playing => Icon::Pause,
            Playback::Resolving => Icon::Loader,
        }
    }

    pub fn is_live(self) -> bool {
        matches!(self, Playback::Playing)
    }
}

/// A tapering arc that turns while a stream resolves — the loading state of
/// every transport control, drawn rather than spun by a widget so it matches
/// the icon weight at any size.
pub fn loading_arc(painter: &egui::Painter, centre: Pos2, radius: f32, color: Color32) {
    use std::f32::consts::TAU;
    let t = painter.ctx().input(|i| i.time) as f32;
    let start = (t * 3.6) % TAU;
    let span = 2.1_f32;
    let segments = 22;
    for i in 0..segments {
        let f0 = i as f32 / segments as f32;
        let f1 = (i + 1) as f32 / segments as f32;
        let a0 = start + span * f0;
        let a1 = start + span * f1 + 0.012;
        let alpha = 0.10 + 0.90 * f0 * f0;
        painter.add(egui::Shape::line(
            vec![centre + Vec2::angled(a0) * radius, centre + Vec2::angled(a1) * radius],
            Stroke::new((radius * 0.22).clamp(1.4, 2.4), color.gamma_multiply(alpha)),
        ));
    }
    painter.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// Paints the control glyph for a playback state at one optical centre.
pub fn paint_control(
    painter: &egui::Painter,
    palette: &Palette,
    centre: Pos2,
    size: f32,
    state: Playback,
    quiet: Color32,
) {
    if state == Playback::Resolving {
        loading_arc(painter, centre, size * 0.5, palette.brand);
        return;
    }
    let tint = match state {
        Playback::Playing => palette.text,
        Playback::Paused => palette.brand,
        _ => quiet,
    };
    paint_icon(painter, state.control(), centre, size, tint);
}

// ---------------------------------------------------------------- widgets

/// The shell's one primary action: a brand pill with a glyph and a label.
/// Used for "Play all" on a page header and for the collection cards' action.
pub fn primary_button(ui: &mut Ui, palette: &Palette, icon: Icon, label: &str) -> Response {
    let font = bold(13.0);
    let text_w = ui.painter().layout_no_wrap(label.to_string(), font.clone(), palette.text).size().x;
    let width = text_w + 48.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let lift = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
    let bg = palette.brand.lerp_to_gamma(palette.brand_hover, lift);
    ui.painter().rect_filled(rect, CornerRadius::same(18), bg);
    paint_icon(ui.painter(), icon, Pos2::new(rect.left() + 20.0, rect.center().y), 14.0, Color32::WHITE);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, Color32::WHITE);
    ui.painter().galley(
        Pos2::new(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::WHITE,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// The outline of a rounded rectangle as a point path, so it can be handed to
/// `Shape::dashed_line` — egui's own stroke helper is solid only.
pub fn rounded_rect_path(rect: Rect, radius: f32, steps: usize) -> Vec<Pos2> {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5).max(0.0);
    let mut pts = Vec::new();
    let corners = [
        (rect.left() + r, rect.top() + r, std::f32::consts::PI, 1.5 * std::f32::consts::PI),
        (rect.right() - r, rect.top() + r, 1.5 * std::f32::consts::PI, 2.0 * std::f32::consts::PI),
        (rect.right() - r, rect.bottom() - r, 0.0, 0.5 * std::f32::consts::PI),
        (rect.left() + r, rect.bottom() - r, 0.5 * std::f32::consts::PI, std::f32::consts::PI),
    ];
    for (cx, cy, a0, a1) in corners {
        for i in 0..=steps {
            let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
            pts.push(Pos2::new(cx + a.cos() * r, cy + a.sin() * r));
        }
    }
    pts.push(pts[0]);
    pts
}

/// The corner rounding a mosaic quadrant carries: only the outer corners of a
/// 2x2 grid meet the card's edge, so only those are rounded.
pub fn quadrant_rounding(index: usize, radius: u8) -> CornerRadius {
    match index {
        0 => CornerRadius { nw: radius, ne: 0, sw: 0, se: 0 },
        1 => CornerRadius { nw: 0, ne: radius, sw: 0, se: 0 },
        2 => CornerRadius { nw: 0, ne: 0, sw: 0, se: 0 },
        _ => CornerRadius { nw: 0, ne: 0, sw: 0, se: 0 },
    }
}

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
    let live = resp.hovered() || resp.dragged();
    // The rail thickens and the knob grows on one eased ramp, so pointing at
    // the timeline feels like touching a physical control.
    let grow = crate::motion::follow(ui.ctx(), resp.id.with("grow"), live, crate::motion::FAST);
    let h = 4.0 + 1.2 * grow;
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), h));
    let f = frac.clamp(0.0, 1.0);
    ui.painter().rect_filled(track, CornerRadius::same(3), palette.track);
    let filled = Rect::from_min_size(track.min, Vec2::new(track.width() * f, track.height()));
    ui.painter().rect_filled(filled, CornerRadius::same(3), palette.brand);
    if thumb {
        let knob_x = track.left() + track.width() * f;
        let r = 3.6 + 2.4 * grow;
        let colour = palette.text.lerp_to_gamma(palette.brand, 1.0 - grow);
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
    /// The row's own "more" button, so its menu opens anchored to the button
    /// instead of the next row's first pixel.
    pub menu_rect: Rect,
    /// The row's own bounds, for menus and hover geometry.
    pub rect: Rect,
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

impl RowState {
    pub fn playback(&self) -> Playback {
        Playback::of(self.playing, self.paused, self.resolving)
    }
}

/// Right-hand cluster of a song row, laid out from measured pixels: duration,
/// an offline badge, like, play/pause and more. Spacing is fixed, so the
/// duration can never be painted underneath the download badge.
pub struct RowActions {
    pub like: Pos2,
    pub play: Pos2,
    pub more: Pos2,
    pub duration_right: f32,
}

/// Where a row's cover sits. It depends only on whether the row has a number
/// column — never on playback — so selecting a song cannot slide its artwork,
/// its title or its subtitle sideways relative to the rows around it.
pub fn row_art_rect(rect: Rect, has_index: bool) -> Rect {
    let left = if has_index { rect.left() + 40.0 } else { rect.left() + 10.0 };
    Rect::from_min_size(Pos2::new(left, rect.center().y - 22.0), Vec2::splat(44.0))
}

pub fn row_actions(rect: Rect) -> RowActions {
    let cy = rect.center().y;
    let more = Pos2::new(rect.right() - 24.0, cy);
    let play = Pos2::new(more.x - 32.0, cy);
    let like = Pos2::new(play.x - 32.0, cy);
    RowActions { like, play, more, duration_right: like.x - 24.0 }
}

pub fn song_row(
    ui: &mut Ui,
    palette: &Palette,
    art: &mut Art,
    jobs: &Jobs,
    item: &Item,
    state: &RowState,
) -> RowAction {
    let mut action = RowAction {
        play: false,
        toggle: false,
        menu: false,
        like: false,
        menu_rect: Rect::NOTHING,
        rect: Rect::NOTHING,
    };
    let height = 60.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    action.rect = rect;
    // `.aw-row:hover, .aw-row.current { background: var(--aw-bg-raise) }`,
    // faded in over the reference's 0.15 s instead of snapping on.
    let lit = crate::motion::follow(
        ui.ctx(),
        resp.id.with("lit"),
        resp.hovered() || state.playing,
        crate::motion::FAST + 0.04,
    );
    if lit > 0.01 {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(RADIUS),
            palette.bg_raise.gamma_multiply(lit),
        );
    }
    let play_state = state.playback();
    let live_badge = play_state.is_live() || play_state == Playback::Paused;
    // The number slot doubles as the "now playing" badge, the way the
    // reference's list does, so the title never has to shift sideways.
    if let Some(idx) = state.index {
        let slot = Pos2::new(rect.left() + 24.0, rect.center().y);
        if live_badge {
            eq_bars(ui.painter(), slot, 13.0, palette.brand, play_state.is_live());
        } else {
            ui.painter().text(
                slot,
                Align2::RIGHT_CENTER,
                format!("{}", idx + 1),
                regular(14.0),
                palette.text_dim,
            );
        }
    }
    let art_size = 44.0;
    let art_rect = row_art_rect(rect, state.index.is_some());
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
    // Rows without a number column mark the live track on the cover itself:
    // dimming the art and bouncing three bars over it. Nothing shifts sideways,
    // so selecting a song never moves its artwork or title relative to the
    // rows above and below.
    if state.index.is_none() && live_badge {
        let veil = crate::motion::follow(ui.ctx(), resp.id.with("veil"), true, crate::motion::FAST);
        ui.painter().rect_filled(
            art_rect,
            CornerRadius::same(5),
            Color32::from_black_alpha((110.0 * veil) as u8),
        );
        eq_bars(ui.painter(), art_rect.center(), 14.0, Color32::WHITE, play_state.is_live());
    }
    // Title and subtitle share one left edge at all times — the playing badge
    // lives in the gutter, never as an inline shift of the title alone — and
    // both stop before the action cluster, so a long title can never run under
    // the heart, the play button or the menu.
    let geometry = row_actions(rect);
    let RowActions { like: like_center, play: play_center, more: more_center, duration_right } = geometry;
    let dur = item.duration_label();
    let reserve = if dur.is_empty() { 34.0 } else { 78.0 }
        + if state.saved.is_some() { 22.0 } else { 0.0 };
    let text_left = art_rect.right() + 12.0;
    let text_right = (like_center.x - reserve).max(text_left + 40.0);
    let title_color = if state.playing { palette.brand } else { palette.text };
    ui.painter().text(
        Pos2::new(text_left, rect.center().y - 9.0),
        Align2::LEFT_CENTER,
        truncate(item.title(), ((text_right - text_left) / 7.4) as usize),
        bold(14.0),
        title_color,
    );
    ui.painter().text(
        Pos2::new(text_left, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        truncate(&item.subtitle(), ((text_right - text_left) / 6.6) as usize),
        regular(12.5),
        palette.text_dim,
    );

    // Right cluster: duration, offline badge, like, play/pause, more — always
    // present, brighter while the row is hovered.
    let reveal = crate::motion::follow(ui.ctx(), resp.id.with("reveal"), resp.hovered(), crate::motion::FAST);
    let idle = 0.55;
    let alpha = idle + (1.0 - idle) * reveal;
    let dur_right = if state.saved.is_some() {
        paint_icon(
            ui.painter(),
            Icon::Download,
            Pos2::new(duration_right - 8.0, rect.center().y),
            14.0,
            palette.brand,
        );
        duration_right - 22.0
    } else {
        duration_right
    };
    if !dur.is_empty() {
        ui.painter().text(
            Pos2::new(dur_right, rect.center().y),
            Align2::RIGHT_CENTER,
            dur,
            regular(12.5),
            palette.text_dim.gamma_multiply(alpha),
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
    paint_control(
        ui.painter(),
        palette,
        play_center,
        15.0,
        play_state,
        palette.text_dim.gamma_multiply(alpha),
    );
    if play_hit.clicked() {
        if state.playing {
            action.toggle = true;
        } else {
            action.play = true;
        }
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
    // The menu hangs from the bottom edge of the row (right-aligned with the
    // button), so it opens clear of the row it belongs to.
    action.menu_rect = Rect::from_min_max(
        Pos2::new(more_rect.left(), more_rect.top()),
        Pos2::new(more_rect.right(), rect.bottom()),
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
    playback: Playback,
) -> bool {
    let pad = 16.0;
    let art_size = width - pad * 2.0;
    let height = art_size + pad * 2.0 + 52.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    // Entrance: a short, decelerating rise with the surface fading in, so a
    // shelf that lands mid-scroll settles instead of popping.
    let enter = crate::motion::ramp(ui.ctx(), resp.id.with("enter"), crate::motion::BASE);
    let hover = crate::motion::follow(ui.ctx(), resp.id.with("hover"), resp.hovered(), 0.16);
    let rise = 12.0 * (1.0 - enter) - 2.0 * hover;
    let body = rect.translate(Vec2::new(0.0, rise));
    let alpha = enter;
    let radius = palette.radius;
    surface(ui.painter(), body, palette, radius, alpha);
    if hover > 0.01 {
        ui.painter().rect_filled(
            body,
            CornerRadius::same(radius),
            palette.bg_hover.gamma_multiply(hover * 0.55 * alpha),
        );
    }
    let art_rect = Rect::from_min_size(
        Pos2::new(body.left() + pad, body.top() + pad),
        Vec2::splat(art_size),
    );
    {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(art_rect));
        art_square(
            &mut child,
            art,
            palette,
            jobs,
            Artwork {
                url: item.artwork.as_deref(),
                label: item.title(),
                size: art_size,
                rounding: radius.saturating_sub(2).max(4),
            },
        );
    }
    let live = playback.is_live() || playback == Playback::Paused;
    let title_x = body.left() + pad;
    // The title never moves: the FAB, its glyph and the brand title colour are
    // what say "this one is playing".
    ui.painter().text(
        Pos2::new(title_x, art_rect.bottom() + 21.0),
        Align2::LEFT_CENTER,
        truncate(item.title(), ((width - pad * 2.0) / 7.4) as usize),
        bold(14.0),
        if live { palette.brand } else { palette.text }.gamma_multiply(alpha),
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
        Pos2::new(title_x, art_rect.bottom() + 40.0),
        Align2::LEFT_CENTER,
        truncate(&sub, ((width - pad * 2.0) / 6.8) as usize),
        regular(13.0),
        palette.text_dim.gamma_multiply(alpha),
    );
    // The FAB shows what the button would do for *this* card: play when idle,
    // pause while it is the live track, a turning arc while it resolves.
    let lift = crate::motion::follow(
        ui.ctx(),
        resp.id.with("fab"),
        resp.hovered() || live,
        0.18,
    );
    if lift > 0.01 {
        let radius = 22.0 * (0.80 + 0.20 * lift);
        let fab_centre = Pos2::new(
            art_rect.right() - 28.0,
            art_rect.bottom() - 30.0 + 12.0 * (1.0 - lift),
        );
        let tint = Color32::WHITE.gamma_multiply(lift * alpha);
        ui.painter().circle_filled(fab_centre, radius, palette.brand.gamma_multiply(lift * alpha));
        match playback {
            Playback::Idle => paint_icon(ui.painter(), Icon::Play, fab_centre, 20.0, tint),
            Playback::Playing => paint_icon(ui.painter(), Icon::Pause, fab_centre, 20.0, tint),
            Playback::Paused => paint_icon(ui.painter(), Icon::Play, fab_centre, 20.0, tint),
            Playback::Resolving => loading_arc(ui.painter(), fab_centre, 9.0, tint),
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// The app's one loading surface: a slow, soft highlight travelling across a
/// dimmed block. Painted as a single gradient mesh so it costs one draw call,
/// and it only requests frames while it is actually on screen.
pub fn shimmer(painter: &egui::Painter, rect: Rect, palette: &Palette, rounding: u8) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let visible = rect.intersect(painter.clip_rect());
    if visible.width() < 1.0 || visible.height() < 1.0 {
        return;
    }
    let corner = CornerRadius::same(rounding);
    painter.rect_filled(rect, corner, palette.art_bg);
    let time = painter.ctx().input(|i| i.time);
    // A whisper of breathing under the sweep keeps a static grid from reading
    // as a frozen screenshot.
    let breath = 0.5 + 0.5 * ((time * 1.3) as f32).sin();
    painter.rect_filled(rect, corner, palette.bg_raise.gamma_multiply(0.10 + 0.12 * breath));

    let phase = crate::motion::sweep(time, 1.9);
    let band = (rect.width() * 0.55).max(46.0);
    let x = rect.left() - band + (rect.width() + band) * phase;
    let fade = (rect.height() * 0.5).min(13.0);
    let skew = (rect.height() * 0.16).min(7.0);
    let hi = palette.bg_hover;
    let mut mesh = egui::Mesh::default();
    let rows = [
        (rect.top(), 0.0_f32),
        (rect.top() + fade, 1.0),
        (rect.bottom() - fade, 1.0),
        (rect.bottom(), 0.0),
    ];
    for (y, vfade) in rows {
        for c in [0.0_f32, 0.5, 1.0] {
            let across = 1.0 - (2.0 * c - 1.0).abs();
            let px = x - skew * ((y - rect.top()) / rect.height().max(1.0)) + band * c;
            mesh.colored_vertex(
                Pos2::new(px, y),
                hi.gamma_multiply(across.powf(0.85) * vfade * 0.85),
            );
        }
    }
    for row in 0..3_u32 {
        for col in 0..2_u32 {
            let i = row * 3 + col;
            mesh.add_triangle(i, i + 1, i + 3);
            mesh.add_triangle(i + 1, i + 4, i + 3);
        }
    }
    painter.with_clip_rect(visible).add(egui::Shape::mesh(mesh));
    painter
        .ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
}

/// A card-shaped placeholder for a shelf that has not arrived yet.
pub fn skeleton_card(ui: &mut Ui, palette: &Palette, width: f32) {
    let pad = 16.0;
    let art = width - pad * 2.0;
    let height = art + pad * 2.0 + 52.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    surface(ui.painter(), rect, palette, palette.radius, 1.0);
    shimmer(
        ui.painter(),
        Rect::from_min_size(Pos2::new(rect.left() + pad, rect.top() + pad), Vec2::splat(art)),
        palette,
        palette.radius.saturating_sub(2).max(4),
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

/// The reference's `.aw-eq`: three bars bouncing while a track plays, frozen
/// in place the moment it pauses — the same motion in the bar, the rows, the
/// cards and the queue.
pub fn eq_bars(painter: &egui::Painter, centre: Pos2, height: f32, color: Color32, playing: bool) {
    let now = painter.ctx().input(|i| i.time) as f32;
    const BARS: [(f32, f32); 3] = [(0.0, 2.6), (1.9, 3.4), (3.7, 2.1)];
    for (i, (phase, speed)) in BARS.iter().enumerate() {
        let x = centre.x + (i as f32 - 1.0) * 5.0;
        let swing = if playing {
            let s = (now * speed + phase).sin() * 0.5 + 0.5;
            0.30 + 0.70 * s.powf(0.8)
        } else {
            0.55
        };
        let h = (height * swing).max(3.0);
        let bar = Rect::from_min_size(
            Pos2::new(x - 1.5, centre.y + height * 0.5 - h),
            Vec2::new(3.0, h),
        );
        painter.rect_filled(bar, CornerRadius::same(1), color);
    }
    if playing {
        painter
            .ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

/// Shortens `text` until it fits `width` pixels, measuring as it goes. Used
/// where a label shares a row with controls and must never run underneath them.
pub fn fit(text: &str, font: FontId, width: f32, painter: &egui::Painter) -> String {
    if painter.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x <= width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut cut = chars.len();
    while cut > 1 {
        cut -= 1;
        let candidate: String = chars[..cut].iter().collect::<String>() + "…";
        if painter.layout_no_wrap(candidate.clone(), font.clone(), Color32::WHITE).size().x <= width {
            return candidate;
        }
    }
    "…".to_string()
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max.max(8) {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.max(8) - 1).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(width: f32) -> Rect {
        Rect::from_min_size(Pos2::new(100.0, 40.0), Vec2::new(width, 60.0))
    }

    #[test]
    fn playback_reads_one_state_for_every_control() {
        assert_eq!(Playback::of(false, true, false), Playback::Idle);
        assert_eq!(Playback::of(true, false, false), Playback::Playing);
        assert_eq!(Playback::of(true, true, false), Playback::Paused);
        assert_eq!(Playback::of(true, false, true), Playback::Resolving);
        assert_eq!(Playback::of(false, false, true), Playback::Resolving);
        assert_eq!(Playback::Playing.control(), Icon::Pause);
        assert_eq!(Playback::Paused.control(), Icon::Play);
        assert_eq!(Playback::Idle.control(), Icon::Play);
        assert!(Playback::Playing.is_live());
        assert!(!Playback::Paused.is_live());
    }

    #[test]
    fn row_state_maps_the_sink_onto_a_glyph() {
        let mut state = RowState {
            playing: true,
            paused: false,
            resolving: false,
            liked: false,
            saved: None,
            index: None,
        };
        assert_eq!(state.playback(), Playback::Playing);
        state.paused = true;
        assert_eq!(state.playback(), Playback::Paused);
        state.resolving = true;
        assert_eq!(state.playback(), Playback::Resolving);
        state.playing = false;
        state.resolving = false;
        assert_eq!(state.playback(), Playback::Idle);
    }

    #[test]
    fn row_actions_stay_inside_the_row_and_never_overlap() {
        for width in [320.0_f32, 480.0, 720.0, 1100.0] {
            let r = rect(width);
            let a = row_actions(r);
            let box_of = |p: Pos2| Rect::from_center_size(p, Vec2::splat(28.0));
            let (like, play, more) = (box_of(a.like), box_of(a.play), box_of(a.more));
            assert!(!like.intersects(play), "like/play overlap at {width}");
            assert!(!play.intersects(more), "play/more overlap at {width}");
            assert!(more.right() <= r.right(), "menu button past the row edge at {width}");
            assert!(a.duration_right < like.left(), "duration runs under the like at {width}");
            // The duration is right-aligned at `duration_right` and the offline
            // badge sits 22 px further left, so the two never touch.
            let badge = Rect::from_center_size(Pos2::new(a.duration_right - 8.0, r.center().y), Vec2::splat(14.0));
            assert!(badge.right() < a.duration_right, "badge overlaps the duration at {width}");
        }
    }

    #[test]
    fn a_rows_cover_sits_in_the_same_place_whatever_is_playing() {
        for width in [360.0_f32, 720.0, 1000.0] {
            let r = rect(width);
            let art = row_art_rect(r, false);
            // the badge paints inside the cover, so it can never reach the title
            assert!(art.left() >= r.left());
            assert!(art.right() + 12.0 <= row_actions(r).like.x);
            // a numbered row indents once, by the width of its number column
            let numbered = row_art_rect(r, true);
            assert_eq!(numbered.left() - art.left(), 30.0);
            assert_eq!(numbered.top(), art.top());
        }
    }

    #[test]
    fn truncate_keeps_short_text_and_marks_long_text() {
        assert_eq!(truncate("Creep", 20), "Creep");
        let long = truncate("A very long song title that will not fit here", 12);
        assert!(long.ends_with('…'));
        assert_eq!(long.chars().count(), 12);
    }
}
