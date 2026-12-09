// Icons are the reference bundle's own lucide drawings, rasterised by resvg from
// the same SVG the Electron build shipped. One 72 px texture per glyph, tinted
// and scaled at draw time, so every icon lands on the pixel grid instead of
// being reconstructed by hand.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions, Vec2};

const RASTER: u32 = 48;
const STROKE: &str = "#fff";

fn svgs() -> &'static HashMap<String, String> {
    static SET: OnceLock<HashMap<String, String>> = OnceLock::new();
    SET.get_or_init(|| {
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("../assets/icons.json")).unwrap_or(serde_json::Value::Null);
        let mut out = HashMap::new();
        let Some(map) = raw.as_object() else { return out };
        for (name, shapes) in map {
            let Some(shapes) = shapes.as_array() else { continue };
            let mut body = String::new();
            for shape in shapes {
                let Some(pair) = shape.as_array() else { continue };
                let (Some(tag), Some(attrs)) = (pair.first().and_then(|v| v.as_str()), pair.get(1)) else { continue };
                let Some(attrs) = attrs.as_object() else { continue };
                let mut rendered = String::new();
                for (key, value) in attrs {
                    if key == "key" {
                        continue;
                    }
                    let Some(text) = value.as_str() else { continue };
                    rendered.push_str(&format!(" {key}=\"{text}\""));
                }
                body.push_str(&format!("<{tag}{rendered}/>"));
            }
            if body.is_empty() {
                continue;
            }
            out.insert(
                name.clone(),
                format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" \
                     fill=\"none\" stroke=\"{STROKE}\" stroke-width=\"2\" stroke-linecap=\"round\" \
                     stroke-linejoin=\"round\">{body}</svg>"
                ),
            );
        }
        out
    })
}

fn rasterise(name: &str) -> Option<ColorImage> {
    // `heart-fill` and friends: the same drawing, painted solid like the
    // reference's filled lucide variants instead of an outline.
    let (base, weight) = match name.split_once('#') {
        Some((base, weight)) => (base, weight.parse::<f32>().unwrap_or(2.0)),
        None => (name, 2.0),
    };
    let (base, filled) = match base.strip_suffix("-fill") {
        Some(base) => (base, true),
        None => (base, false),
    };
    let source = svgs().get(base)?;
    let source = &if filled {
        source
            .replace("fill=\"none\"", "fill=\"#fff\"")
            .replace("stroke=\"#fff\"", "stroke=\"none\"")
    } else {
        source.clone()
    };
    let source = &source.replace("stroke-width=\"2\"", &format!("stroke-width=\"{weight}\""));
    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(source, &opt, &resvg::usvg::Resolvers::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(RASTER, RASTER)?;
    let scale = RASTER as f32 / 24.0;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let size = [RASTER as usize, RASTER as usize];
    Some(ColorImage::from_rgba_premultiplied(size, pixmap.data()))
}

fn cache() -> &'static Mutex<HashMap<String, TextureHandle>> {
    static CACHE: OnceLock<Mutex<HashMap<String, TextureHandle>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn texture(ctx: &egui::Context, name: &str) -> Option<TextureHandle> {
    {
        let map = cache().lock().ok()?;
        if let Some(hit) = map.get(name) {
            return Some(hit.clone());
        }
    }
    let image = rasterise(name)?;
    let handle = ctx.load_texture(format!("icon:{name}"), image, TextureOptions::LINEAR);
    cache().lock().ok()?.insert(name.to_string(), handle.clone());
    Some(handle)
}

/// Paints one glyph centred on `center` at `size` logical points, tinted.
pub fn paint(painter: &egui::Painter, name: &str, center: Pos2, size: f32, tint: Color32) {
    let Some(handle) = texture(painter.ctx(), name) else { return };
    let rect = Rect::from_center_size(center, Vec2::splat(size));
    painter.image(
        handle.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        tint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_rasterises_with_ink() {
        let names: Vec<String> = svgs().keys().cloned().collect();
        assert!(names.len() >= 40, "expected the whole reference set, got {}", names.len());
        for name in names.into_iter().chain(["audio-lines#2.5".to_string(), "heart-fill".to_string()]) {
            let image = rasterise(&name).unwrap_or_else(|| panic!("{name} failed to rasterise"));
            assert_eq!([image.size[0], image.size[1]], [RASTER as usize, RASTER as usize]);
            let ink = image.pixels.iter().filter(|p| p.a() > 8).count();
            assert!(ink > 60, "{name} painted only {ink} pixels");
        }
    }
}
