//! EasyEDA Pro symbols (`.esym`) → symbols, one per unit (`PART` record).
//!
//! Coordinates are in 10 mil, y up (as ours). Pins are records with their name, number
//! and type in `ATTR` records pointing at them; pin numbers are kept beside the symbols
//! (ours have none) to connect pads to pins.

use std::collections::{BTreeMap, HashMap};

use model::*;
use serde_json::Value;

use crate::doc::{Doc, flag, kind, num, numbers, text};

/// One symbol unit is 10 mil.
const UNIT: f64 = 254_000.0;
/// Pins snap to this grid (100 mil, in units) when the whole symbol can be moved there.
const GRID: i64 = 10;
const LINE: Coord = 152_400;
const TEXT_SIZE: Coord = 1_270_000;

/// A converted symbol: its units, the pin numbers (unit, pin, number), the reference
/// prefix and notes for the user.
#[derive(Clone, Debug, Default)]
pub struct ESymbol {
    pub units: Vec<Symbol>,
    pub unit_names: Vec<String>,
    pub numbers: Vec<(u32, Id, String)>,
    pub warnings: Vec<String>,
}

/// Converts symbol document `text` of LCSC part `code`, named `name`.
pub fn convert(text_: &str, code: &str, name: &str) -> Result<ESymbol, String> {
    let doc = Doc::parse(text_)?;
    if doc.doctype() != "SYMBOL" {
        return Err(format!("not a symbol but a {}", doc.doctype()));
    }
    // Attributes by the record they belong to (pins).
    let mut attrs: HashMap<&str, BTreeMap<String, (String, bool)>> = HashMap::new();
    for r in doc.records.iter().filter(|r| kind(r) == "ATTR") {
        if let (Some(parent), Some(key)) = (r.get(2).and_then(Value::as_str), text(r, 3)) {
            let value = text(r, 4).unwrap_or_default();
            attrs.entry(parent).or_default().insert(key, (value, flag(r, 6)));
        }
    }
    // Records by unit: what follows a PART record belongs to it.
    let mut parts: Vec<(String, Vec<&Vec<Value>>)> = Vec::new();
    for r in &doc.records {
        match kind(r) {
            "PART" => parts.push((text(r, 1).unwrap_or_default(), Vec::new())),
            "PIN" | "POLY" | "RECT" | "CIRCLE" | "ELLIPSE" | "ARC" | "TEXT" | "BEZIER" | "PATH" => {
                if parts.is_empty() {
                    parts.push((String::new(), Vec::new()));
                }
                parts.last_mut().expect("pushed").1.push(r);
            }
            _ => {}
        }
    }
    let mut out = ESymbol::default();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let several = parts.len() > 1;
    for (u, (_, records)) in parts.iter().enumerate() {
        let letter = unit_letters(u);
        let shift = grid_shift(records);
        let p = |x: f64, y: f64| {
            Point::new(((x - shift.0) * UNIT).round() as Coord, ((y - shift.1) * UNIT).round() as Coord)
        };
        let mut sym = Symbol {
            id: Id::derived(&["easyeda-symbol", code, &u.to_string()]),
            name: if several { format!("{name} {letter}") } else { name.to_string() },
            category: String::new(),
            graphics: Store::default(),
            texts: Store::default(),
            pins: Store::default(),
            attribution: None,
        };
        // Pins by name: a repeat on the same spot is stacked onto the first.
        let mut stacked: BTreeMap<(String, Point), Id> = BTreeMap::new();
        let mut taken: BTreeMap<String, usize> = BTreeMap::new();
        let mut pending = Vec::new();
        for r in records {
            match kind(r) {
                "PIN" => {
                    let id_ = r.get(1).and_then(Value::as_str).unwrap_or("");
                    let a = attrs.get(id_);
                    let get = |k: &str| a.and_then(|a| a.get(k)).cloned();
                    let (number, number_shown) = get("NUMBER").unwrap_or_default();
                    let (raw_name, name_shown) = get("NAME").unwrap_or_default();
                    let has_name = !raw_name.trim().is_empty();
                    let pin_name = if has_name { raw_name.trim().to_string() } else { number.clone() };
                    let (Some(x), Some(y)) = (num(r, 4), num(r, 5)) else { continue };
                    let pos = p(x, y);
                    if let Some(&pin) = stacked.get(&(pin_name.clone(), pos)) {
                        out.numbers.push((u as u32, pin, number));
                        continue;
                    }
                    let kind_ = match get("Pin Type").map(|t| t.0.to_ascii_uppercase()).as_deref() {
                        Some("IN" | "INPUT") => PinKind::Input,
                        Some("OUT" | "OUTPUT") => PinKind::Output,
                        Some("BI" | "BIDIRECTIONAL" | "I/O") => PinKind::Bidirectional,
                        Some("TRI" | "TRISTATE" | "TRI-STATE") => PinKind::TriState,
                        Some("POWER" | "PWR" | "POWER_IN") => PinKind::PowerIn,
                        Some("POWER_OUT") => PinKind::PowerOut,
                        Some("OC" | "OPEN_COLLECTOR" | "OPEN COLLECTOR") => PinKind::OpenCollector,
                        Some("NC" | "NOT_CONNECTED") => PinKind::NotConnected,
                        _ => PinKind::Passive,
                    };
                    let pin = Pin {
                        id: Id::derived(&["easyeda-pin", code, &u.to_string(), &number]),
                        name: pin_name.clone(),
                        pos,
                        direction: Angle::deg(num(r, 7).unwrap_or(0.0)),
                        length: (num(r, 6).unwrap_or(10.0) * UNIT).round() as Coord,
                        kind: kind_,
                        show_name: has_name && name_shown,
                        show_pad: number_shown || a.and_then(|a| a.get("NUMBER")).is_none(),
                    };
                    stacked.insert((pin_name.clone(), pos), pin.id);
                    *taken.entry(pin_name).or_default() += 1;
                    out.numbers.push((u as u32, pin.id, number.clone()));
                    pending.push((pin, number));
                }
                "POLY" => {
                    let pts: Vec<Point> = numbers(&r[2]).as_chunks::<2>().0.iter().map(|c| p(c[0], c[1])).collect();
                    polyline(&pts, LINE).into_iter().for_each(|s| sym.push_shape(s));
                }
                "RECT" => {
                    let (Some(x1), Some(y1), Some(x2), Some(y2)) = (num(r, 2), num(r, 3), num(r, 4), num(r, 5)) else {
                        continue;
                    };
                    let radius = (num(r, 6).unwrap_or(0.0) * UNIT).round() as Coord;
                    sym.push_shape(Shape::Rect {
                        a: p(x1, y1),
                        b: p(x2, y2),
                        width: LINE,
                        fill: false,
                        dash: None,
                        radius,
                    });
                }
                "CIRCLE" => {
                    let (Some(x), Some(y), Some(rad)) = (num(r, 2), num(r, 3), num(r, 4)) else { continue };
                    let radius = (rad * UNIT).round() as Coord;
                    sym.push_shape(Shape::Circle { center: p(x, y), radius, width: LINE, fill: false, dash: None });
                }
                "ELLIPSE" => {
                    let (Some(x), Some(y), Some(rx), Some(ry)) = (num(r, 2), num(r, 3), num(r, 4), num(r, 5)) else {
                        continue;
                    };
                    let rot = num(r, 6).unwrap_or(0.0).to_radians();
                    if (rx - ry).abs() < 1e-6 {
                        let radius = (rx * UNIT).round() as Coord;
                        sym.push_shape(Shape::Circle { center: p(x, y), radius, width: LINE, fill: false, dash: None });
                    } else {
                        let points = (0..48)
                            .map(|i| {
                                let t = i as f64 / 48.0 * std::f64::consts::TAU;
                                let (ex, ey) = (rx * t.cos(), ry * t.sin());
                                p(x + ex * rot.cos() - ey * rot.sin(), y + ex * rot.sin() + ey * rot.cos())
                            })
                            .collect();
                        sym.push_shape(Shape::Polygon { points, width: LINE, fill: false, dash: None });
                    }
                }
                "ARC" => match arc3(r) {
                    Some([a, m, b]) => {
                        let (a, m, b) = (p(a.0, a.1), p(m.0, m.1), p(b.0, b.1));
                        arc_through(a, m, b, LINE).into_iter().for_each(|s| sym.push_shape(s));
                    }
                    None => *skipped.entry("arc".into()).or_default() += 1,
                },
                "TEXT" => {
                    let (Some(x), Some(y), Some(s)) = (num(r, 2), num(r, 3), text(r, 5)) else { continue };
                    let mut t = Text::new(s, p(x, y), TEXT_SIZE).aligned(HAlign::Left, VAlign::Bottom);
                    t.rotation = Angle::deg(num(r, 4).unwrap_or(0.0));
                    sym.push_text(t);
                }
                other => *skipped.entry(other.to_lowercase()).or_default() += 1,
            }
        }
        // Repeated names (not stacked) become NAME_NUMBER.
        for (mut pin, number) in pending {
            if taken.get(&pin.name).is_some_and(|&n| n > 1) {
                pin.name = format!("{}_{number}", pin.name);
            }
            sym.pins.insert(pin);
        }
        place_fields(&mut sym);
        out.units.push(sym);
        out.unit_names.push(letter);
    }
    for (what, n) in skipped {
        out.warnings.push(format!("{n} {what} shape(s) skipped"));
    }
    if out.units.iter().all(|u| u.pins.is_empty()) {
        out.warnings.push("the symbol has no pins".into());
    }
    Ok(out)
}

/// How far (in units) to move a unit so that most of its pins are on the 100 mil grid:
/// the most common offset of the pins from it (pins on the 50 mil grid in between stay
/// there).
fn grid_shift(records: &[&Vec<Value>]) -> (f64, f64) {
    let mut counts: BTreeMap<(i64, i64), usize> = BTreeMap::new();
    for r in records.iter().filter(|r| kind(r) == "PIN") {
        if let (Some(x), Some(y)) = (num(r, 4), num(r, 5))
            && x.fract() == 0.0
            && y.fract() == 0.0
        {
            *counts.entry(((x as i64).rem_euclid(GRID), (y as i64).rem_euclid(GRID))).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|(k, n)| (*n, std::cmp::Reverse(*k)))
        .map_or((0.0, 0.0), |((x, y), _)| (x as f64, y as f64))
}

/// The three points of an arc record (start, a point on it, end), if it has them.
fn arc3(r: &[Value]) -> Option<[(f64, f64); 3]> {
    let v: Vec<f64> = (2..8).map(|i| num(r, i)).collect::<Option<_>>()?;
    Some([(v[0], v[1]), (v[2], v[3]), (v[4], v[5])])
}

/// Lines between `pts`; a closed outline (first point repeated) as a polygon.
pub(crate) fn polyline(pts: &[Point], width: Coord) -> Vec<Shape> {
    let mut pts = pts.to_vec();
    pts.dedup();
    if pts.len() >= 4 && pts.first() == pts.last() {
        pts.pop();
        return vec![Shape::Polygon { points: pts, width, fill: false, dash: None }];
    }
    pts.windows(2).map(|w| Shape::Line { a: w[0], b: w[1], width, dash: None }).collect()
}

/// The arc from `a` through `m` to `b` (a line when they are in a row).
pub(crate) fn arc_through(a: Point, m: Point, b: Point, width: Coord) -> Vec<Shape> {
    let f = |p: Point| (p.x as f64, p.y as f64);
    let ((ax, ay), (mx, my), (bx, by)) = (f(a), f(m), f(b));
    let d = 2.0 * (ax * (my - by) + mx * (by - ay) + bx * (ay - my));
    if d.abs() < 1e-3 {
        return polyline(&[a, b], width);
    }
    let sq = |x: f64, y: f64| x * x + y * y;
    let cx = (sq(ax, ay) * (my - by) + sq(mx, my) * (by - ay) + sq(bx, by) * (ay - my)) / d;
    let cy = (sq(ax, ay) * (bx - mx) + sq(mx, my) * (ax - bx) + sq(bx, by) * (mx - ax)) / d;
    let ang = |x: f64, y: f64| (y - cy).atan2(x - cx).to_degrees();
    let (sa, ma, ea) = (ang(ax, ay), ang(mx, my), ang(bx, by));
    let ccw = |from: f64, to: f64| (to - from).rem_euclid(360.0);
    // Counterclockwise from a to b if m lies on the way, else clockwise.
    let sweep = if ccw(sa, ma) <= ccw(sa, ea) { ccw(sa, ea) } else { ccw(sa, ea) - 360.0 };
    vec![Shape::Arc {
        center: Point::new(cx.round() as Coord, cy.round() as Coord),
        radius: sq(ax - cx, ay - cy).sqrt().round() as Coord,
        start: Angle::deg(sa),
        sweep,
        width,
        dash: None,
    }]
}

/// Reference above the unit's body and value below it, at its left edge.
fn place_fields(sym: &mut Symbol) {
    let mut pts: Vec<Point> = sym.pins.iter().map(|p| p.pos).collect();
    for g in sym.shapes() {
        let b = g.bounds();
        pts.extend([b.min, b.max]);
    }
    let (Some(min_x), Some(min_y), Some(max_y)) =
        (pts.iter().map(|p| p.x).min(), pts.iter().map(|p| p.y).min(), pts.iter().map(|p| p.y).max())
    else {
        return;
    };
    let gap = TEXT_SIZE / 2;
    sym.push_text(Text::new("${REF}", Point::new(min_x, max_y + gap), TEXT_SIZE).aligned(HAlign::Left, VAlign::Bottom));
    sym.push_text(Text::new("${VALUE}", Point::new(min_x, min_y - gap), TEXT_SIZE).aligned(HAlign::Left, VAlign::Top));
}
