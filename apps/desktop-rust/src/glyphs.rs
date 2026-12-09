// The exact lucide icon geometry the Electron build shipped.
//
// assets/icons.json is lifted from that bundle's lucide-react v1.58 dataset
// (name → node list), so the Rust window draws the same glyphs at the same
// stroke weight instead of a hand-plotted approximation.
use std::collections::HashMap;
use std::sync::OnceLock;

use egui::{Color32, Painter, Pos2, Rect, Stroke};

#[derive(Clone, Debug)]
pub enum Node {
    Path(String),
    Circle { cx: f32, cy: f32, r: f32 },
    Rect { x: f32, y: f32, w: f32, h: f32, rx: f32 },
    Line { x1: f32, y1: f32, x2: f32, y2: f32 },
    Poly(Vec<(f32, f32)>, bool),
}

fn num(v: &serde_json::Value, key: &str) -> Option<f32> {
    v.get(key).and_then(|x| x.as_str()).and_then(|s| s.parse().ok())
}

fn parse_nodes(raw: &serde_json::Value) -> Vec<Node> {
    let mut out = Vec::new();
    let Some(list) = raw.as_array() else { return out };
    for entry in list {
        let Some(pair) = entry.as_array() else { continue };
        let (Some(tag), Some(attrs)) = (pair.first().and_then(|t| t.as_str()), pair.get(1)) else {
            continue;
        };
        match tag {
            "path" => {
                if let Some(d) = attrs.get("d").and_then(|d| d.as_str()) {
                    out.push(Node::Path(d.to_string()));
                }
            }
            "circle" => out.push(Node::Circle {
                cx: num(attrs, "cx").unwrap_or(12.0),
                cy: num(attrs, "cy").unwrap_or(12.0),
                r: num(attrs, "r").unwrap_or(1.0),
            }),
            "rect" => out.push(Node::Rect {
                x: num(attrs, "x").unwrap_or(0.0),
                y: num(attrs, "y").unwrap_or(0.0),
                w: num(attrs, "width").unwrap_or(0.0),
                h: num(attrs, "height").unwrap_or(0.0),
                rx: num(attrs, "rx").unwrap_or(0.0),
            }),
            "line" => out.push(Node::Line {
                x1: num(attrs, "x1").unwrap_or(0.0),
                y1: num(attrs, "y1").unwrap_or(0.0),
                x2: num(attrs, "x2").unwrap_or(0.0),
                y2: num(attrs, "y2").unwrap_or(0.0),
            }),
            "polyline" | "polygon" => {
                let mut pts = Vec::new();
                if let Some(points) = attrs.get("points").and_then(|p| p.as_str()) {
                    let nums: Vec<f32> = points
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty())
                        .filter_map(|s| s.parse().ok())
                        .collect();
                    for pair in nums.chunks(2) {
                        if pair.len() == 2 {
                            pts.push((pair[0], pair[1]));
                        }
                    }
                }
                out.push(Node::Poly(pts, tag == "polygon"));
            }
            _ => {}
        }
    }
    out
}

fn icons() -> &'static HashMap<String, Vec<Node>> {
    static MAP: OnceLock<HashMap<String, Vec<Node>>> = OnceLock::new();
    MAP.get_or_init(|| {
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("../assets/icons.json")).unwrap_or_default();
        let mut map = HashMap::new();
        if let Some(obj) = raw.as_object() {
            for (name, nodes) in obj {
                map.insert(name.clone(), parse_nodes(nodes));
            }
        }
        map
    })
}

#[allow(dead_code)]
pub fn has(name: &str) -> bool {
    icons().contains_key(name)
}

/// Draws `name` centred on `centre`, sized to a 24-unit box, with lucide's
/// 2-unit stroke scaled to the requested size.
pub fn draw(painter: &Painter, name: &str, centre: Pos2, size: f32, color: Color32) {
    let _ = draw_weighted(painter, name, centre, size, color, 2.0);
}

/// Same glyph at a custom stroke weight (the reference draws its logo mark at
/// strokeWidth 2.5).
pub fn draw_weighted(painter: &Painter, name: &str, centre: Pos2, size: f32, color: Color32, weight: f32) -> usize {
    let Some(nodes) = icons().get(name) else { return 0 };
    let mut painted = 0usize;
    let scale = size / 24.0;
    let stroke = Stroke::new((weight * scale).clamp(1.1, 3.0), color);
    let at = |x: f32, y: f32| Pos2::new(centre.x + (x - 12.0) * scale, centre.y + (y - 12.0) * scale);
    for node in nodes {
        match node {
            Node::Path(d) => {
                for line in flatten(d) {
                    stroke_polyline(painter, &line, &at, colour(color), stroke);
                    painted += 1;
                }
            }
            Node::Poly(pts, _closed) => {
                let mapped: Vec<Pos2> = pts.iter().map(|(x, y)| at(*x, *y)).collect();
                stroke_polyline(painter, &mapped, &at, colour(color), stroke);
                painted += 1;
            }
            Node::Circle { cx, cy, r } => {
                painter.circle_stroke(at(*cx, *cy), r * scale, stroke);
                painted += 1;
            }
            Node::Rect { x, y, w, h, rx } => {
                painted += 1;
                let rect = Rect::from_min_size(at(*x, *y), egui::vec2(w * scale, h * scale));
                painter.rect_stroke(
                    rect,
                    egui::CornerRadius::same((rx * scale).round() as u8),
                    stroke,
                    egui::StrokeKind::Middle,
                );
            }
            Node::Line { x1, y1, x2, y2 } => {
                painter.line_segment([at(*x1, *y1), at(*x2, *y2)], stroke);
                painted += 1;
            }
        }
    }
    painted
}

fn colour(c: Color32) -> Color32 {
    c
}

fn stroke_polyline(
    painter: &Painter,
    pts: &[Pos2],
    at: &dyn Fn(f32, f32) -> Pos2,
    color: Color32,
    stroke: Stroke,
) {
    if pts.len() < 2 {
        return;
    }
    // The flattened points are still on the 24-unit grid — they must go through
    // `at` before they mean anything on screen.
    let mapped: Vec<Pos2> = pts.iter().map(|p| at(p.x, p.y)).collect();
    for pair in mapped.windows(2) {
        painter.line_segment([pair[0], pair[1]], stroke);
    }
    for p in mapped.iter() {
        painter.circle_filled(*p, stroke.width * 0.5, color);
    }
}

/// Minimal SVG path flattening: M L H V C A Z in both cases. That is the whole
/// command alphabet the lucide dataset uses.
fn flatten(d: &str) -> Vec<Vec<Pos2>> {
    let mut lines: Vec<Vec<Pos2>> = Vec::new();
    let mut cur: Vec<Pos2> = Vec::new();
    let mut px = 0.0f32;
    let mut py = 0.0f32;
    let mut start = (0.0f32, 0.0f32);
    let tokens = tokenize(d);
    let mut i = 0;
    let mut cmd = 'M';
    while i < tokens.len() {
        if let Tok::Cmd(c) = tokens[i] {
            cmd = c;
            i += 1;
            if cmd == 'Z' || cmd == 'z' {
                if cur.len() > 1 {
                    cur.push(Pos2::new(start.0, start.1));
                    lines.push(std::mem::take(&mut cur));
                }
                px = start.0;
                py = start.1;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let m = |v: f32, base: f32| if rel { base + v } else { v };
        match cmd.to_ascii_uppercase() {
            'M' => {
                let Some(x) = numtok(&tokens, i) else { break };
                let Some(y) = numtok(&tokens, i + 1) else { break };
                let (nx, ny) = (m(x, px), m(y, py));
                if cur.len() > 1 {
                    lines.push(std::mem::take(&mut cur));
                }
                cur = vec![Pos2::new(nx, ny)];
                px = nx;
                py = ny;
                start = (nx, ny);
                i += 2;
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let Some(x) = numtok(&tokens, i) else { break };
                let Some(y) = numtok(&tokens, i + 1) else { break };
                px = m(x, px);
                py = m(y, py);
                cur.push(Pos2::new(px, py));
                i += 2;
            }
            'H' => {
                let Some(x) = numtok(&tokens, i) else { break };
                px = m(x, px);
                cur.push(Pos2::new(px, py));
                i += 1;
            }
            'V' => {
                let Some(y) = numtok(&tokens, i) else { break };
                py = m(y, py);
                cur.push(Pos2::new(px, py));
                i += 1;
            }
            'C' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x3), Some(y3)) = (
                    numtok(&tokens, i),
                    numtok(&tokens, i + 1),
                    numtok(&tokens, i + 2),
                    numtok(&tokens, i + 3),
                    numtok(&tokens, i + 4),
                    numtok(&tokens, i + 5),
                ) else {
                    break;
                };
                let p0 = (px, py);
                let p1 = (m(x1, px), m(y1, py));
                let p2 = (m(x2, px), m(y2, py));
                let p3 = (m(x3, px), m(y3, py));
                for t in 1..=12 {
                    let t = t as f32 / 12.0;
                    let u = 1.0 - t;
                    let x = u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0;
                    let y = u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1;
                    cur.push(Pos2::new(x, y));
                }
                px = p3.0;
                py = p3.1;
                i += 6;
            }
            'A' => {
                let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(x), Some(y)) = (
                    numtok(&tokens, i),
                    numtok(&tokens, i + 1),
                    numtok(&tokens, i + 2),
                    numtok(&tokens, i + 3),
                    numtok(&tokens, i + 4),
                    numtok(&tokens, i + 5),
                    numtok(&tokens, i + 6),
                ) else {
                    break;
                };
                let (x2, y2) = (m(x, px), m(y, py));
                arc_to(&mut cur, (px, py), (x2, y2), rx, ry, rot, large != 0.0, sweep != 0.0);
                px = x2;
                py = y2;
                i += 7;
            }
            _ => {
                i += 1;
            }
        }
    }
    if cur.len() > 1 {
        lines.push(cur);
    }
    lines
}

#[derive(Clone, Copy)]
enum Tok {
    Cmd(char),
    Num(f32),
}

fn tokenize(d: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let bytes: Vec<char> = d.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_alphabetic() {
            out.push(Tok::Cmd(c));
            i += 1;
            continue;
        }
        if c == ',' || c.is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c == '-' || c == '+' {
            i += 1;
        }
        let mut seen_dot = false;
        while i < bytes.len() {
            let ch = bytes[i];
            if ch.is_ascii_digit() {
                i += 1;
            } else if ch == '.' && !seen_dot {
                seen_dot = true;
                i += 1;
            } else if (ch == 'e' || ch == 'E') && i + 1 < bytes.len() {
                i += 1;
                if bytes[i] == '-' || bytes[i] == '+' {
                    i += 1;
                }
            } else {
                break;
            }
        }
        let s: String = bytes[start..i].iter().collect();
        if let Ok(v) = s.parse() {
            out.push(Tok::Num(v));
        }
    }
    out
}

fn numtok(tokens: &[Tok], i: usize) -> Option<f32> {
    match tokens.get(i) {
        Some(Tok::Num(v)) => Some(*v),
        _ => None,
    }
}

/// Endpoint-parameterised elliptical arc → cubic segments (SVG spec F.6.5).
#[allow(clippy::too_many_arguments)]
fn arc_to(
    out: &mut Vec<Pos2>,
    from: (f32, f32),
    to: (f32, f32),
    rx: f32,
    ry: f32,
    rot_deg: f32,
    large: bool,
    sweep: bool,
) {
    let (x1, y1) = from;
    let (x2, y2) = to;
    if rx.abs() < 1e-6 || ry.abs() < 1e-6 {
        out.push(Pos2::new(x2, y2));
        return;
    }
    let phi = rot_deg.to_radians();
    let (sin_p, cos_p) = phi.sin_cos();
    let dx2 = (x1 - x2) / 2.0;
    let dy2 = (y1 - y2) / 2.0;
    let x1p = cos_p * dx2 + sin_p * dy2;
    let y1p = -sin_p * dx2 + cos_p * dy2;
    let mut rx = rx.abs();
    let mut ry = ry.abs();
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let sign = if large != sweep { 1.0 } else { -1.0 };
    let num = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let coef = if den.abs() < 1e-9 { 0.0 } else { sign * (num / den).sqrt() };
    let cxp = coef * rx * y1p / ry;
    let cyp = -coef * ry * x1p / rx;
    let cx = cos_p * cxp - sin_p * cyp + (x1 + x2) / 2.0;
    let cy = sin_p * cxp + cos_p * cyp + (y1 + y2) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt();
        let a = (dot / len.max(1e-9)).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            -a
        } else {
            a
        }
    };
    let theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dtheta = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f32::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f32::consts::TAU;
    }
    let segments = (dtheta.abs() / (std::f32::consts::FRAC_PI_2)).ceil().max(1.0) as usize;
    let delta = dtheta / segments as f32;
    let t = 4.0 / 3.0 * (delta / 4.0).tan();
    let mut theta = theta1;
    let point = |th: f32| -> (f32, f32) {
        (
            cx + rx * cos_p * th.cos() - ry * sin_p * th.sin(),
            cy + rx * sin_p * th.cos() + ry * cos_p * th.sin(),
        )
    };
    for _ in 0..segments {
        let (sx, sy) = point(theta);
        let (ex, ey) = point(theta + delta);
        let c1 = (
            sx + t * (-rx * cos_p * theta.sin() - ry * sin_p * theta.cos()),
            sy + t * (-rx * sin_p * theta.sin() + ry * cos_p * theta.cos()),
        );
        let th2 = theta + delta;
        let c2 = (
            ex - t * (-rx * cos_p * th2.sin() - ry * sin_p * th2.cos()),
            ey - t * (-rx * sin_p * th2.sin() + ry * cos_p * th2.cos()),
        );
        for k in 1..=8 {
            let u = k as f32 / 8.0;
            let v = 1.0 - u;
            let x = v * v * v * sx + 3.0 * v * v * u * c1.0 + 3.0 * v * u * u * c2.0 + u * u * u * ex;
            let y = v * v * v * sy + 3.0 * v * v * u * c1.1 + 3.0 * v * u * u * c2.1 + u * u * u * ey;
            out.push(Pos2::new(x, y));
        }
        theta = th2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dataset_is_present() {
        for name in ["play", "pause", "heart", "search", "house", "chevron-left", "x", "audio-lines"] {
            assert!(has(name), "missing icon {name}");
        }
    }

    #[test]
    fn implicit_lineto_after_moveto() {
        let a = flatten("M18 6 6 18");
        assert_eq!(a.len(), 1, "expected one polyline, got {a:?}");
        assert_eq!(a[0].len(), 2);
        let b = flatten("m6 6 12 12");
        assert_eq!(b.len(), 1, "got {b:?}");
        assert_eq!(b[0].len(), 2);
        assert!((b[0][0].x - 6.0).abs() < 0.01 && (b[0][0].y - 6.0).abs() < 0.01, "{:?}", b[0][0]);
        assert!((b[0][1].x - 18.0).abs() < 0.01 && (b[0][1].y - 18.0).abs() < 0.01, "{:?}", b[0][1]);
    }

    #[test]
    fn every_glyph_covers_its_box() {
        for (name, nodes) in icons() {
            let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            let mut pts = 0;
            for node in nodes {
                match node {
                    Node::Path(d) => {
                        for line in flatten(d) {
                            for p in line {
                                minx = minx.min(p.x);
                                maxx = maxx.max(p.x);
                                miny = miny.min(p.y);
                                maxy = maxy.max(p.y);
                                pts += 1;
                            }
                        }
                    }
                    Node::Circle { cx, cy, r } => {
                        minx = minx.min(cx - r);
                        maxx = maxx.max(cx + r);
                        miny = miny.min(cy - r);
                        maxy = maxy.max(cy + r);
                        pts += 8;
                    }
                    Node::Rect { x, y, w, h, .. } => {
                        minx = minx.min(*x);
                        maxx = maxx.max(x + w);
                        miny = miny.min(*y);
                        maxy = maxy.max(y + h);
                        pts += 4;
                    }
                    Node::Line { x1, y1, x2, y2 } => {
                        minx = minx.min(*x1).min(*x2);
                        maxx = maxx.max(*x1).max(*x2);
                        miny = miny.min(*y1).min(*y2);
                        maxy = maxy.max(*y1).max(*y2);
                        pts += 2;
                    }
                    Node::Poly(p, _) => {
                        for (x, y) in p {
                            minx = minx.min(*x);
                            maxx = maxx.max(*x);
                            miny = miny.min(*y);
                            maxy = maxy.max(*y);
                            pts += 1;
                        }
                    }
                }
            }
            assert!(pts >= 2, "{name}: no points");
            assert!(minx >= -1.0 && maxx <= 25.0 && miny >= -1.0 && maxy <= 25.0, "{name}: out of grid {minx} {miny} {maxx} {maxy}");
            if name != "menu" && name != "ellipsis" {
                assert!(maxx - minx >= 4.0 && maxy - miny >= 4.0, "{name}: degenerate {minx} {miny} {maxx} {maxy}");
            }
        }
    }

    #[test]
    fn debug_bboxes() {
        for name in ["play", "house", "heart", "x", "download", "plus"] {
            let nodes = icons().get(name).unwrap();
            println!("{name}: {} nodes", nodes.len());
            for node in nodes {
                if let Node::Path(d) = node {
                    let lines = flatten(d);
                    let pts: usize = lines.iter().map(|l| l.len()).sum();
                    let (mut mnx, mut mny, mut mxx, mut mxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                    for line in &lines {
                        for p in line {
                            mnx = mnx.min(p.x); mxx = mxx.max(p.x);
                            mny = mny.min(p.y); mxy = mxy.max(p.y);
                        }
                    }
                    println!("   lines={} pts={} bbox=({mnx},{mny})-({mxx},{mxy})", lines.len(), pts);
                }
            }
        }
    }

    #[test]
    fn paths_flatten_into_polylines() {
        let lines = flatten("M2 10v3");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), 2);
        let arc = flatten("M21 12a9 9 0 1 1-6.219-8.56");
        assert!(!arc.is_empty());
        assert!(arc[0].len() > 8, "arc should be tessellated");
        let closed = flatten("M18 6 6 18");
        assert_eq!(closed[0].len(), 2);
    }
}
