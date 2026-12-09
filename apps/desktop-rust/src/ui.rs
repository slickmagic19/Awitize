// Drawing primitives for the native shell: vector icons, artwork thumbnails,
// progress/volume bars, chips and list rows. Everything is painted from the
// active palette, so theme swaps repaint every widget.

use std::collections::{HashMap, HashSet};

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

/// Circular icon hit target centred on an explicit point, so a row of buttons
/// shares one optical baseline regardless of each glyph's own size.
pub struct TransportButton<'a> {
    pub centre: Pos2,
    pub box_size: f32,
    pub kind: Icon,
    pub size: f32,
    pub tint: Color32,
    pub salt: &'a str,
}

pub fn transport_button(ui: &mut Ui, palette: &Palette, spec: TransportButton<'_>) -> bool {
    let TransportButton { centre, box_size, kind, size, tint, salt } = spec;
    let (cx, cy) = (centre.x, centre.y);
    let rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::splat(box_size));
    let resp = ui.interact(rect, ui.id().with(salt), Sense::click());
    if resp.hovered() {
        ui.painter().circle_filled(rect.center(), box_size * 0.5 - 2.0, palette.bg_hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    paint_icon(ui.painter(), kind, rect.center(), size, tint);
    resp.clicked()
}


// ---------------------------------------------------------------- artwork

/// Artwork never needs more than the largest place it is drawn (lyrics focus,
/// ~380 px), so textures are capped and the cache is a bounded LRU: browsing
/// shelves used to keep every cover ever seen resident as a full-size RGBA
/// texture, which is what made the app's working set climb without limit.
const ART_PX: u32 = 384;
const ART_CACHE: usize = 64;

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
        if !self.pending.contains(url) {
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
            egui::Image::new(&tex).corner_radius(CornerRadius::same(rounding)).paint_at(ui, rect);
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

#[derive(Clone, Copy, PartialEq, Eq)]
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
}

/// Icons are drawn on the same 24-unit grid lucide uses (the set the Electron
/// build shipped), centred on the box and scaled to whatever size the caller
/// asks for. Every glyph therefore has identical optical weight and margins,
/// which hand-tuned per-icon offsets never managed.
pub fn paint_icon(painter: &egui::Painter, kind: Icon, centre: Pos2, size: f32, color: Color32) {
    let scale = size / 24.0;
    let stroke = Stroke::new((size * 2.0 / 24.0).clamp(1.15, 2.6), color);
    let at = |x: f32, y: f32| Pos2::new(centre.x + (x - 12.0) * scale, centre.y + (y - 12.0) * scale);
    let mut pen = Pen { painter, at: &at, color, stroke, pts: Vec::new(), scale };

    match kind {
        Icon::Play => {
            pen.poly_fill(&[(7.0, 4.5), (19.5, 12.0), (7.0, 19.5)]);
        }
        Icon::Pause => {
            pen.round_bar(7.6, 4.5, 3.4, 15.0);
            pen.round_bar(13.0, 4.5, 3.4, 15.0);
        }
        Icon::Prev => {
            pen.poly_fill(&[(18.0, 5.0), (18.0, 19.0), (8.5, 12.0)]);
            pen.round_bar(4.6, 5.0, 2.4, 14.0);
        }
        Icon::Next => {
            pen.poly_fill(&[(6.0, 5.0), (15.5, 12.0), (6.0, 19.0)]);
            pen.round_bar(17.0, 5.0, 2.4, 14.0);
        }
        Icon::Heart | Icon::HeartFilled => pen.heart(kind == Icon::HeartFilled),
        Icon::Download => {
            pen.mv(12.0, 3.5);
            pen.ln(12.0, 15.0);
            pen.stroke();
            pen.mv(7.0, 10.0);
            pen.ln(12.0, 15.0);
            pen.ln(17.0, 10.0);
            pen.stroke();
            pen.mv(4.0, 19.5);
            pen.ln(20.0, 19.5);
            pen.stroke();
        }
        Icon::Dots => {
            for x in [5.0, 12.0, 19.0] {
                pen.dot(x, 12.0, 1.7);
            }
        }
        Icon::Search => {
            pen.circle(10.8, 10.8, 6.6);
            pen.mv(15.6, 15.6);
            pen.ln(20.0, 20.0);
            pen.stroke();
        }
        Icon::Shuffle => {
            pen.mv(3.0, 7.0);
            pen.ln(5.5, 7.0);
            pen.cb((7.6, 7.0), (9.0, 8.6), (10.6, 10.6));
            pen.cb((12.2, 12.6), (14.0, 17.0), (16.5, 17.0));
            pen.ln(20.0, 17.0);
            pen.stroke();
            pen.mv(3.0, 17.0);
            pen.ln(5.5, 17.0);
            pen.cb((7.6, 17.0), (9.0, 15.4), (10.6, 13.4));
            pen.stroke();
            pen.mv(17.0, 3.0);
            pen.ln(20.5, 6.5);
            pen.ln(17.0, 10.0);
            pen.stroke();
            pen.mv(17.0, 13.5);
            pen.ln(20.5, 17.0);
            pen.ln(17.0, 20.5);
            pen.stroke();
        }
        Icon::Repeat => {
            pen.mv(17.0, 2.5);
            pen.ln(20.5, 6.0);
            pen.ln(17.0, 9.5);
            pen.stroke();
            pen.mv(3.5, 11.0);
            pen.ln(3.5, 9.5);
            pen.cb((3.5, 7.6), (5.0, 6.0), (7.0, 6.0));
            pen.ln(20.5, 6.0);
            pen.stroke();
            pen.mv(7.0, 21.5);
            pen.ln(3.5, 18.0);
            pen.ln(7.0, 14.5);
            pen.stroke();
            pen.mv(20.5, 13.0);
            pen.ln(20.5, 14.5);
            pen.cb((20.5, 16.4), (19.0, 18.0), (17.0, 18.0));
            pen.ln(3.5, 18.0);
            pen.stroke();
        }
        Icon::Volume | Icon::VolumeMute => {
            pen.poly_fill(&[(3.0, 9.2), (6.6, 9.2), (11.0, 5.0), (11.0, 19.0), (6.6, 14.8), (3.0, 14.8)]);
            if kind == Icon::VolumeMute {
                pen.mv(16.0, 9.5);
                pen.ln(21.0, 14.5);
                pen.stroke();
                pen.mv(21.0, 9.5);
                pen.ln(16.0, 14.5);
                pen.stroke();
            } else {
                pen.mv(14.6, 9.0);
                pen.cb((16.4, 10.2), (16.4, 13.8), (14.6, 15.0));
                pen.stroke();
                pen.mv(17.6, 6.2);
                pen.cb((20.9, 8.6), (20.9, 15.4), (17.6, 17.8));
                pen.stroke();
            }
        }
        Icon::Lyrics => {
            for (x, top, bottom) in [(3.0, 10.0, 14.0), (7.5, 6.0, 18.0), (12.0, 3.0, 21.0), (16.5, 8.0, 16.0), (21.0, 10.5, 13.5)] {
                pen.round_bar(x - 1.1, top, 2.2, bottom - top);
            }
        }
        Icon::Queue => {
            pen.mv(3.5, 6.5);
            pen.ln(15.0, 6.5);
            pen.stroke();
            pen.mv(3.5, 12.0);
            pen.ln(12.0, 12.0);
            pen.stroke();
            pen.mv(3.5, 17.5);
            pen.ln(12.0, 17.5);
            pen.stroke();
            pen.circle_filled(15.6, 17.6, 2.1);
            pen.mv(17.7, 17.6);
            pen.ln(17.7, 8.0);
            pen.ln(21.0, 10.4);
            pen.stroke();
        }
        Icon::Back => {
            pen.mv(15.0, 4.5);
            pen.ln(7.5, 12.0);
            pen.ln(15.0, 19.5);
            pen.stroke();
        }
        Icon::ChevronRight => {
            pen.mv(9.0, 4.5);
            pen.ln(16.5, 12.0);
            pen.ln(9.0, 19.5);
            pen.stroke();
        }
        Icon::Close => {
            pen.mv(5.0, 5.0);
            pen.ln(19.0, 19.0);
            pen.stroke();
            pen.mv(19.0, 5.0);
            pen.ln(5.0, 19.0);
            pen.stroke();
        }
        Icon::Phone => {
            pen.round_rect_outline(6.0, 2.0, 12.0, 20.0, 3.0);
            pen.mv(10.5, 18.2);
            pen.ln(13.5, 18.2);
            pen.stroke();
        }
        Icon::Home => {
            pen.mv(3.0, 10.2);
            pen.cb((3.0, 9.6), (3.3, 9.0), (3.8, 8.6));
            pen.ln(10.4, 2.9);
            pen.cb((11.3, 2.2), (12.7, 2.2), (13.6, 2.9));
            pen.ln(20.2, 8.6);
            pen.cb((20.7, 9.0), (21.0, 9.6), (21.0, 10.2));
            pen.ln(21.0, 19.0);
            pen.cb((21.0, 20.1), (20.1, 21.0), (19.0, 21.0));
            pen.ln(5.0, 21.0);
            pen.cb((3.9, 21.0), (3.0, 20.1), (3.0, 19.0));
            pen.ln(3.0, 10.2);
            pen.stroke();
            pen.mv(9.0, 21.0);
            pen.ln(9.0, 14.0);
            pen.cb((9.0, 13.4), (9.4, 13.0), (10.0, 13.0));
            pen.ln(14.0, 13.0);
            pen.cb((14.6, 13.0), (15.0, 13.4), (15.0, 14.0));
            pen.ln(15.0, 21.0);
            pen.stroke();
        }
        Icon::Compass => {
            pen.circle(12.0, 12.0, 9.0);
            pen.poly_fill(&[(16.2, 7.8), (13.9, 13.9), (10.1, 16.0), (7.8, 10.1), (13.9, 7.8)]);
        }
        Icon::Library => {
            pen.mv(5.0, 3.5);
            pen.ln(5.0, 20.5);
            pen.stroke();
            pen.mv(9.5, 3.5);
            pen.ln(9.5, 20.5);
            pen.stroke();
            pen.mv(14.0, 4.6);
            pen.ln(14.0, 20.0);
            pen.stroke();
            pen.mv(18.4, 5.8);
            pen.ln(18.4, 20.0);
            pen.stroke();
        }
        Icon::Trash => {
            pen.mv(4.0, 6.5);
            pen.ln(20.0, 6.5);
            pen.stroke();
            pen.mv(9.0, 6.5);
            pen.ln(9.0, 3.6);
            pen.ln(15.0, 3.6);
            pen.ln(15.0, 6.5);
            pen.stroke();
            pen.mv(6.5, 6.5);
            pen.ln(6.5, 19.6);
            pen.cb((6.5, 20.4), (7.1, 21.0), (7.9, 21.0));
            pen.ln(16.1, 21.0);
            pen.cb((16.9, 21.0), (17.5, 20.4), (17.5, 19.6));
            pen.ln(17.5, 6.5);
            pen.stroke();
            pen.mv(10.5, 10.5);
            pen.ln(10.5, 17.0);
            pen.stroke();
            pen.mv(13.5, 10.5);
            pen.ln(13.5, 17.0);
            pen.stroke();
        }
        Icon::Plus => {
            pen.mv(12.0, 5.0);
            pen.ln(12.0, 19.0);
            pen.stroke();
            pen.mv(5.0, 12.0);
            pen.ln(19.0, 12.0);
            pen.stroke();
        }
        Icon::Minimize => {
            pen.mv(5.0, 12.0);
            pen.ln(19.0, 12.0);
            pen.stroke();
        }
    }
}

pub fn icon(ui: &mut Ui, kind: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    paint_icon(ui.painter(), kind, rect.center(), size, color);
    resp
}

/// Square hit target with the glyph painted dead centre (32 px box for the
/// 18 px glyphs in the player bar, matching the Electron `.aw-icon-btn`).
pub fn icon_button(ui: &mut Ui, palette: &Palette, kind: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat((size + 14.0).max(28.0)), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().circle_filled(rect.center(), rect.width() * 0.5 - 2.0, palette.bg_hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    paint_icon(ui.painter(), kind, rect.center(), size, color);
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
    paint_icon(ui.painter(), kind, rect.center(), 17.0, tint);
    resp
}

pub fn mini_button(ui: &mut Ui, palette: &Palette, label: &str, primary: bool) -> Response {
    let font = bold(13.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), palette.text);
    let size = Vec2::new(galley.size().x + 28.0, 34.0);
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

struct Pen<'a> {
    painter: &'a egui::Painter,
    at: &'a dyn Fn(f32, f32) -> Pos2,
    color: Color32,
    stroke: Stroke,
    pts: Vec<Pos2>,
    scale: f32,
}

impl<'a> Pen<'a> {
    fn mv(&mut self, x: f32, y: f32) {
        self.stroke_now();
        self.pts.push((self.at)(x, y));
    }

    fn ln(&mut self, x: f32, y: f32) {
        self.pts.push((self.at)(x, y));
    }

    /// Cubic bezier through two control points, tessellated to a polyline.
    fn cb(&mut self, c1: (f32, f32), c2: (f32, f32), end: (f32, f32)) {
        let Some(start) = self.pts.last().copied() else { return };
        let p0 = start;
        let p1 = (self.at)(c1.0, c1.1);
        let p2 = (self.at)(c2.0, c2.1);
        let p3 = (self.at)(end.0, end.1);
        let steps = 12;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let x = u * u * u * p0.x + 3.0 * u * u * t * p1.x + 3.0 * u * t * t * p2.x + t * t * t * p3.x;
            let y = u * u * u * p0.y + 3.0 * u * u * t * p1.y + 3.0 * u * t * t * p2.y + t * t * t * p3.y;
            self.pts.push(Pos2::new(x, y));
        }
    }

    fn stroke_now(&mut self) {
        if self.pts.len() > 1 {
            self.painter.add(egui::Shape::line(std::mem::take(&mut self.pts), self.stroke));
        }
        self.pts.clear();
    }

    fn stroke(&mut self) {
        self.stroke_now();
    }

    fn dot(&mut self, x: f32, y: f32, r: f32) {
        self.stroke_now();
        self.painter.circle_filled((self.at)(x, y), r * self.scale, self.color);
    }

    fn circle_filled(&mut self, x: f32, y: f32, r: f32) {
        self.stroke_now();
        self.painter.circle_filled((self.at)(x, y), r * self.scale, self.color);
    }

    fn circle(&mut self, x: f32, y: f32, r: f32) {
        self.stroke_now();
        self.painter.circle_stroke((self.at)(x, y), r * self.scale, self.stroke);
    }

    fn round_bar(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.stroke_now();
        let min = (self.at)(x, y);
        let rect = Rect::from_min_size(min, Vec2::new(w * self.scale, h * self.scale));
        self.painter
            .rect_filled(rect, CornerRadius::same((w.min(h) * 0.5 * self.scale) as u8), self.color);
    }

    fn round_rect_outline(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.stroke_now();
        let min = (self.at)(x, y);
        let rect = Rect::from_min_size(min, Vec2::new(w * self.scale, h * self.scale));
        self.painter.rect_stroke(
            rect,
            CornerRadius::same((r * self.scale) as u8),
            self.stroke,
            egui::StrokeKind::Middle,
        );
    }

    fn poly_fill(&mut self, pts: &[(f32, f32)]) {
        self.stroke_now();
        let path: Vec<Pos2> = pts.iter().map(|(x, y)| (self.at)(*x, *y)).collect();
        self.painter
            .add(egui::Shape::convex_polygon(path, self.color, Stroke::NONE));
    }

    fn heart(&mut self, filled: bool) {
        if filled {
            self.stroke_now();
            let (l, r, t) = ((self.at)(8.2, 8.8), (self.at)(15.8, 8.8), (self.at)(12.0, 20.6));
            let rad = 5.15 * self.scale;
            self.painter.circle_filled(l, rad, self.color);
            self.painter.circle_filled(r, rad, self.color);
            self.painter.add(egui::Shape::convex_polygon(
                vec![(self.at)(3.6, 10.6), (self.at)(20.4, 10.6), t],
                self.color,
                Stroke::NONE,
            ));
            return;
        }
        self.mv(12.0, 20.4);
        // left lobe
        self.cb((10.6, 19.2), (3.0, 14.2), (3.0, 8.9));
        self.cb((3.0, 5.9), (5.4, 3.6), (8.3, 3.6));
        self.cb((10.2, 3.6), (11.4, 4.6), (12.0, 5.6));
        // right lobe
        self.cb((12.6, 4.6), (13.8, 3.6), (15.7, 3.6));
        self.cb((18.6, 3.6), (21.0, 5.9), (21.0, 8.9));
        self.cb((21.0, 14.2), (13.4, 19.2), (12.0, 20.4));
        self.stroke();
    }

}

// ---------------------------------------------------------------- widgets

pub fn chip(ui: &mut Ui, palette: &Palette, text: &str, selected: bool) -> Response {
    let font = regular(13.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, palette.text);
    let size = Vec2::new(galley.size().x + 28.0, 36.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if selected {
        palette.brand
    } else if resp.hovered() {
        palette.bg_hover
    } else {
        palette.bg_raise
    };
    ui.painter().rect_filled(rect, CornerRadius::same(18), bg);
    if !selected {
        let stroke = if resp.hovered() { palette.brand } else { palette.border };
        ui.painter().rect_stroke(rect, CornerRadius::same(18), Stroke::new(1.0_f32, stroke), egui::StrokeKind::Inside);
    }
    ui.painter().galley(
        rect.center() - galley.size() / 2.0,
        galley,
        if selected { Color32::WHITE } else { palette.text },
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

// Search-result tabs in the Electron shell: 8px radius, white when active.
pub fn pill(ui: &mut Ui, palette: &Palette, text: &str, selected: bool) -> Response {
    let font = bold(13.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, palette.text);
    let size = Vec2::new(galley.size().x + 32.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let (bg, fg, border) = if selected {
        (Color32::WHITE, palette.bg_base, Color32::WHITE)
    } else if resp.hovered() {
        (palette.bg_hover, palette.text, palette.border)
    } else {
        (palette.bg_raise, palette.text, palette.border)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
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

pub fn progress_bar(ui: &mut Ui, palette: &Palette, value: f32, width: f32, height: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height.max(14.0)), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), height));
    ui.painter().rect_filled(track, CornerRadius::same(4), palette.track);
    let v = value.clamp(0.0, 1.0);
    let filled = Rect::from_min_size(track.min, Vec2::new(track.width() * v, track.height()));
    ui.painter().rect_filled(filled, CornerRadius::same(4), palette.brand);
    if resp.hovered() || resp.dragged() {
        ui.painter().circle_filled(
            Pos2::new(track.left() + track.width() * v, track.center().y),
            height * 0.55,
            palette.text,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub struct RowAction {
    pub play: bool,
    pub menu: bool,
}

pub struct RowState {
    pub playing: bool,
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
    let mut action = RowAction { play: false, menu: false };
    let height = 60.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    if state.playing || resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), palette.bg_raise);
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
    ui.painter().text(
        Pos2::new(text_left, rect.center().y - 9.0),
        Align2::LEFT_CENTER,
        truncate(item.title(), ((right_pad - text_left) / 7.4) as usize),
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

    // Right edge: time always, replaced by the menu affordance on hover so the
    // column never leaves a hole and the badge stays aligned with it.
    let dur = item.duration_label();
    if !resp.hovered() && !dur.is_empty() {
        ui.painter().text(
            Pos2::new(right_pad, rect.center().y),
            Align2::RIGHT_CENTER,
            dur,
            regular(12.5),
            palette.text_dim,
        );
    }
    let badge_at = Pos2::new(right_pad - 46.0, rect.center().y);
    if state.saved.is_some() {
        let r = Rect::from_center_size(badge_at, Vec2::splat(20.0));
        paint_icon(ui.painter(), Icon::Download, r.center(), 15.0, palette.brand);
    } else if state.liked && !resp.hovered() {
        let r = Rect::from_center_size(badge_at, Vec2::splat(20.0));
        paint_icon(ui.painter(), Icon::HeartFilled, r.center(), 15.0, palette.brand);
    }
    if resp.hovered() {
        let r = Rect::from_center_size(Pos2::new(right_pad - 6.0, rect.center().y), Vec2::splat(30.0));
        let hit = ui.interact(r, ui.id().with(("row-menu", rect.top() as i32)), Sense::click());
        if hit.hovered() {
            ui.painter().circle_filled(r.center(), 15.0, palette.bg_hover);
        }
        paint_icon(ui.painter(), Icon::Dots, r.center(), 18.0, palette.text_dim);
        if hit.clicked() {
            action.menu = true;
        }
        let pr = Rect::from_center_size(art_rect.center(), Vec2::splat(art_size));
        ui.painter().rect_filled(pr, CornerRadius::same(5), Color32::from_black_alpha(120));
        paint_icon(ui.painter(), Icon::Play, pr.center(), 20.0, Color32::WHITE);
        if ui.interact(pr, ui.id().with(("row-play", rect.top() as i32)), Sense::click()).clicked() {
            action.play = true;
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
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let fab = Rect::from_center_size(
            Pos2::new(art_rect.right() - 28.0, art_rect.bottom() - 30.0),
            Vec2::splat(44.0),
        );
        ui.painter().circle_filled(fab.center(), 22.0, palette.brand);
        paint_icon(ui.painter(), Icon::Play, fab.center(), 20.0, Color32::WHITE);
    }
    resp.clicked()
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max.max(8) {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.max(8) - 1).collect();
        format!("{cut}…")
    }
}
