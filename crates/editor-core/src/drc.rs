//! Design rule check: clearance between copper of different nets, shorts, unrouted
//! connections, copper not touching any pad, vias and track ends that lead nowhere, keepouts, courtyard overlaps, copper at or
//! outside the board edge, minimum track width and drill, and images that can't be drawn.
//!
//! Zone fills are not checked for clearance: they are built to keep it (see
//! [`crate::zones`]).

use model::*;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use serde::Serialize;

use crate::copper::{BoardConnectivity, Copper, CopperItem, Flag, Geo, Grid, LayerMask, RegionIndex, layer_bit};

pub use model::ViolationKind;

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Violation {
    pub kind: ViolationKind,
    pub severity: Severity,
    pub message: String,
    /// Where it is (for centering the view).
    pub pos: Point,
    /// Objects involved (footprints for pads).
    pub objects: Vec<ObjectId>,
    /// The stable identity exclusions match ([`finding_key`]): the kind and the objects
    /// (shorts: the nets).
    pub key: String,
    /// Excluded in the DRC settings: listed apart, not marked, not counted.
    pub excluded: bool,
    /// The net of an unrouted connection (its key names the copper at the ratsnest
    /// line's ends, which changes when other copper of the net does).
    #[serde(skip)]
    pub net: Option<String>,
}

impl Default for Violation {
    fn default() -> Self {
        Violation {
            kind: ViolationKind::Short,
            severity: Severity::Error,
            message: String::new(),
            pos: Point::ZERO,
            objects: Vec::new(),
            key: String::new(),
            excluded: false,
            net: None,
        }
    }
}

/// Of a new run's `current` findings, those an earlier run (`old`) had too: what is left
/// of `old` after edits, without what is new. Findings match by key; unrouted
/// connections by net, at most as many per net as before (their keys change when the
/// net's copper does), those with an old key first.
pub fn remaining(old: &[Violation], current: Vec<Violation>) -> Vec<Violation> {
    use std::collections::{HashMap, HashSet};
    let keys: HashSet<&str> = old.iter().map(|v| v.key.as_str()).collect();
    let mut quota: HashMap<&str, usize> = HashMap::new();
    for v in old.iter().filter(|v| v.kind == ViolationKind::Unrouted) {
        *quota.entry(v.net.as_deref().unwrap_or_default()).or_default() += 1;
    }
    let mut keep: Vec<bool> =
        current.iter().map(|v| v.kind != ViolationKind::Unrouted && keys.contains(v.key.as_str())).collect();
    for same_key in [true, false] {
        for (i, v) in current.iter().enumerate() {
            if v.kind != ViolationKind::Unrouted || keep[i] || keys.contains(v.key.as_str()) != same_key {
                continue;
            }
            if let Some(q) = quota.get_mut(v.net.as_deref().unwrap_or_default())
                && *q > 0
            {
                *q -= 1;
                keep[i] = true;
            }
        }
    }
    current.into_iter().zip(keep).filter_map(|(v, k)| k.then_some(v)).collect()
}

/// The key of a short between `nets` (the same for the live board problems and DRC).
pub fn short_key(nets: &[String]) -> String {
    finding_key(ViolationKind::Short.code(), nets)
}

/// Keys, severities and exclusions: ignored kinds go, the rest are sorted errors first
/// (by kind within), excluded ones last.
fn apply_settings(out: &mut Vec<Violation>, drc: &DrcSettings) {
    for v in out.iter_mut() {
        if v.key.is_empty() {
            let parts: Vec<String> = v.objects.iter().map(|&o| crate::connectivity::object_part(o)).collect();
            v.key = finding_key(v.kind.code(), &parts);
        }
        v.severity = drc.severity(v.kind);
        v.excluded = drc.excluded(&v.key).is_some();
    }
    out.retain(|v| v.severity != Severity::Ignore);
    out.sort_by_key(|v| (v.excluded, v.severity, v.kind));
}

/// Drawings, images and texts on copper and silkscreen against the minimum widths
/// (copper: the minimum track width) and the minimum text height.
fn lines_and_texts(project: &Project, out: &mut Vec<Violation>) {
    let board = &project.board;
    let rules = &board.rules;
    let min_width = |l: LayerId| match l {
        _ if l.is_copper() => Some((rules.min_track_width, "track width")),
        LayerId::TOP_SILK | LayerId::BOTTOM_SILK => Some((rules.min_silk_width, "silkscreen width")),
        _ => None,
    };
    let layer_name = |l: LayerId| board.layers.iter().find(|b| b.id == l).map_or("?".to_string(), |b| b.name.clone());
    let thin = |what: String, layer: LayerId, width: Option<Coord>, pos: Point, object: ObjectId| {
        let (min, rule) = min_width(layer)?;
        let message = match width {
            Some(w) => format!(
                "{what} on {} is {} wide (minimum {rule} {})",
                layer_name(layer),
                fmt_mm(w as f64),
                fmt_mm(min as f64)
            ),
            None => {
                format!("{what} on {} has parts thinner than {} ({rule})", layer_name(layer), fmt_mm(min as f64))
            }
        };
        Some(Violation { kind: ViolationKind::LineWidth, message, pos, objects: vec![object], ..Default::default() })
    };

    for g in board.graphics.iter() {
        let Some((min, _)) = min_width(g.layer) else { continue };
        let id = ObjectId::BoardGraphic(g.id);
        // Strokes of width 0 are drawn 0.1 mm wide.
        let stroke = |w: Coord| if w > 0 { w } else { 100_000 };
        let (what, narrowest, at) = match &g.shape {
            Shape::Line { a, width, .. } => ("Line", stroke(*width), *a),
            Shape::Arc { center, radius, start, width, .. } => {
                let r = start.radians();
                let at = *center + Point::new((*radius as f64 * r.cos()) as Coord, (*radius as f64 * r.sin()) as Coord);
                ("Arc", stroke(*width), at)
            }
            Shape::Circle { center, radius, width, fill, .. } => {
                let w = if *fill { 2 * radius + width.max(&0) } else { stroke(*width) };
                ("Circle", w, *center + Point::new(*radius, 0))
            }
            Shape::Rect { a, b, width, fill, .. } => {
                let r = Rect::from_points(*a, *b);
                // A filled one's outline only widens it.
                let w = if *fill { r.width().min(r.height()) + width.max(&0) } else { stroke(*width) };
                ("Rectangle", w, *a)
            }
            Shape::Polygon { points, width, fill, .. } => {
                let at = points.first().copied().unwrap_or_default();
                if !*fill {
                    ("Polygon", stroke(*width), at)
                } else {
                    // Filled: its narrowest part, the stroke around it included.
                    let parts = crate::thin::thin_parts(&[vec![points.clone()]], min, width.max(&0) / 2);
                    if let Some(&at) = parts.first() {
                        out.extend(thin("Polygon".into(), g.layer, None, at, id));
                    }
                    continue;
                }
            }
        };
        if narrowest < min {
            out.extend(thin(what.to_string(), g.layer, Some(narrowest), at, id));
        }
    }

    for im in board.images.iter() {
        let Some((min, _)) = min_width(im.layer) else { continue };
        let Some(file) = project.images.get(im.image) else { continue };
        let art = crate::art::convert(&file.svg, im.at.invert);
        let Ok(art) = art.as_ref() else { continue };
        if let Some(&at) = crate::thin::thin_parts(&art.place(&im.at), min, 0).first() {
            out.extend(thin(format!("Image {}", file.name), im.layer, None, at, ObjectId::BoardImage(im.id)));
        }
    }

    let short = |text: &str, size: Coord, layer: LayerId, pos: Point, object: ObjectId| {
        let printed = layer.is_copper() || matches!(layer, LayerId::TOP_SILK | LayerId::BOTTOM_SILK);
        (printed && size < rules.min_text_height && !text.trim().is_empty()).then(|| {
            let text: String = text.lines().next().unwrap_or("").chars().take(20).collect();
            Violation {
                kind: ViolationKind::TextHeight,
                message: format!(
                    "Text \"{text}\" on {} is {} high (minimum {})",
                    layer_name(layer),
                    fmt_mm(size as f64),
                    fmt_mm(rules.min_text_height as f64)
                ),
                pos,
                objects: vec![object],
                ..Default::default()
            }
        })
    };
    for t in board.texts.iter() {
        out.extend(short(&t.text.text, t.text.size, t.layer, t.text.pos, ObjectId::BoardText(t.id)));
    }
    for f in project.placed_fields() {
        out.extend(short(&f.text.text, f.text.size, f.layer, f.text.pos, ObjectId::FootprintField(f.field.id)));
    }
}

fn fmt_mm(v: f64) -> String {
    format!("{:.3} mm", v * 1e-6)
}

/// "pad R1.2 (GND)", "track (/SIG)", "via (no net)", "zone (GND)".
pub fn copper_name(project: &Project, copper: &BoardConnectivity, c: &crate::copper::Copper) -> String {
    let board = &project.board;
    let net = c.net.map_or("no net", |n| copper.nets[n as usize].as_str());
    let what = match c.item {
        CopperItem::Pad { footprint, pad } => {
            let fp = board.footprints.get(footprint);
            let refdes =
                fp.and_then(|f| project.schematic.components.get(f.component)).map_or("?", |c| c.refdes.as_str());
            let pad = fp.and_then(|f| crate::query::footprint_of_instance(project, f)).and_then(|d| d.pads.get(pad));
            format!("pad {refdes}.{}", pad.map_or("?", |p| p.name.as_str()))
        }
        CopperItem::Track(_) => "track".into(),
        CopperItem::Via(_) => "via".into(),
        CopperItem::Zone { .. } => "zone".into(),
        CopperItem::Drawing { object: ObjectId::BoardText(_), .. } => "copper text".into(),
        CopperItem::Drawing { object: ObjectId::BoardImage(_), .. } => "copper image".into(),
        CopperItem::Drawing { .. } => "copper drawing".into(),
    };
    format!("{what} ({net})")
}

/// Check the board. Violations are sorted by kind (most severe first).
pub fn run(project: &Project, copper: &BoardConnectivity) -> Vec<Violation> {
    let board = &project.board;
    let rules = &board.rules;
    let mut out = Vec::new();
    let refdes = |f: &FootprintInstance| -> &str {
        project.schematic.components.get(f.component).map_or("?", |c| c.refdes.as_str())
    };
    let name = |c: &crate::copper::Copper| copper_name(project, copper, c);

    // Copper by anchor point.
    let mut at_anchor: HashMap<Point, Vec<usize>> = HashMap::default();
    for (i, c) in copper.items.iter().enumerate() {
        for &p in &c.anchors {
            at_anchor.entry(p).or_default().push(i);
        }
    }
    let mut shorted: HashMap<u32, Vec<ObjectId>> = HashMap::default();
    for c in copper.items.iter().filter(|c| c.flag == Some(Flag::Short)) {
        shorted.entry(c.island).or_default().push(c.item.object());
    }

    // Images that leave no mark.
    for im in board.images.iter() {
        let file = project.images.get(im.image);
        let name = file.map_or("?", |f| f.name.as_str());
        let problem = match crate::art::convert(file.map_or("", |f| f.svg.as_str()), im.at.invert).as_ref() {
            Err(e) => Some(format!("Image {name} can't be drawn: {e}")),
            Ok(art) if art.shapes.is_empty() => Some(format!("Image {name} draws nothing")),
            Ok(_) => None,
        };
        out.extend(problem.map(|message| Violation {
            kind: ViolationKind::Image,
            message,
            pos: im.at.pos,
            objects: vec![ObjectId::BoardImage(im.id)],
            ..Default::default()
        }));
    }

    // Shorts: one per island with several nets.
    for (nets, at) in &copper.shorts {
        let island = at_anchor.get(at).and_then(|v| v.first()).map(|&i| copper.items[i].island);
        let objects = island.and_then(|i| shorted.get(&i)).cloned().unwrap_or_default();
        out.push(Violation {
            kind: ViolationKind::Short,
            message: format!("Short between {}", nets.join(" and ")),
            pos: *at,
            objects,
            key: short_key(nets),
            ..Default::default()
        });
    }

    // Clearance between copper of different islands (unless of the same net).
    let checked: Vec<usize> =
        (0..copper.items.len()).filter(|&i| !matches!(copper.items[i].item, CopperItem::Zone { .. })).collect();
    let clear = copper.clearances(rules);
    let bounds: Vec<Rect> = checked.iter().map(|&i| copper.items[i].geo.bounds().grow(clear.max)).collect();
    let mut seen: HashSet<(usize, usize)> = HashSet::default();
    Grid::new(&bounds).pairs(|i, j| {
        let (i, j) = (checked[i.min(j)], checked[i.max(j)]);
        let (a, b) = (&copper.items[i], &copper.items[j]);
        let clearance = clear.between(a.net, b.net);
        if a.layers & b.layers == 0
            || a.island == b.island
            || (a.net.is_some() && a.net == b.net)
            || !a.geo.bounds().grow(clearance).intersects(&b.geo.bounds())
        {
            return;
        }
        // Drawings are artwork: how they overlap each other is up to the artist.
        if matches!(a.item, CopperItem::Drawing { .. }) && matches!(b.item, CopperItem::Drawing { .. }) {
            return;
        }
        // Pads of one footprint are the footprint's business.
        if let (CopperItem::Pad { footprint: f, .. }, CopperItem::Pad { footprint: g, .. }) = (a.item, b.item)
            && f == g
        {
            return;
        }
        if !seen.insert((i, j)) {
            return;
        }
        let d = a.geo.distance(&b.geo);
        if d < clearance as f64 {
            out.push(Violation {
                kind: ViolationKind::Clearance,
                message: format!(
                    "{} and {}: {} apart (clearance {})",
                    name(a),
                    name(b),
                    fmt_mm(d),
                    fmt_mm(clearance as f64)
                ),
                pos: midpoint(a, b),
                objects: vec![a.item.object(), b.item.object()],
                ..Default::default()
            });
        }
    });

    // Clearance to non-plated holes, which pass through every copper layer. Zones are left
    // out as above, and so are the pads of the hole's own footprint (its business).
    for hole in &copper.npth_holes {
        for c in copper.query(hole.geo.bounds().grow(clear.max)) {
            if matches!(c.item, CopperItem::Zone { .. })
                || matches!(c.item, CopperItem::Pad { footprint, .. } if footprint == hole.footprint)
            {
                continue;
            }
            let clearance = clear.of(c.net).max(clear.default);
            let d = hole.geo.distance(&c.geo);
            if d >= clearance as f64 {
                continue;
            }
            let of = board.footprints.get(hole.footprint).map_or("?", refdes);
            let message = if d <= 0.0 {
                format!("{} crosses a non-plated hole of {of}", name(c))
            } else {
                format!(
                    "{} is {} from a non-plated hole of {of} (clearance {})",
                    name(c),
                    fmt_mm(d),
                    fmt_mm(clearance as f64)
                )
            };
            out.push(Violation {
                kind: ViolationKind::Clearance,
                message,
                pos: c.anchors[0],
                objects: vec![c.item.object(), ObjectId::Footprint(hole.footprint)],
                ..Default::default()
            });
        }
    }

    // Keepouts.
    for k in board.keepouts.iter().filter(|k| k.outline.len() >= 3) {
        let region = RegionIndex::new(&k.outline, &k.holes);
        let kb = Rect::union_all(k.outline.iter().map(|&p| Rect::from_points(p, p))).unwrap();
        let bits = board.copper_layers().filter(|l| k.on_layer(l.id)).fold(0, |a, l| a | layer_bit(l.id));
        for c in copper.items.iter().filter(|c| c.layers & bits != 0 && c.geo.bounds().intersects(&kb)) {
            let forbidden = match c.item {
                CopperItem::Pad { .. } => k.no_pads,
                CopperItem::Track(_) => k.no_tracks,
                CopperItem::Via(_) => k.no_vias,
                CopperItem::Zone { .. } | CopperItem::Drawing { .. } => false,
            };
            if forbidden && region.touches(&c.geo) {
                out.push(Violation {
                    kind: ViolationKind::Keepout,
                    message: format!("{} is inside a keepout", name(c)),
                    pos: c.anchors[0],
                    objects: vec![c.item.object(), ObjectId::Keepout(k.id)],
                    ..Default::default()
                });
            }
        }
        if k.no_footprints {
            for f in board.footprints.iter() {
                let copper_layer = if f.side == Side::Top { LayerId::TOP_COPPER } else { LayerId::BOTTOM_COPPER };
                let Some(def) = crate::query::footprint_of_instance(project, f) else { continue };
                let t = f.transform();
                let Some(r) = Rect::union_all(
                    def.graphics
                        .iter()
                        .filter(|g| g.layer == FootprintLayer::Courtyard && !g.back)
                        .map(|g| g.shape.transformed(&t).bounds()),
                ) else {
                    continue;
                };
                let rect = Geo::Polygon(vec![r.min, Point::new(r.max.x, r.min.y), r.max, Point::new(r.min.x, r.max.y)]);
                if k.on_layer(copper_layer) && r.intersects(&kb) && region.touches(&rect) {
                    out.push(Violation {
                        kind: ViolationKind::Keepout,
                        message: format!("{} is inside a keepout", refdes(f)),
                        pos: f.pos,
                        objects: vec![ObjectId::Footprint(f.id), ObjectId::Keepout(k.id)],
                        ..Default::default()
                    });
                }
            }
        }
    }

    // Board edge.
    if let Some(area) = crate::zones::board_area(board) {
        let rings: Vec<Vec<Point>> = area
            .iter()
            .map(|c| c.iter().map(|p| Point::new(p[0].round() as Coord, p[1].round() as Coord)).collect())
            .collect();
        let edges: Vec<Geo> = rings
            .iter()
            .flat_map(|r| (0..r.len()).map(move |i| Geo::Capsule { a: r[i], b: r[(i + 1) % r.len()], r: 0 }))
            .collect();
        for c in copper.items.iter().filter(|c| !matches!(c.item, CopperItem::Zone { .. })) {
            let p = c.anchors[0];
            let inside = rings.iter().filter(|r| crate::copper::point_in_polygon(p, r)).count() % 2 == 1;
            let near = edges.iter().map(|e| e.distance(&c.geo)).fold(f64::MAX, f64::min);
            if !inside || near < rules.edge_clearance as f64 {
                let message = if inside && near <= 0.0 {
                    format!("{} crosses the board edge", name(c))
                } else if inside {
                    format!(
                        "{} is {} from the board edge (clearance {})",
                        name(c),
                        fmt_mm(near),
                        fmt_mm(rules.edge_clearance as f64)
                    )
                } else {
                    format!("{} is outside the board", name(c))
                };
                out.push(Violation {
                    kind: ViolationKind::BoardEdge,
                    message,
                    pos: p,
                    objects: vec![c.item.object()],
                    ..Default::default()
                });
            }
        }
    }

    // Courtyards of footprints on the same side.
    let courtyards: Vec<(Id, &str, Side, Rect)> = board
        .footprints
        .iter()
        .filter_map(|f| {
            let def = crate::query::footprint_of_instance(project, f)?;
            let t = f.transform();
            let r = Rect::union_all(
                def.graphics
                    .iter()
                    .filter(|g| g.layer == FootprintLayer::Courtyard && !g.back)
                    .map(|g| g.shape.transformed(&t).bounds()),
            )?;
            Some((f.id, refdes(f), f.side, r))
        })
        .collect();
    let rects: Vec<Rect> = courtyards.iter().map(|c| c.3).collect();
    let mut seen: HashSet<(usize, usize)> = HashSet::default();
    Grid::new(&rects).pairs(|i, j| {
        let (i, j) = (i.min(j), i.max(j));
        let (a, b) = (&courtyards[i], &courtyards[j]);
        let overlap = Rect::from_points(
            Point::new(a.3.min.x.max(b.3.min.x), a.3.min.y.max(b.3.min.y)),
            Point::new(a.3.max.x.min(b.3.max.x), a.3.max.y.min(b.3.max.y)),
        );
        let overlaps =
            a.3.min.x.max(b.3.min.x) < a.3.max.x.min(b.3.max.x) && a.3.min.y.max(b.3.min.y) < a.3.max.y.min(b.3.max.y);
        if a.2 == b.2 && overlaps && seen.insert((i, j)) {
            out.push(Violation {
                kind: ViolationKind::Courtyard,
                message: format!("Courtyards of {} and {} overlap", a.1, b.1),
                pos: overlap.center(),
                objects: vec![ObjectId::Footprint(a.0), ObjectId::Footprint(b.0)],
                ..Default::default()
            });
        }
    });

    // Zones bind to a net by name, and follow a renamed one by a pad they remember
    // (`zone_net`); without that, or with the pad gone too, they are on none.
    for z in board.zones.iter().filter(|z| !z.net.is_empty() && copper.net_index(copper.zone_net(z)).is_none()) {
        out.push(Violation {
            kind: ViolationKind::ZoneNet,
            message: format!("Zone net {:?} has no pads on the board", z.net),
            pos: z.outline.first().copied().unwrap_or_default(),
            objects: vec![ObjectId::Zone(z.id)],
            ..Default::default()
        });
    }

    // Sizes.
    for t in board.tracks.iter().filter(|t| t.width < rules.min_track_width) {
        out.push(Violation {
            kind: ViolationKind::TrackWidth,
            message: format!(
                "Track width {} is below the minimum {}",
                fmt_mm(t.width as f64),
                fmt_mm(rules.min_track_width as f64)
            ),
            pos: Point::new((t.a.x + t.b.x) / 2, (t.a.y + t.b.y) / 2),
            objects: vec![ObjectId::Track(t.id)],
            ..Default::default()
        });
    }
    lines_and_texts(project, &mut out);
    let drill = |what: String, d: Coord, pos: Point, id: ObjectId| Violation {
        kind: ViolationKind::Drill,
        message: format!("{what} drill {} is below the minimum {}", fmt_mm(d as f64), fmt_mm(rules.min_drill as f64)),
        pos,
        objects: vec![id],
        ..Default::default()
    };
    let copper_layer = |l: LayerId| board.copper_layers().any(|c| c.id == l);
    for v in board.vias.iter() {
        let problem = if !copper_layer(v.from) || !copper_layer(v.to) {
            "joins a layer that isn't a copper layer of the board"
        } else if v.from == v.to {
            "joins no layers (both ends on the same layer)"
        } else if v.from.0 > v.to.0 {
            "spans backwards (its first layer is below the second)"
        } else {
            continue;
        };
        out.push(Violation {
            kind: ViolationKind::ViaSpan,
            message: format!("Via {problem}"),
            pos: v.pos,
            objects: vec![ObjectId::Via(v.id)],
            ..Default::default()
        });
    }
    for v in board.vias.iter().filter(|v| v.drill < rules.min_drill) {
        out.push(drill("Via".into(), v.drill, v.pos, ObjectId::Via(v.id)));
    }
    for f in board.footprints.iter() {
        let Some(def) = crate::query::footprint_of_instance(project, f) else { continue };
        let t = f.transform();
        for pad in def.pads.iter() {
            let Some(d) = pad.kind.drill().map(|d| d.w.min(d.h)) else { continue };
            if d < rules.min_drill {
                out.push(drill(
                    format!("Pad {}.{}", refdes(f), pad.name),
                    d,
                    t.point(pad.pos),
                    ObjectId::Footprint(f.id),
                ));
            }
        }
    }

    // Copper that touches no pad, and missing connections.
    for c in copper.flagged().filter(|c| c.flag == Some(Flag::Unconnected)) {
        out.push(Violation {
            kind: ViolationKind::Unconnected,
            message: format!("{} touches no pad", name(c)),
            pos: c.anchors[0],
            objects: vec![c.item.object()],
            ..Default::default()
        });
    }
    dangling(project, copper, &mut out);
    for r in &copper.ratsnest {
        let net = &copper.nets[r.net as usize];
        let mut objects: Vec<ObjectId> = [r.a, r.b]
            .iter()
            .flat_map(|p| at_anchor.get(p).into_iter().flatten())
            .filter(|&&i| copper.items[i].net == Some(r.net))
            .map(|&i| copper.items[i].item.object())
            .collect();
        objects.dedup();
        out.push(Violation {
            kind: ViolationKind::Unrouted,
            message: format!("{net}: unrouted connection ({})", fmt_mm((r.b - r.a).length())),
            pos: Point::new((r.a.x + r.b.x) / 2, (r.a.y + r.b.y) / 2),
            objects,
            net: Some(net.to_string()),
            ..Default::default()
        });
    }

    apply_settings(&mut out, &board.drc);
    out
}

/// Which copper touches which, for the checks of leftovers.
struct Contacts<'a> {
    copper: &'a BoardConnectivity,
    /// Zone fills can have many thousand vertices: indexed when first met.
    regions: HashMap<CopperItem, RegionIndex>,
}

impl Contacts<'_> {
    /// The layers on which other copper touches `geo`, a part of `item` (at least two of
    /// them, if there are: it stops looking then). `skip`: copper that doesn't count.
    fn layers(&mut self, item: &Copper, geo: &Geo, skip: &dyn Fn(&Copper) -> bool) -> LayerMask {
        let mut joined: LayerMask = 0;
        for c in self.copper.query(geo.bounds()) {
            let common = c.layers & item.layers;
            // What touches is on the same island (drawings are on none).
            if joined | common == joined || c.item == item.item || c.island != item.island || skip(c) {
                continue;
            }
            let touches = match &c.geo {
                Geo::Region { outer, holes } => {
                    self.regions.entry(c.item).or_insert_with(|| RegionIndex::new(outer, holes)).touches(geo)
                }
                other => other.touches(geo),
            };
            if touches {
                joined |= common;
            }
            if joined.count_ones() >= 2 {
                break;
            }
        }
        joined
    }
}

/// Leftovers, from rerouting say: vias whose copper meets other copper on fewer than two
/// of their layers, and tracks with an end that touches nothing. Copper that touches no
/// pad at all is reported as unconnected instead.
fn dangling(project: &Project, copper: &BoardConnectivity, out: &mut Vec<Violation>) {
    let board = &project.board;
    let mut contacts = Contacts { copper, regions: HashMap::default() };
    for c in copper.items.iter().filter(|c| c.flag != Some(Flag::Unconnected)) {
        let (kind, message, pos) = match c.item {
            // One on a single layer has a wrong span, which is reported.
            CopperItem::Via(_) if c.layers.count_ones() >= 2 => {
                let joined = contacts.layers(c, &c.geo, &|_| false);
                if joined.count_ones() >= 2 {
                    continue;
                }
                let layer = board.copper_layers().find(|l| layer_bit(l.id) == joined);
                let on = layer.map_or("no layer".to_string(), |l| format!("{} only", l.name));
                (ViolationKind::ViaDangling, format!("is connected on {on}"), c.anchors[0])
            }
            CopperItem::Track(id) => {
                let r = board.tracks.get(id).map_or(0, |t| t.width / 2);
                let [a, b] = c.anchors[..] else { continue };
                // The track it continues at its other end doesn't count: a piece shorter
                // than its width touches that with both ends.
                let mut loose = |end: Point, other: Point| {
                    let before = |o: &Copper| {
                        matches!(o.item, CopperItem::Track(_))
                            && o.anchors.contains(&other)
                            && !o.anchors.contains(&end)
                    };
                    contacts.layers(c, &Geo::Capsule { a: end, b: end, r }, &before) == 0
                };
                let end = if loose(a, b) {
                    a
                } else if loose(b, a) {
                    b
                } else {
                    continue;
                };
                (ViolationKind::TrackDangling, "has a loose end".into(), end)
            }
            _ => continue,
        };
        out.push(Violation {
            kind,
            message: format!("{} {message}", copper_name(project, copper, c)),
            pos,
            objects: vec![c.item.object()],
            ..Default::default()
        });
    }
}

fn midpoint(a: &crate::copper::Copper, b: &crate::copper::Copper) -> Point {
    let (ra, rb) = (a.geo.bounds(), b.geo.bounds());
    let (ca, cb) = (ra.center(), rb.center());
    Point::new((ca.x + cb.x) / 2, (ca.y + cb.y) / 2)
}
