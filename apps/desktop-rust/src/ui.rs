// Drawing primitives for the native shell: vector icons, artwork thumbnails,
// progress/volume bars, chips and list rows. Everything is painted from the
// active palette, so theme swaps repaint every widget.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextureHandle,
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
    let tex = art.texture(ui.ctx(), jobs, url);
    match tex {
        Some(tex) => {
            egui::Image::new(&tex).corner_radius(CornerRadius::same(rounding)).paint_at(ui, rect);
        }
        None => {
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

pub fn icon(ui: &mut Ui, kind: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let p = ui.painter();
    let c = rect.center();
    let r = size * 0.5;
    let stroke = Stroke::new((size * 0.09).max(1.4), color);
    let fill = color;
    match kind {
        Icon::Play => {
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x - r * 0.42, c.y - r * 0.62),
                    Pos2::new(c.x - r * 0.42, c.y + r * 0.62),
                    Pos2::new(c.x + r * 0.62, c.y),
                ],
                fill,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            let w = r * 0.26;
            p.rect_filled(Rect::from_center_size(Pos2::new(c.x - r * 0.3, c.y), Vec2::new(w, r * 1.24)), 2, fill);
            p.rect_filled(Rect::from_center_size(Pos2::new(c.x + r * 0.3, c.y), Vec2::new(w, r * 1.24)), 2, fill);
        }
        Icon::Prev | Icon::Next => {
            let dir = if kind == Icon::Next { 1.0 } else { -1.0 };
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x - dir * r * 0.55, c.y - r * 0.6),
                    Pos2::new(c.x - dir * r * 0.55, c.y + r * 0.6),
                    Pos2::new(c.x + dir * r * 0.6, c.y),
                ],
                fill,
                Stroke::NONE,
            ));
            p.rect_filled(
                Rect::from_center_size(Pos2::new(c.x + dir * r * 0.68, c.y), Vec2::new(r * 0.16, r * 1.1)),
                1,
                fill,
            );
        }
        Icon::Heart | Icon::HeartFilled => {
            let filled = kind == Icon::HeartFilled;
            let mut pts: Vec<Pos2> = Vec::new();
            let steps = 48;
            for i in 0..steps {
                let t = i as f32 / steps as f32 * std::f32::consts::TAU;
                let x = 16.0 * t.sin().powi(3);
                let y = -(13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos());
                pts.push(Pos2::new(c.x + x / 20.0 * r, c.y + y / 20.0 * r));
            }
            if filled {
                p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
            } else {
                p.add(egui::Shape::closed_line(pts, stroke));
            }
        }
        Icon::Download => {
            p.line_segment([Pos2::new(c.x, c.y - r * 0.6), Pos2::new(c.x, c.y + r * 0.2)], stroke);
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x - r * 0.34, c.y + r * 0.06),
                    Pos2::new(c.x + r * 0.34, c.y + r * 0.06),
                    Pos2::new(c.x, c.y + r * 0.5),
                ],
                color,
                Stroke::NONE,
            ));
            p.line_segment(
                [Pos2::new(c.x - r * 0.5, c.y + r * 0.7), Pos2::new(c.x + r * 0.5, c.y + r * 0.7)],
                stroke,
            );
        }
        Icon::Dots => {
            for dx in [-0.42f32, 0.0, 0.42] {
                p.circle_filled(Pos2::new(c.x + dx * r, c.y), size * 0.075, color);
            }
        }
        Icon::Search => {
            p.circle_stroke(Pos2::new(c.x - r * 0.12, c.y - r * 0.12), r * 0.52, stroke);
            p.line_segment(
                [Pos2::new(c.x + r * 0.28, c.y + r * 0.28), Pos2::new(c.x + r * 0.62, c.y + r * 0.62)],
                stroke,
            );
        }
        Icon::Shuffle => {
            p.line_segment([Pos2::new(c.x - r * 0.6, c.y - r * 0.4), Pos2::new(c.x + r * 0.1, c.y + r * 0.4)], stroke);
            p.line_segment([Pos2::new(c.x - r * 0.6, c.y + r * 0.4), Pos2::new(c.x + r * 0.1, c.y - r * 0.4)], stroke);
            p.line_segment([Pos2::new(c.x + r * 0.1, c.y - r * 0.4), Pos2::new(c.x + r * 0.55, c.y - r * 0.4)], stroke);
            p.line_segment([Pos2::new(c.x + r * 0.1, c.y + r * 0.4), Pos2::new(c.x + r * 0.55, c.y + r * 0.4)], stroke);
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x + r * 0.5, c.y - r * 0.56),
                    Pos2::new(c.x + r * 0.5, c.y - r * 0.24),
                    Pos2::new(c.x + r * 0.76, c.y - r * 0.4),
                ],
                color,
                Stroke::NONE,
            ));
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x + r * 0.5, c.y + r * 0.24),
                    Pos2::new(c.x + r * 0.5, c.y + r * 0.56),
                    Pos2::new(c.x + r * 0.76, c.y + r * 0.4),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Repeat => {
            let rr = egui::Rect::from_center_size(c, Vec2::new(r * 1.25, r * 1.0));
            p.rect_stroke(rr, 4, stroke, StrokeKind::Middle);
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(rr.right() - r * 0.1, rr.top() - r * 0.22),
                    Pos2::new(rr.right() - r * 0.1, rr.top() + r * 0.22),
                    Pos2::new(rr.right() - r * 0.42, rr.top()),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Volume | Icon::VolumeMute => {
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x - r * 0.55, c.y - r * 0.22),
                    Pos2::new(c.x - r * 0.25, c.y - r * 0.22),
                    Pos2::new(c.x + r * 0.05, c.y - r * 0.5),
                    Pos2::new(c.x + r * 0.05, c.y + r * 0.5),
                    Pos2::new(c.x - r * 0.25, c.y + r * 0.22),
                    Pos2::new(c.x - r * 0.55, c.y + r * 0.22),
                ],
                color,
                Stroke::NONE,
            ));
            if kind == Icon::VolumeMute {
                p.line_segment(
                    [Pos2::new(c.x + r * 0.25, c.y - r * 0.25), Pos2::new(c.x + r * 0.7, c.y + r * 0.25)],
                    stroke,
                );
                p.line_segment(
                    [Pos2::new(c.x + r * 0.7, c.y - r * 0.25), Pos2::new(c.x + r * 0.25, c.y + r * 0.25)],
                    stroke,
                );
            } else {
                p.circle_stroke(Pos2::new(c.x, c.y), r * 0.62, stroke);
            }
        }
        Icon::Lyrics => {
            p.line_segment([Pos2::new(c.x - r * 0.55, c.y - r * 0.35), Pos2::new(c.x + r * 0.2, c.y - r * 0.35)], stroke);
            p.line_segment([Pos2::new(c.x - r * 0.55, c.y), Pos2::new(c.x + r * 0.5, c.y)], stroke);
            p.line_segment([Pos2::new(c.x - r * 0.55, c.y + r * 0.35), Pos2::new(c.x + r * 0.05, c.y + r * 0.35)], stroke);
        }
        Icon::Queue => {
            for i in 0..3 {
                let y = c.y - r * 0.4 + i as f32 * r * 0.4;
                p.line_segment([Pos2::new(c.x - r * 0.55, y), Pos2::new(c.x + r * 0.35, y)], stroke);
            }
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x + r * 0.28, c.y - r * 0.08),
                    Pos2::new(c.x + r * 0.28, c.y + r * 0.4),
                    Pos2::new(c.x + r * 0.66, c.y + r * 0.16),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Back => {
            p.line_segment([Pos2::new(c.x + r * 0.3, c.y - r * 0.45), Pos2::new(c.x - r * 0.3, c.y)], stroke);
            p.line_segment([Pos2::new(c.x - r * 0.3, c.y), Pos2::new(c.x + r * 0.3, c.y + r * 0.45)], stroke);
        }
        Icon::Close => {
            p.line_segment([Pos2::new(c.x - r * 0.32, c.y - r * 0.32), Pos2::new(c.x + r * 0.32, c.y + r * 0.32)], stroke);
            p.line_segment([Pos2::new(c.x + r * 0.32, c.y - r * 0.32), Pos2::new(c.x - r * 0.32, c.y + r * 0.32)], stroke);
        }
        Icon::Phone => {
            let body = Rect::from_center_size(c, Vec2::new(r * 0.86, r * 1.4));
            p.rect_stroke(body, CornerRadius::same(3), stroke, egui::StrokeKind::Middle);
            p.line_segment(
                [Pos2::new(c.x - r * 0.14, body.bottom() - r * 0.16), Pos2::new(c.x + r * 0.14, body.bottom() - r * 0.16)],
                stroke,
            );
        }
        Icon::ChevronRight => {
            p.line_segment([Pos2::new(c.x - r * 0.3, c.y - r * 0.45), Pos2::new(c.x + r * 0.3, c.y)], stroke);
            p.line_segment([Pos2::new(c.x + r * 0.3, c.y), Pos2::new(c.x - r * 0.3, c.y + r * 0.45)], stroke);
        }
        Icon::Home => {
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x - r * 0.6, c.y),
                    Pos2::new(c.x, c.y - r * 0.55),
                    Pos2::new(c.x + r * 0.6, c.y),
                    Pos2::new(c.x + r * 0.6, c.y + r * 0.55),
                    Pos2::new(c.x - r * 0.6, c.y + r * 0.55),
                ],
                Color32::TRANSPARENT,
                stroke,
            ));
        }
        Icon::Compass => {
            p.circle_stroke(c, r * 0.62, stroke);
            p.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(c.x - r * 0.2, c.y - r * 0.2),
                    Pos2::new(c.x + r * 0.34, c.y),
                    Pos2::new(c.x - r * 0.2, c.y + r * 0.2),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Library => {
            p.line_segment([Pos2::new(c.x - r * 0.55, c.y - r * 0.55), Pos2::new(c.x - r * 0.55, c.y + r * 0.55)], stroke);
            p.line_segment([Pos2::new(c.x - r * 0.2, c.y - r * 0.55), Pos2::new(c.x - r * 0.2, c.y + r * 0.55)], stroke);
            p.line_segment([Pos2::new(c.x + r * 0.15, c.y - r * 0.4), Pos2::new(c.x + r * 0.6, c.y - r * 0.55)], stroke);
            p.line_segment([Pos2::new(c.x + r * 0.15, c.y + r * 0.4), Pos2::new(c.x + r * 0.6, c.y + r * 0.55)], stroke);
        }
        Icon::Trash => {
            p.rect_stroke(Rect::from_center_size(c, Vec2::new(r * 0.9, r * 1.0)), 2, stroke, StrokeKind::Middle);
            p.line_segment([Pos2::new(c.x - r * 0.6, c.y - r * 0.55), Pos2::new(c.x + r * 0.6, c.y - r * 0.55)], stroke);
            p.line_segment([Pos2::new(c.x, c.y - r * 0.55), Pos2::new(c.x, c.y + r * 0.55)], stroke);
        }
        Icon::Plus => {
            p.line_segment([Pos2::new(c.x - r * 0.5, c.y), Pos2::new(c.x + r * 0.5, c.y)], stroke);
            p.line_segment([Pos2::new(c.x, c.y - r * 0.5), Pos2::new(c.x, c.y + r * 0.5)], stroke);
        }
        Icon::Minimize => {
            p.line_segment([Pos2::new(c.x - r * 0.5, c.y), Pos2::new(c.x + r * 0.5, c.y)], stroke);
        }
    }
    resp
}

pub fn icon_button(ui: &mut Ui, palette: &Palette, kind: Icon, size: f32, tint: Color32) -> Response {
    let resp = icon(ui, kind, size, tint);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let _ = palette;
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
    let tint = if enabled { if hovered { palette.text } else { palette.text_dim } } else { palette.border };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    icon(&mut child, kind, 17.0, tint);
    if !enabled {
        resp.clone()
    } else {
        resp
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

    let dur = item.duration_label();
    if !dur.is_empty() {
        ui.painter().text(
            Pos2::new(right_pad - 26.0, rect.center().y),
            Align2::RIGHT_CENTER,
            dur,
            regular(12.5),
            palette.text_dim,
        );
    }
    if state.saved.is_some() {
        let r = Rect::from_center_size(Pos2::new(right_pad - 62.0, rect.center().y), Vec2::splat(24.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        icon(&mut child, Icon::Download, 15.0, palette.brand);
    }
    if state.liked && !resp.hovered() {
        let r = Rect::from_center_size(Pos2::new(right_pad - 62.0, rect.center().y), Vec2::splat(24.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        icon(&mut child, Icon::HeartFilled, 15.0, palette.brand);
    }
    if resp.hovered() {
        let r = Rect::from_center_size(Pos2::new(rect.right() - 26.0, rect.center().y), Vec2::splat(28.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        if icon_button(&mut child, palette, Icon::Dots, 18.0, palette.text_dim).clicked() {
            action.menu = true;
        }
        let pr = Rect::from_center_size(art_rect.center(), Vec2::splat(art_size));
        ui.painter().rect_filled(pr, CornerRadius::same(5), Color32::from_black_alpha(140));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(pr.shrink(9.0)));
        if icon(&mut child, Icon::Play, art_size - 18.0, Color32::WHITE).clicked() {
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
        Pos2::new(rect.left() + pad, art_rect.bottom() + 22.0),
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
        Pos2::new(rect.left() + pad, art_rect.bottom() + 43.0),
        Align2::LEFT_CENTER,
        truncate(&sub, ((width - pad * 2.0) / 6.8) as usize),
        regular(13.0),
        palette.text_dim,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let fab = Rect::from_center_size(
            Pos2::new(art_rect.right() - 20.0, art_rect.bottom() - 20.0),
            Vec2::splat(40.0),
        );
        ui.painter().circle_filled(fab.center(), 20.0, palette.brand);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(fab));
        icon(&mut child, Icon::Play, 18.0, Color32::WHITE);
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
