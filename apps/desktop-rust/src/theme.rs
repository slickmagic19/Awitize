// Brand tokens ported 1:1 from apps/desktop/src/tokens.css — every surface
// colour lives here so a palette swap repaints the whole app.

use eframe::egui::{self, Color32};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeId {
    Awitize,
    Aurora,
    Midnight,
    Sunset,
    Forest,
    Rose,
    Mono,
    Amoled,
    Spotify,
    Youtube,
    Soundcloud,
}

impl ThemeId {
    pub const ALL: [ThemeId; 11] = [
        Self::Awitize,
        Self::Aurora,
        Self::Midnight,
        Self::Sunset,
        Self::Forest,
        Self::Rose,
        Self::Mono,
        Self::Amoled,
        Self::Spotify,
        Self::Youtube,
        Self::Soundcloud,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Awitize => "awitize",
            Self::Aurora => "aurora",
            Self::Midnight => "midnight",
            Self::Sunset => "sunset",
            Self::Forest => "forest",
            Self::Rose => "rose",
            Self::Mono => "mono",
            Self::Amoled => "amoled",
            Self::Spotify => "spotify",
            Self::Youtube => "youtube",
            Self::Soundcloud => "soundcloud",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Awitize => "Awitize",
            Self::Aurora => "Aurora",
            Self::Midnight => "Midnight",
            Self::Sunset => "Sunset",
            Self::Forest => "Forest",
            Self::Rose => "Rosé",
            Self::Mono => "Mono",
            Self::Amoled => "AMOLED",
            Self::Spotify => "Spotify",
            Self::Youtube => "YouTube",
            Self::Soundcloud => "SoundCloud",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Self::Awitize => "The house blue",
            Self::Aurora => "Teal after dark",
            Self::Midnight => "Violet night",
            Self::Sunset => "Warm dusk",
            Self::Forest => "Deep green",
            Self::Rose => "Pink glow",
            Self::Mono => "Grey scale",
            Self::Amoled => "True black",
            Self::Spotify => "Green on black",
            Self::Youtube => "Red on black",
            Self::Soundcloud => "Orange ember",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|t| t.key() == key)
            .unwrap_or(Self::Awitize)
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// How a theme treats its surfaces. Colour alone is not a theme: the surface,
/// the corner radius and the ambient wash are what make a pack feel different.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    /// Solid card, hairline border — the reference look.
    Flat,
    /// Slightly lifted card with a top highlight.
    Soft,
    /// Translucent card that lets the ambient wash through.
    Glass,
}

impl Surface {
    pub fn label(self) -> &'static str {
        match self {
            Surface::Flat => "Flat",
            Surface::Soft => "Soft",
            Surface::Glass => "Glass",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg_base: Color32,
    pub bg_raise: Color32,
    pub bg_hover: Color32,
    pub bg_panel: Color32,
    pub elev: Color32,
    pub art_bg: Color32,
    pub brand: Color32,
    pub brand_hover: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub danger: Color32,
    pub border: Color32,
    pub track: Color32,
    /// Ambient wash tinted behind the content; transparent means none.
    pub glow: Color32,
    pub surface: Surface,
    /// Card corner radius for this pack.
    pub radius: u8,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub fn palette(id: ThemeId) -> Palette {
    match id {
        ThemeId::Awitize => Palette {
            bg_base: rgb(0x0B1020),
            bg_raise: rgb(0x121A30),
            bg_hover: rgb(0x1A2440),
            bg_panel: rgb(0x0D1428),
            elev: rgb(0x16203A),
            art_bg: rgb(0x0E1530),
            brand: rgb(0x2E7CF6),
            brand_hover: rgb(0x4B93FF),
            text: rgb(0xF2F5FF),
            text_dim: rgb(0x9AA6C4),
            danger: rgb(0xF62E5C),
            border: Color32::from_rgba_unmultiplied(148, 175, 255, 30),
            track: rgb(0x26314F),
            glow: rgb(0x2E7CF6),
            surface: Surface::Soft,
            radius: 12,
        },
        ThemeId::Aurora => Palette {
            bg_base: rgb(0x08131A),
            bg_raise: rgb(0x0E1D26),
            bg_hover: rgb(0x152B36),
            bg_panel: rgb(0x0A171F),
            elev: rgb(0x123040),
            art_bg: rgb(0x0B1922),
            brand: rgb(0x2BE0C8),
            brand_hover: rgb(0x6BF0DE),
            text: rgb(0xECFFF9),
            text_dim: rgb(0x8FB3AE),
            danger: rgb(0xFF5C7A),
            border: Color32::from_rgba_unmultiplied(120, 240, 220, 32),
            track: rgb(0x1E3B45),
            glow: rgb(0x2BE0C8),
            surface: Surface::Glass,
            radius: 16,
        },
        ThemeId::Midnight => Palette {
            bg_base: rgb(0x0A0918),
            bg_raise: rgb(0x121029),
            bg_hover: rgb(0x1B1838),
            bg_panel: rgb(0x0C0B1E),
            elev: rgb(0x181534),
            art_bg: rgb(0x0D0C20),
            brand: rgb(0x8B5CFF),
            brand_hover: rgb(0xB388FF),
            text: rgb(0xF1EDFF),
            text_dim: rgb(0xA198C9),
            danger: rgb(0xFF4D7C),
            border: Color32::from_rgba_unmultiplied(150, 120, 255, 32),
            track: rgb(0x2A2450),
            glow: rgb(0x8B5CFF),
            surface: Surface::Soft,
            radius: 14,
        },
        ThemeId::Sunset => Palette {
            bg_base: rgb(0x170D12),
            bg_raise: rgb(0x221318),
            bg_hover: rgb(0x301B21),
            bg_panel: rgb(0x1B0F15),
            elev: rgb(0x2A181E),
            art_bg: rgb(0x191016),
            brand: rgb(0xFF7A45),
            brand_hover: rgb(0xFFA46B),
            text: rgb(0xFFF3EC),
            text_dim: rgb(0xBFA294),
            danger: rgb(0xFF4D6D),
            border: Color32::from_rgba_unmultiplied(255, 160, 120, 32),
            track: rgb(0x3E2620),
            glow: rgb(0xFF7A45),
            surface: Surface::Flat,
            radius: 8,
        },
        ThemeId::Forest => Palette {
            bg_base: rgb(0x08120E),
            bg_raise: rgb(0x0F1C16),
            bg_hover: rgb(0x17291F),
            bg_panel: rgb(0x0A1611),
            elev: rgb(0x14251C),
            art_bg: rgb(0x0A1712),
            brand: rgb(0x3DDC84),
            brand_hover: rgb(0x74EEAA),
            text: rgb(0xECFFF2),
            text_dim: rgb(0x8FB6A0),
            danger: rgb(0xFF5C5C),
            border: Color32::from_rgba_unmultiplied(120, 230, 170, 30),
            track: rgb(0x22402F),
            glow: rgb(0x3DDC84),
            surface: Surface::Soft,
            radius: 10,
        },
        ThemeId::Rose => Palette {
            bg_base: rgb(0x140C11),
            bg_raise: rgb(0x1F121A),
            bg_hover: rgb(0x2C1924),
            bg_panel: rgb(0x180E14),
            elev: rgb(0x271521),
            art_bg: rgb(0x160D13),
            brand: rgb(0xFF5C8A),
            brand_hover: rgb(0xFF8CAD),
            text: rgb(0xFFEFF4),
            text_dim: rgb(0xC298A9),
            danger: rgb(0xFF3B5C),
            border: Color32::from_rgba_unmultiplied(255, 130, 165, 32),
            track: rgb(0x3A2130),
            glow: rgb(0xFF5C8A),
            surface: Surface::Glass,
            radius: 18,
        },
        ThemeId::Mono => Palette {
            bg_base: rgb(0x101013),
            bg_raise: rgb(0x191A1F),
            bg_hover: rgb(0x24262C),
            bg_panel: rgb(0x121316),
            elev: rgb(0x212329),
            art_bg: rgb(0x121317),
            brand: rgb(0xE8E9EF),
            brand_hover: rgb(0xFFFFFF),
            text: rgb(0xF4F5F8),
            text_dim: rgb(0x9EA1AC),
            danger: rgb(0xFF6B6B),
            border: Color32::from_rgba_unmultiplied(230, 232, 240, 30),
            track: rgb(0x33363E),
            glow: rgb(0xE8E9EF),
            surface: Surface::Flat,
            radius: 6,
        },
        ThemeId::Amoled => Palette {
            bg_base: rgb(0x000000),
            bg_raise: rgb(0x0A0A0C),
            bg_hover: rgb(0x16161A),
            bg_panel: rgb(0x050506),
            elev: rgb(0x121216),
            art_bg: rgb(0x08080A),
            brand: rgb(0x00E5A0),
            brand_hover: rgb(0x4CFFC4),
            text: rgb(0xFFFFFF),
            text_dim: rgb(0x8E8E96),
            danger: rgb(0xFF4D5E),
            border: Color32::from_rgba_unmultiplied(255, 255, 255, 22),
            track: rgb(0x222228),
            glow: Color32::TRANSPARENT,
            surface: Surface::Flat,
            radius: 4,
        },
        ThemeId::Spotify => Palette {
            bg_base: rgb(0x121212),
            bg_raise: rgb(0x181818),
            bg_hover: rgb(0x282828),
            bg_panel: rgb(0x181818),
            elev: rgb(0x2A2A2A),
            art_bg: rgb(0x0A0A0A),
            brand: rgb(0x1DB954),
            brand_hover: rgb(0x1ED760),
            text: rgb(0xFFFFFF),
            text_dim: rgb(0xA7A7A7),
            danger: rgb(0xFF4D5E),
            border: Color32::from_rgba_unmultiplied(255, 255, 255, 26),
            track: rgb(0x4D4D4D),
            glow: rgb(0x1DB954),
            surface: Surface::Soft,
            radius: 8,
        },
        ThemeId::Youtube => Palette {
            bg_base: rgb(0x0F0F0F),
            bg_raise: rgb(0x1C1C1C),
            bg_hover: rgb(0x2E2E2E),
            bg_panel: rgb(0x171717),
            elev: rgb(0x282828),
            art_bg: rgb(0x111111),
            brand: rgb(0xFF0033),
            brand_hover: rgb(0xFF3D63),
            text: rgb(0xF1F1F1),
            text_dim: rgb(0xAAAAAA),
            danger: rgb(0xFF6060),
            border: Color32::from_rgba_unmultiplied(255, 255, 255, 38),
            track: rgb(0x3F3F3F),
            glow: rgb(0xFF0033),
            surface: Surface::Flat,
            radius: 8,
        },
        ThemeId::Soundcloud => Palette {
            bg_base: rgb(0x131317),
            bg_raise: rgb(0x1D1D22),
            bg_hover: rgb(0x27272E),
            bg_panel: rgb(0x17171C),
            elev: rgb(0x24242B),
            art_bg: rgb(0x101014),
            brand: rgb(0xFF5500),
            brand_hover: rgb(0xFF7A2E),
            text: rgb(0xFFFFFF),
            text_dim: rgb(0xA5A5AF),
            danger: rgb(0xFF4D4D),
            border: Color32::from_rgba_unmultiplied(255, 255, 255, 26),
            track: rgb(0x3A3A42),
            glow: rgb(0xFF5500),
            surface: Surface::Flat,
            radius: 10,
        },
    }
}

pub fn apply(ctx: &egui::Context, id: ThemeId) {
    let p = palette(id);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = p.bg_base;
    visuals.window_fill = p.bg_raise;
    visuals.extreme_bg_color = p.bg_panel;
    visuals.faint_bg_color = p.bg_raise;
    visuals.override_text_color = Some(p.text);
    visuals.widgets.noninteractive.bg_fill = p.bg_raise;
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, p.text_dim);
    visuals.widgets.inactive.bg_fill = p.bg_raise;
    visuals.widgets.inactive.weak_bg_fill = p.bg_raise;
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, p.text);
    visuals.widgets.hovered.bg_fill = p.bg_hover;
    visuals.widgets.hovered.weak_bg_fill = p.bg_hover;
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, p.text);
    visuals.widgets.active.bg_fill = p.elev;
    visuals.widgets.active.weak_bg_fill = p.elev;
    visuals.selection.bg_fill = p.brand.linear_multiply(0.45);
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, p.brand_hover);
    visuals.window_stroke = egui::Stroke::new(1.0_f32, p.border);
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, p.border);
    visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::NONE;
    visuals.widgets.active.bg_stroke = egui::Stroke::NONE;
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 8.0);
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(8);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);
    ctx.set_style(style);
}

// Segoe UI keeps the app looking native on Windows; falls back to egui's
// bundled faces when the system font is unavailable.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut loaded = false;
    for (name, path) in [
        ("segoe", "C:/Windows/Fonts/segoeui.ttf"),
        ("segoe-semibold", "C:/Windows/Fonts/seguisb.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(name.to_string(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, name.to_string());
            loaded = true;
        }
    }
    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/segoeuib.ttf") {
        fonts.font_data.insert(
            "segoe-bold".to_string(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts.families.insert(
            egui::FontFamily::Name("bold".into()),
            vec!["segoe-bold".to_string(), "segoe".to_string()],
        );
        loaded = true;
    }
    if loaded {
        ctx.set_fonts(fonts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_is_a_pack_not_just_a_palette() {
        let mut flat = 0;
        let mut soft = 0;
        let mut glass = 0;
        for id in ThemeId::ALL {
            let p = palette(id);
            assert!((4..=20).contains(&p.radius), "{id:?} has an odd radius {}", p.radius);
            match p.surface {
                Surface::Flat => flat += 1,
                Surface::Soft => soft += 1,
                Surface::Glass => glass += 1,
            }
            if id != ThemeId::Amoled {
                assert!(p.glow.a() > 0, "{id:?} paints no ambient wash");
            }
            assert!(!p.surface.label().is_empty());
        }
        assert!(flat > 0 && soft > 0 && glass > 0, "the packs must differ in surface, not only in hue");
    }

    #[test]
    fn themes_cycle_and_round_trip() {
        let mut t = ThemeId::Awitize;
        for _ in 0..ThemeId::ALL.len() {
            t = t.next();
        }
        assert_eq!(t, ThemeId::Awitize);
        for id in ThemeId::ALL {
            assert_eq!(ThemeId::from_key(id.key()), id);
        }
    }

    fn luminance(c: Color32) -> f32 {
        let f = |v: u8| {
            let s = v as f32 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn every_theme_stays_readable() {
        for id in ThemeId::ALL {
            let p = palette(id);
            assert!(
                contrast(p.text, p.bg_base) >= 7.0,
                "{} body text contrast {:.1}",
                id.label(),
                contrast(p.text, p.bg_base)
            );
            assert!(
                contrast(p.text_dim, p.bg_base) >= 4.5,
                "{} dim text contrast {:.1}",
                id.label(),
                contrast(p.text_dim, p.bg_base)
            );
            assert!(
                contrast(p.text, p.bg_raise) >= 6.0,
                "{} panel text contrast {:.1}",
                id.label(),
                contrast(p.text, p.bg_raise)
            );
            assert_ne!(p.brand, p.text_dim, "{} needs a visible accent", id.label());
        }
    }

    #[test]
    fn theme_keys_are_unique_and_parsable() {
        let mut keys: Vec<&str> = ThemeId::ALL.iter().map(|t| t.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), ThemeId::ALL.len());
        for id in ThemeId::ALL {
            assert_eq!(ThemeId::from_key(id.key()), id);
        }
    }

    #[test]
    fn brand_colours_match_tokens() {
        assert_eq!(palette(ThemeId::Awitize).brand, Color32::from_rgb(0x2E, 0x7C, 0xF6));
        assert_eq!(palette(ThemeId::Spotify).brand, Color32::from_rgb(0x1D, 0xB9, 0x54));
        assert_eq!(palette(ThemeId::Youtube).brand, Color32::from_rgb(0xFF, 0x00, 0x33));
        assert_eq!(palette(ThemeId::Soundcloud).brand, Color32::from_rgb(0xFF, 0x55, 0x00));
    }
}
