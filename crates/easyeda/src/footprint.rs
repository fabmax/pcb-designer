//! EasyEDA Pro footprints (`.efoo`) → footprints.
//!
//! Coordinates are in mil, y up (as ours). Records used: `PAD`, `POLY` (stroked paths),
//! `FILL` (filled paths); layers by EasyEDA's numbers (1 top copper, 3 top silkscreen,
//! 48 component outline, …). EasyEDA footprints have no courtyard: one is made around
//! the pads and the body.

use std::collections::BTreeMap;

use model::*;
use serde_json::Value;

use crate::doc::{Doc, flag, kind, num, text};
use crate::symbol::{arc_through, polyline};

/// One footprint unit is a mil.
const MIL: f64 = 25_400.0;
const COURTYARD_MARGIN: Coord = 250_000;
const COURTYARD_LINE: Coord = 50_000;
const FAB_LINE: Coord = 100_000;

fn nm(v: f64) -> Coord {
    (v * MIL).round() as Coord
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(nm(x), nm(y))
}

/// A converted footprint and notes for the user.
#[derive(Clone, Debug)]
pub struct EFootprint {
    pub footprint: Footprint,
    pub warnings: Vec<String>,
}

/// Where an EasyEDA layer goes: a footprint layer and whether on the back; `None`:
/// left out.
fn layer(id: i64) -> Option<(FootprintLayer, bool)> {
    use FootprintLayer as L;
    Some(match id {
        1 => (L::Copper, false),
        2 => (L::Copper, true),
        3 => (L::Silkscreen, false),
        4 => (L::Silkscreen, true),
        5 => (L::SolderMask, false),
        6 => (L::SolderMask, true),
        7 => (L::SolderPaste, false),
        8 => (L::SolderPaste, true),
        // Assembly, document, component outline and marking.
        9 | 13 | 48 | 49 => (L::Fabrication, false),
        10 => (L::Fabrication, true),
        _ => return None,
    })
}

/// Layers left out without a note: the 3D model's pin outlines and its own layer.
fn quietly_skipped(id: i64) -> bool {
    matches!(id, 50..=52)
}

/// One piece of a path.
#[derive(Clone, Debug)]
enum Piece {
    /// Connected points.
    Lines(Vec<Point>),
    /// From, to, sweep in degrees (counterclockwise positive).
    Arc(Point, Point, f64),
    Circle(Point, Coord),
    Rect(Point, Point),
}

/// A path: `[x, y, "L", x, y, …, "ARC", sweep, x, y, …]`, `["CIRCLE", x, y, r]` or
/// `["R", x, y, w, h, …]`.
fn path(v: &Value, unknown: &mut BTreeMap<String, usize>) -> Vec<Piece> {
    let Some(a) = v.as_array() else { return Vec::new() };
    match a.first().and_then(Value::as_str) {
        Some("CIRCLE") => {
            let n: Vec<f64> = a[1..].iter().filter_map(Value::as_f64).collect();
            return match n[..] {
                [x, y, r, ..] => vec![Piece::Circle(pt(x, y), nm(r))],
                _ => Vec::new(),
            };
        }
        Some("R") => {
            let n: Vec<f64> = a[1..].iter().filter_map(Value::as_f64).collect();
            // x, y (top left), width, height, rotation, radius.
            return match n[..] {
                [x, y, w, h, ..] => vec![Piece::Rect(pt(x, y), pt(x + w, y - h))],
                _ => Vec::new(),
            };
        }
        _ => {}
    }
    let mut out = Vec::new();
    let mut cur: Vec<Point> = Vec::new();
    let mut nums: Vec<f64> = Vec::new();
    let mut cmd = "L".to_string();
    let flush = |cmd: &str,
                 nums: &mut Vec<f64>,
                 cur: &mut Vec<Point>,
                 out: &mut Vec<Piece>,
                 unknown: &mut BTreeMap<String, usize>| {
        match cmd {
            "L" => {
                for c in nums.as_chunks::<2>().0 {
                    cur.push(pt(c[0], c[1]));
                }
            }
            "ARC" | "CARC" => {
                for c in nums.as_chunks::<3>().0 {
                    let Some(&from) = cur.last() else { break };
                    let to = pt(c[1], c[2]);
                    if cur.len() > 1 {
                        out.push(Piece::Lines(std::mem::take(cur)));
                    }
                    out.push(Piece::Arc(from, to, c[0]));
                    *cur = vec![to];
                }
            }
            other => *unknown.entry(format!("path command {other}")).or_default() += 1,
        }
        nums.clear();
    };
    for item in a {
        match item {
            Value::Number(n) => nums.push(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => {
                // The start point comes before the first command.
                if cur.is_empty() && nums.len() >= 2 {
                    cur.push(pt(nums[0], nums[1]));
                    nums.drain(..2);
                }
                flush(&cmd, &mut nums, &mut cur, &mut out, unknown);
                cmd = s.clone();
            }
            _ => {}
        }
    }
    if cur.is_empty() && nums.len() >= 2 {
        cur.push(pt(nums[0], nums[1]));
        nums.drain(..2);
    }
    flush(&cmd, &mut nums, &mut cur, &mut out, unknown);
    if cur.len() > 1 {
        out.push(Piece::Lines(cur));
    }
    out
}

/// The midpoint of the arc from `a` to `b` sweeping `sweep` degrees (counterclockwise
/// positive): `a` turned by half the sweep about the centre.
fn arc_mid(a: Point, b: Point, sweep: f64) -> Point {
    let (ax, ay, bx, by) = (a.x as f64, a.y as f64, b.x as f64, b.y as f64);
    let (mx, my) = ((ax + bx) / 2.0, (ay + by) / 2.0);
    let (dx, dy) = (bx - ax, by - ay);
    let half = (dx * dx + dy * dy).sqrt() / 2.0;
    let t = sweep.to_radians() / 2.0;
    if half < 1.0 || t.tan().abs() < 1e-9 {
        return Point::new(mx.round() as Coord, my.round() as Coord);
    }
    // The centre is left of a → b for a counterclockwise arc under 180°.
    let d = half / t.tan();
    let (nx, ny) = (-dy / (2.0 * half), dx / (2.0 * half));
    let (cx, cy) = (mx + nx * d, my + ny * d);
    let (vx, vy) = (ax - cx, ay - cy);
    let (s, c) = t.sin_cos();
    Point::new((cx + vx * c - vy * s).round() as Coord, (cy + vx * s + vy * c).round() as Coord)
}

/// Points along an arc (for filled outlines).
fn arc_points(a: Point, b: Point, sweep: f64) -> Vec<Point> {
    let m = arc_mid(a, b, sweep);
    match arc_through(a, m, b, 0).first() {
        Some(Shape::Arc { center, radius, start, sweep, .. }) => {
            let n = ((sweep.abs() / 10.0).ceil() as usize).max(2);
            (1..=n)
                .map(|i| {
                    let t = (start.degrees() + sweep * i as f64 / n as f64).to_radians();
                    Point::new(
                        center.x + (*radius as f64 * t.cos()).round() as Coord,
                        center.y + (*radius as f64 * t.sin()).round() as Coord,
                    )
                })
                .collect()
        }
        _ => vec![b],
    }
}

/// Stroked shapes of a path.
fn stroked(pieces: &[Piece], width: Coord) -> Vec<Shape> {
    let mut out = Vec::new();
    for p in pieces {
        match p {
            Piece::Lines(pts) => out.extend(polyline(pts, width)),
            Piece::Arc(a, b, sweep) => out.extend(arc_through(*a, arc_mid(*a, *b, *sweep), *b, width)),
            Piece::Circle(c, r) => out.push(Shape::Circle { center: *c, radius: *r, width, fill: false, dash: None }),
            Piece::Rect(a, b) => out.push(Shape::Rect { a: *a, b: *b, width, fill: false, dash: None, radius: 0 }),
        }
    }
    out
}

/// A filled shape of a path.
fn filled(pieces: &[Piece]) -> Vec<Shape> {
    let mut out = Vec::new();
    let mut outline: Vec<Point> = Vec::new();
    for p in pieces {
        match p {
            Piece::Lines(pts) => outline.extend(pts),
            Piece::Arc(a, b, sweep) => {
                outline.push(*a);
                outline.extend(arc_points(*a, *b, *sweep));
            }
            Piece::Circle(c, r) => out.push(Shape::Circle { center: *c, radius: *r, width: 0, fill: true, dash: None }),
            Piece::Rect(a, b) => out.push(Shape::Rect { a: *a, b: *b, width: 0, fill: true, dash: None, radius: 0 }),
        }
    }
    outline.dedup();
    if outline.len() > 1 && outline.first() == outline.last() {
        outline.pop();
    }
    if outline.len() >= 3 {
        out.push(Shape::Polygon { points: outline, width: 0, fill: true, dash: None });
    }
    out
}

/// Converts footprint document `text` of footprint `uuid`, named `name`.
pub fn convert(text_: &str, uuid: &str, name: &str) -> Result<EFootprint, String> {
    let doc = Doc::parse(text_)?;
    if doc.doctype() != "FOOTPRINT" {
        return Err(format!("not a footprint but a {}", doc.doctype()));
    }
    let mut fp = Footprint {
        id: Id::derived(&["easyeda-footprint", uuid]),
        name: name.to_string(),
        category: String::new(),
        description: String::new(),
        pads: Store::default(),
        graphics: Store::default(),
        texts: Store::default(),
        attribution: None,
    };
    let mut warnings = Vec::new();
    let mut unknown: BTreeMap<String, usize> = BTreeMap::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for r in &doc.records {
        match kind(r) {
            "PAD" => match pad(r, uuid, &mut seen) {
                Ok(p) => {
                    fp.pads.insert(p);
                }
                Err(e) => warnings.push(e),
            },
            "POLY" | "FILL" => {
                let id = num(r, 4).unwrap_or(0.0) as i64;
                let Some((layer, back)) = layer(id) else {
                    if !quietly_skipped(id) {
                        *unknown.entry(format!("shape(s) on EasyEDA layer {id}")).or_default() += 1;
                    }
                    continue;
                };
                // Filled body outlines would hide the pads on the fabrication layer: their
                // outlines only.
                let shapes = if kind(r) == "POLY" || layer == FootprintLayer::Fabrication {
                    let width = nm(num(r, 5).unwrap_or(0.0)).max(if layer == FootprintLayer::Fabrication {
                        FAB_LINE
                    } else {
                        0
                    });
                    if kind(r) == "POLY" {
                        stroked(&path(&r[6], &mut unknown), width)
                    } else {
                        let paths = r.get(7).and_then(Value::as_array).cloned().unwrap_or_default();
                        paths.iter().flat_map(|p| stroked(&path(p, &mut unknown), FAB_LINE)).collect()
                    }
                } else {
                    let paths = r.get(7).and_then(Value::as_array).cloned().unwrap_or_default();
                    paths.iter().flat_map(|p| filled(&path(p, &mut unknown))).collect()
                };
                shapes.into_iter().for_each(|shape| fp.push_graphic(layer, back, shape));
            }
            "DOCTYPE" | "HEAD" | "LAYER" | "LAYER_PHYS" | "ACTIVE_LAYER" | "CANVAS" | "PREFERENCE" | "ATTR"
            | "RULE" | "RULE_SELECTOR" | "PRIMITIVE" | "NET" | "PANELIZE" | "PANELIZE_STAMP" | "PANELIZE_SIDE" => {}
            other => *unknown.entry(format!("{} record(s)", other.to_lowercase())).or_default() += 1,
        }
    }
    for (what, n) in unknown {
        warnings.push(format!("{n} {what} skipped"));
    }
    // Pads under paste drawn separately get none of their own.
    let paste: Vec<Rect> = fp
        .graphics
        .iter()
        .filter(|g| g.layer == FootprintLayer::SolderPaste && !g.back)
        .map(|g| g.shape.bounds())
        .collect();
    for pad in fp.pads.iter_mut() {
        if matches!(pad.kind, PadKind::Smd) && paste.iter().any(|r| r.contains(pad.pos)) {
            pad.paste = false;
        }
    }
    add_courtyard_and_texts(&mut fp);
    Ok(EFootprint { footprint: fp, warnings })
}

/// A pad record: `["PAD", id, locked, net, layer, number, x, y, rotation, hole, shape,
/// …, hole offset x, y, hole rotation, plated, …]`.
fn pad(r: &[Value], uuid: &str, seen: &mut BTreeMap<String, usize>) -> Result<Pad, String> {
    let name = text(r, 5).unwrap_or_default();
    let (Some(x), Some(y)) = (num(r, 6), num(r, 7)) else {
        return Err(format!("pad {name}: no position"));
    };
    let pos = pt(x, y);
    let rotation = num(r, 8).unwrap_or(0.0);
    let layer = num(r, 4).unwrap_or(1.0) as i64;
    let shape = r.get(10).and_then(Value::as_array).cloned().unwrap_or_default();
    let dims = |i: usize| shape.get(i).and_then(Value::as_f64).unwrap_or(0.0);
    let (w, h) = (dims(1), dims(2));
    let (pad_shape, size) = match shape.first().and_then(Value::as_str) {
        Some("RECT") if dims(3) > 0.0 => {
            (PadShape::RoundRect { ratio: (dims(3) / 100.0).clamp(0.0, 0.5) }, Size::new(nm(w), nm(h)))
        }
        Some("RECT") => (PadShape::Rect, Size::new(nm(w), nm(h))),
        Some("ELLIPSE") if (w - h).abs() < 1e-6 => (PadShape::Circle, Size::new(nm(w), nm(h))),
        Some("ELLIPSE" | "OVAL") => (PadShape::Oval, Size::new(nm(w), nm(h))),
        Some("POLY") => {
            let mut unknown = BTreeMap::new();
            let pieces = path(shape.get(1).unwrap_or(&Value::Null), &mut unknown);
            let outline = filled(&pieces);
            let Some(Shape::Polygon { points, .. }) = outline.into_iter().find(|s| matches!(s, Shape::Polygon { .. }))
            else {
                return Err(format!("pad {name}: empty outline"));
            };
            // Relative to the pad, unrotated.
            let angle = Angle::deg(-rotation);
            let points: Vec<Point> = points.iter().map(|&p| (p - pos).rotated(angle)).collect();
            let b = Rect::union_all(points.iter().map(|&p| Rect::around(p, 0))).unwrap_or(Rect::around(Point::ZERO, 0));
            (PadShape::Polygon { points }, Size::new(b.width(), b.height()))
        }
        other => return Err(format!("pad {name}: shape {} skipped", other.unwrap_or("?"))),
    };
    let hole = r.get(9).and_then(Value::as_array);
    let drill = hole.and_then(|h| {
        let (a, b) = (h.get(1).and_then(Value::as_f64)?, h.get(2).and_then(Value::as_f64)?);
        if a <= 0.0 || b <= 0.0 {
            return None;
        }
        // A slot turned by the hole's rotation relative to the pad.
        let turned = (num(r, 14).unwrap_or(0.0).rem_euclid(180.0) - 90.0).abs() < 1.0;
        Some(if turned { Size::new(nm(b), nm(a)) } else { Size::new(nm(a), nm(b)) })
    });
    let kind = match drill {
        Some(drill) if r.get(15).is_some_and(|_| !flag(r, 15)) && num(r, 15).is_some() => {
            PadKind::NonPlatedHole { drill }
        }
        Some(drill) => PadKind::ThroughHole { drill },
        None => PadKind::Smd,
    };
    let n = seen.entry(name.clone()).or_default();
    *n += 1;
    Ok(Pad {
        id: Id::derived(&["easyeda-pad", uuid, &name, &n.to_string()]),
        name,
        pos,
        rotation: Angle::deg(rotation),
        size,
        shape: pad_shape,
        kind,
        back: layer == 2,
        mask: true,
        paste: true,
        mask_margin: None,
        paste_margin: None,
    })
}

/// A courtyard around the pads and the body, the reference above it on the silkscreen and
/// the value below it on the fabrication layer.
fn add_courtyard_and_texts(fp: &mut Footprint) {
    let mut bounds: Option<Rect> = None;
    let mut grow = |r: Rect| bounds = Some(bounds.map_or(r, |b| b.union(r)));
    for p in fp.pads.iter() {
        let half = (p.size.w.max(p.size.h) + 1) / 2;
        grow(Rect::from_points(p.pos - Point::new(half, half), p.pos + Point::new(half, half)));
    }
    for g in fp.graphics.iter().filter(|g| g.layer == FootprintLayer::Fabrication) {
        grow(g.shape.bounds());
    }
    let Some(b) = bounds else { return };
    let m = Point::new(COURTYARD_MARGIN, COURTYARD_MARGIN);
    let (a, c) = (b.min - m, b.max + m);
    let court = Shape::Rect { a, b: c, width: COURTYARD_LINE, fill: false, dash: None, radius: 0 };
    fp.push_graphic(FootprintLayer::Courtyard, false, court);
    let size = 1_000_000;
    let reference =
        Text::new("${REF}", Point::new((a.x + c.x) / 2, c.y + 200_000), size).aligned(HAlign::Center, VAlign::Bottom);
    fp.push_text(FootprintLayer::Silkscreen, false, reference);
    let value =
        Text::new("${VALUE}", Point::new((a.x + c.x) / 2, a.y - 200_000), size).aligned(HAlign::Center, VAlign::Top);
    fp.push_text(FootprintLayer::Fabrication, false, value);
}
