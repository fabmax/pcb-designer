//! Board connectivity, ratsnest and layer stack: route small boards with commands.

use editor_core::connectivity::Connectivity;
use editor_core::copper::{BoardConnectivity, CopperItem, Flag, Geo};
use editor_core::query::{pad_positions, pin_positions};
use editor_core::{Command, Editor};
use model::builtin::{self, PART_HEADER_1X4, PART_LED, PART_RESISTOR};
use model::*;

struct B {
    ed: Editor,
}

impl B {
    fn new() -> Self {
        let mut ed = Editor::new(Project::new("test"));
        let parts = vec![PART_RESISTOR, PART_LED, PART_HEADER_1X4];
        ed.execute(Command::import_parts(&builtin::builtin_library(), &parts).unwrap()).unwrap();
        B { ed }
    }

    /// Place a part in the schematic; returns (symbol, footprint).
    fn place(&mut self, part: Id, x: f64) -> (Id, Id) {
        let c = self
            .ed
            .execute(Command::PlacePart {
                part,
                variant: None,
                sheet: None,
                pos: Point::mm(x, 0.0),
                rotation: Angle::ZERO,
                mirror: false,
                refdes: None,
                value: None,
            })
            .unwrap();
        let sym = c.ids().find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None }).unwrap();
        let fp = c.ids().find_map(|id| if let ObjectId::Footprint(f) = id { Some(f) } else { None }).unwrap();
        (sym, fp)
    }

    fn pin(&self, symbol: Id, name: &str) -> Point {
        pin_positions(self.ed.project(), symbol).into_iter().find(|p| p.1 == name).unwrap().2
    }

    fn pad(&self, footprint: Id, name: &str) -> Point {
        pad_positions(self.ed.project(), footprint).into_iter().find(|p| p.1 == name).unwrap().2
    }

    fn wire(&mut self, a: Point, b: Point) {
        let pts = if a.x == b.x || a.y == b.y { vec![a, b] } else { vec![a, Point::new(b.x, a.y), b] };
        self.ed.execute(Command::AddWire { sheet: None, points: pts }).unwrap();
    }

    /// A global label: its net keeps the plain name (local ones are `/NAME`).
    fn label(&mut self, pos: Point, name: &str) {
        let cmd = Command::AddLabel {
            sheet: None,
            pos,
            name: name.into(),
            kind: LabelKind::Global,
            shape: LabelShape::default(),
            style: None,
            rotation: Angle::ZERO,
        };
        self.ed.execute(cmd).unwrap();
    }

    fn move_fp(&mut self, fp: Id, x: f64, y: f64) {
        let pos = self.ed.project().board.footprints.get(fp).unwrap().pos;
        let delta = Point::mm(x, y) - pos;
        self.ed.execute(Command::Move { ids: vec![ObjectId::Footprint(fp)], delta, keep_connected: false }).unwrap();
    }

    fn track(&mut self, layer: LayerId, points: &[Point]) -> Id {
        let c = self
            .ed
            .execute(Command::AddTrack { layer, points: points.to_vec(), width: None, mids: Vec::new() })
            .unwrap();
        c.ids().find_map(|id| if let ObjectId::Track(t) = id { Some(t) } else { None }).unwrap()
    }

    fn via(&mut self, pos: Point) -> Id {
        let c = self.ed.execute(Command::AddVia { pos, diameter: None, drill: None, span: None }).unwrap();
        c.ids().find_map(|id| if let ObjectId::Via(v) = id { Some(v) } else { None }).unwrap()
    }

    fn bc(&self) -> BoardConnectivity {
        let p = self.ed.project();
        BoardConnectivity::build(p, &Connectivity::build(p))
    }
}

/// R1 and R2 in series, with labels IN (R1.1) and OUT (R2.2); footprints side by side.
fn series() -> (B, [Id; 2]) {
    let mut b = B::new();
    let (s1, f1) = b.place(PART_RESISTOR, 0.0);
    let (s2, f2) = b.place(PART_RESISTOR, 20.32);
    b.wire(b.pin(s1, "2"), b.pin(s2, "1"));
    b.label(b.pin(s1, "1"), "IN");
    b.label(b.pin(s2, "2"), "OUT");
    b.move_fp(f1, 10.0, 10.0);
    b.move_fp(f2, 20.0, 10.0);
    (b, [f1, f2])
}

#[test]
fn routing_removes_ratsnest_lines() {
    let (mut b, [f1, f2]) = series();
    let bc = b.bc();
    assert_eq!(bc.unrouted(), 1, "R1.2 to R2.1");
    let line = bc.ratsnest[0];
    let net = &bc.nets[line.net as usize];
    assert_eq!(net, "Net-(R1-2)");
    let (p1, p2) = (b.pad(f1, "2"), b.pad(f2, "1"));
    assert!([line.a, line.b].contains(&p1) && [line.a, line.b].contains(&p2));

    // A track between pad centers (any posture) routes it.
    let mid = Point::new((p1.x + p2.x) / 2, p1.y + 2_000_000);
    let t = b.track(LayerId::TOP_COPPER, &[p1, mid, p2]);
    let bc = b.bc();
    assert_eq!(bc.unrouted(), 0);
    assert_eq!(bc.net_of(CopperItem::Track(t)), Some("Net-(R1-2)"));
    assert!(bc.shorts.is_empty());

    // On the wrong layer, the SMD pads are not reached.
    b.ed.undo();
    b.track(LayerId::BOTTOM_COPPER, &[p1, p2]);
    assert_eq!(b.bc().unrouted(), 1);
}

#[test]
fn vias_connect_layers() {
    let (mut b, [f1, f2]) = series();
    let (p1, p2) = (b.pad(f1, "2"), b.pad(f2, "1"));
    let (v1, v2) = (p1 + Point::mm(0.0, -3.0), p2 + Point::mm(0.0, -3.0));
    b.track(LayerId::TOP_COPPER, &[p1, v1]);
    let via = b.via(v1);
    b.track(LayerId::BOTTOM_COPPER, &[v1, v2]);
    let bc = b.bc();
    assert_eq!(bc.unrouted(), 1, "still open at the second via");
    assert_eq!(bc.net_of(CopperItem::Via(via)), Some("Net-(R1-2)"));
    // The ratsnest now starts at the end of the routed copper, not at the pad.
    let line = bc.ratsnest[0];
    assert!([line.a, line.b].contains(&v2) && [line.a, line.b].contains(&p2), "{line:?}");
    b.via(v2);
    b.track(LayerId::TOP_COPPER, &[v2, p2]);
    assert_eq!(b.bc().unrouted(), 0);
}

#[test]
fn shorts_are_reported() {
    let (mut b, [f1, f2]) = series();
    // IN to OUT directly.
    b.track(
        LayerId::TOP_COPPER,
        &[b.pad(f1, "1"), b.pad(f1, "1") + Point::mm(0.0, 5.0), b.pad(f2, "2") + Point::mm(0.0, 5.0), b.pad(f2, "2")],
    );
    let bc = b.bc();
    assert_eq!(bc.shorts.len(), 1);
    assert_eq!(bc.shorts[0].0, vec!["IN".to_string(), "OUT".to_string()]);
}

#[test]
fn through_hole_pads_are_on_all_layers() {
    let mut b = B::new();
    let (sj, fj) = b.place(PART_HEADER_1X4, 0.0);
    let (sr, fr) = b.place(PART_RESISTOR, 20.32);
    b.wire(b.pin(sj, "1"), b.pin(sr, "1"));
    b.move_fp(fj, 0.0, 0.0);
    b.move_fp(fr, 10.0, 0.0);
    let (pj, pr) = (b.pad(fj, "1"), b.pad(fr, "1"));
    // Bottom track from the header pad, via, top track to the SMD pad.
    let v = Point::new(pr.x, pj.y - 3_000_000);
    b.track(LayerId::BOTTOM_COPPER, &[pj, Point::new(pj.x, v.y), v]);
    b.via(v);
    b.track(LayerId::TOP_COPPER, &[v, pr]);
    assert_eq!(b.bc().unrouted(), 0);
}

#[test]
fn small_led_board_fully_routed() {
    // J1 (power in) → R1 → D1 → J1 GND, every connection routed on the top layer.
    let mut b = B::new();
    let (sj, fj) = b.place(PART_HEADER_1X4, 0.0);
    let (sr, fr) = b.place(PART_RESISTOR, 20.32);
    let (sd, fd) = b.place(PART_LED, 40.64);
    b.wire(b.pin(sr, "2"), b.pin(sd, "A"));
    b.label(b.pin(sj, "1"), "VIN");
    b.label(b.pin(sr, "1"), "VIN");
    b.label(b.pin(sj, "4"), "GND");
    b.label(b.pin(sd, "K"), "GND");
    b.move_fp(fj, 0.0, 0.0);
    b.move_fp(fr, 10.0, 0.0);
    b.move_fp(fd, 20.0, 0.0);
    assert_eq!(b.bc().unrouted(), 3);
    let route = |b: &mut B, a: Point, c: Point, dy: f64| {
        let y = a.y.max(c.y) + mm(dy);
        b.track(LayerId::TOP_COPPER, &[a, Point::new(a.x, y), Point::new(c.x, y), c]);
    };
    let (a, c) = (b.pad(fj, "1"), b.pad(fr, "1"));
    route(&mut b, a, c, 3.0);
    // LED: pad 1 = K, pad 2 = A.
    let (a, c) = (b.pad(fr, "2"), b.pad(fd, "2"));
    route(&mut b, a, c, 2.0);
    // GND below the parts.
    let (g1, g2) = (b.pad(fj, "4"), b.pad(fd, "1"));
    let y = g1.y.min(g2.y) - mm(3.0);
    b.track(
        LayerId::TOP_COPPER,
        &[g1, Point::new(g1.x + mm(2.0), g1.y), Point::new(g1.x + mm(2.0), y), Point::new(g2.x, y), g2],
    );
    let bc = b.bc();
    assert!(bc.shorts.is_empty(), "{:?}", bc.shorts);
    assert_eq!(bc.unrouted(), 0, "{:?}", bc.ratsnest);
}

#[test]
fn layer_stack_changes_are_undoable() {
    let (mut b, [f1, _]) = series();
    b.ed.execute(Command::SetCopperLayers { count: 4 }).unwrap();
    let names: Vec<String> = b.ed.project().board.copper_layers().map(|l| l.name.clone()).collect();
    assert_eq!(names, ["Top", "Inner 1", "Inner 2", "Bottom"]);
    let p = b.pad(f1, "1");
    b.track(LayerId::inner(2), &[p, p + Point::mm(5.0, 0.0)]);
    let err = b.ed.execute(Command::SetCopperLayers { count: 2 }).unwrap_err();
    assert!(err.to_string().contains("Inner 2"), "{err}");
    assert!(b.ed.execute(Command::SetCopperLayers { count: 3 }).is_err(), "odd");
    b.ed.undo(); // the track
    let c = b.ed.execute(Command::SetCopperLayers { count: 2 }).unwrap();
    assert!(c.setup.is_some());
    assert_eq!(b.ed.project().board.copper_layers().count(), 2);
    b.ed.undo();
    assert_eq!(b.ed.project().board.copper_layers().count(), 4);
    b.ed.undo();
    assert_eq!(b.ed.project().board.copper_layers().count(), 2);
    b.ed.redo();
    assert_eq!(b.ed.project().board.copper_layers().count(), 4);

    let mut rules = b.ed.project().board.rules.clone();
    rules.track_width = mm(0.4);
    b.ed.execute(Command::SetDesignRules { rules }).unwrap();
    let t = b.track(LayerId::TOP_COPPER, &[p, p + Point::mm(0.0, 5.0)]);
    assert_eq!(b.ed.project().board.tracks.get(t).unwrap().width, mm(0.4));
    rules = b.ed.project().board.rules.clone();
    rules.via_diameter = rules.via_drill;
    assert!(b.ed.execute(Command::SetDesignRules { rules }).is_err());
}

#[test]
fn the_stackup_is_set_and_undone() {
    let mut ed = Editor::new(Project::new("T"));
    assert_eq!(ed.project().board.stackup.thickness, mm(1.6));
    let stackup = Stackup { thickness: mm(0.8), finish: Finish::Enig, ..Stackup::default() };
    ed.execute(Command::SetStackup { stackup: stackup.clone() }).unwrap();
    assert_eq!(ed.project().board.stackup, stackup);
    ed.undo();
    assert_eq!(ed.project().board.stackup, Stackup::default());
    // Copper thicker than the board is refused.
    let thin = Stackup { thickness: mm(0.06), ..Stackup::default() };
    assert!(ed.execute(Command::SetStackup { stackup: thin }).is_err());
}

// ---- Schematic edits on a routed board: copper is kept and flagged, never deleted.

/// `series()` with R1.2–R2.1 routed on top. Returns the track.
fn routed_series() -> (B, [Id; 2], Id) {
    let (mut b, fps) = series();
    let (p1, p2) = (b.pad(fps[0], "2"), b.pad(fps[1], "1"));
    let t = b.track(LayerId::TOP_COPPER, &[p1, p2]);
    assert_eq!(b.bc().unrouted(), 0);
    (b, fps, t)
}

fn symbol_of(b: &B, fp: Id) -> Id {
    let c = b.ed.project().board.footprints.get(fp).unwrap().component;
    b.ed.project().schematic.symbols_of(c).next().unwrap().id
}

#[test]
fn rewiring_the_schematic_flags_tracks_as_shorts() {
    let (mut b, [f1, _], t) = routed_series();
    // R1.2 moves to net IN: the routed track now joins IN and R2.1.
    let wire = b.ed.project().schematic.wires.iter().next().unwrap().id;
    b.ed.execute(Command::Delete { ids: vec![ObjectId::Wire(wire)] }).unwrap();
    let s1 = symbol_of(&b, f1);
    b.label(b.pin(s1, "2"), "IN");
    let bc = b.bc();
    assert!(b.ed.project().board.tracks.contains(t), "kept");
    assert_eq!(bc.get(CopperItem::Track(t)).unwrap().flag, Some(Flag::Short));
    assert_eq!(bc.shorts.len(), 1);
    assert!(bc.shorts[0].0.contains(&"IN".to_string()));
    // Undo restores a clean board.
    b.ed.undo();
    b.ed.undo();
    let bc = b.bc();
    assert!(bc.flagged().next().is_none() && bc.shorts.is_empty() && bc.unrouted() == 0);
}

#[test]
fn deleting_a_component_leaves_its_copper_flagged() {
    let (mut b, [f1, f2], t) = routed_series();
    let p = b.pad(f2, "2");
    let stub = b.track(LayerId::TOP_COPPER, &[p, p + Point::mm(0.0, 3.0)]);
    let pos = b.ed.project().board.footprints.get(f2).unwrap().pos;
    let s2 = symbol_of(&b, f2);
    b.ed.execute(Command::Delete { ids: vec![ObjectId::Symbol(s2)] }).unwrap();
    assert!(!b.ed.project().board.footprints.contains(f2), "footprint follows the schematic");
    let bc = b.bc();
    assert_eq!(bc.get(CopperItem::Track(stub)).unwrap().flag, Some(Flag::Unconnected));
    // Still touching R1's pad: keeps that net.
    assert_eq!(bc.get(CopperItem::Track(t)).unwrap().flag, None);
    assert_eq!(bc.net_of(CopperItem::Track(t)), Some("Net-(R1-2)"));
    b.ed.undo();
    assert_eq!(b.ed.project().board.footprints.get(f2).unwrap().pos, pos, "back where it was");
    assert!(b.bc().flagged().next().is_none());
    let _ = f1;
}

#[test]
fn renaming_nets_and_references_moves_routed_copper_along() {
    let (mut b, [f1, f2], t) = routed_series();
    // Label the routed net: the track takes the name.
    let s1 = symbol_of(&b, f1);
    b.label(b.pin(s1, "2"), "MID");
    assert_eq!(b.bc().net_of(CopperItem::Track(t)), Some("MID"));
    // Rename the label.
    let mut label = b.ed.project().schematic.labels.iter().find(|l| l.name == "MID").unwrap().clone();
    label.name = "DIVIDER".into();
    b.ed.execute(Command::Update { objects: vec![Object::Label(label)] }).unwrap();
    // Swap reference designators: placements belong to components, not names.
    let c1 = b.ed.project().board.footprints.get(f1).unwrap().component;
    let c2 = b.ed.project().board.footprints.get(f2).unwrap().component;
    for (c, r) in [(c1, "R9"), (c2, "R1"), (c1, "R2")] {
        b.ed.execute(Command::SetComponent { id: c, refdes: Some(r.into()), value: None, variant: None }).unwrap();
    }
    let bc = b.bc();
    assert_eq!(bc.net_of(CopperItem::Track(t)), Some("DIVIDER"));
    assert!(bc.flagged().next().is_none() && bc.shorts.is_empty() && bc.unrouted() == 0);
    assert_eq!(b.ed.project().board.footprints.get(f1).unwrap().component, c1);
}

#[test]
fn changing_the_footprint_variant_updates_copper() {
    let (mut b, [f1, _], t) = routed_series();
    let c1 = b.ed.project().board.footprints.get(f1).unwrap().component;
    let v0805 = b.ed.project().library.parts.get(PART_RESISTOR).unwrap().variants[1].id;
    let before = b.pad(f1, "2");
    b.ed.execute(Command::SetComponent { id: c1, refdes: None, value: None, variant: Some(v0805) }).unwrap();
    let after = b.pad(f1, "2");
    assert_ne!(before, after, "0805 pads are further apart");
    let bc = b.bc();
    // The track ends inside the bigger pad: still connected, nothing flagged.
    assert_eq!(bc.net_of(CopperItem::Track(t)), Some("Net-(R1-2)"));
    assert!(bc.flagged().next().is_none());
    assert_eq!(bc.unrouted(), 0);
}

#[test]
fn flipping_a_footprint_disconnects_top_tracks() {
    let (mut b, [f1, _], _) = routed_series();
    let x = b.ed.project().board.footprints.get(f1).unwrap().pos.x;
    b.ed.execute(Command::FlipSide { ids: vec![ObjectId::Footprint(f1)], axis_x: x, keep_connected: false }).unwrap();
    assert_eq!(b.bc().unrouted(), 1, "SMD pads moved to the bottom");
}

// ---- Copper zones

fn add_zone(b: &mut B, layer: LayerId, net: &str, r: Rect, priority: u32) -> Id {
    let id = Id::new();
    let outline = vec![r.min, Point::new(r.max.x, r.min.y), r.max, Point::new(r.min.x, r.max.y)];
    let zone = Zone { id, priority, ..Zone::new(layer, net, outline) };
    b.ed.execute(Command::Insert { objects: vec![Object::Zone(zone)] }).unwrap();
    id
}

fn add_outline(b: &mut B, r: Rect) {
    let g = BoardGraphic {
        id: Id::new(),
        layer: LayerId::OUTLINE,
        shape: Shape::Rect { a: r.min, b: r.max, width: 100_000, fill: false, dash: None, radius: 0 },
    };
    b.ed.execute(Command::Insert { objects: vec![Object::BoardGraphic(g)] }).unwrap();
}

/// `series()` with R1.1 and R2.2 both on GND, a board outline and a GND zone on top.
fn grounded() -> (B, [Id; 2], Id) {
    let (mut b, fps) = series();
    let labels: Vec<NetLabel> = b.ed.project().schematic.labels.iter().cloned().collect();
    for mut l in labels {
        l.name = "GND".into();
        b.ed.execute(Command::Update { objects: vec![Object::Label(l)] }).unwrap();
    }
    add_outline(&mut b, Rect::from_points(Point::mm(0.0, 0.0), Point::mm(30.0, 20.0)));
    let z = add_zone(
        &mut b,
        LayerId::TOP_COPPER,
        "GND",
        Rect::from_points(Point::mm(-5.0, -5.0), Point::mm(35.0, 25.0)),
        0,
    );
    (b, fps, z)
}

#[test]
fn zones_connect_their_net() {
    let (b, [f1, f2], z) = grounded();
    let bc = b.bc();
    let fill = bc.fills.iter().find(|f| f.zone == z).unwrap();
    assert_eq!(fill.shapes.len(), 1, "one connected fill");
    // GND (R1.1, R2.2) is connected by the zone; only R1.2–R2.1 remains.
    assert_eq!(bc.unrouted(), 1, "{:?}", bc.ratsnest);
    assert_eq!(bc.nets[bc.ratsnest[0].net as usize], "Net-(R1-2)");
    assert!(bc.shorts.is_empty());
    let zone_item = bc.get(CopperItem::Zone { zone: z, part: 0 }).unwrap();
    assert_eq!(bc.net_of(zone_item.item), Some("GND"));
    let _ = (f1, f2);
}

#[test]
fn zone_fill_keeps_clearance_and_edge_distance() {
    let (mut b, [f1, f2], _) = grounded();
    // Route the other net through the zone.
    let (p1, p2) = (b.pad(f1, "2"), b.pad(f2, "1"));
    b.track(LayerId::TOP_COPPER, &[p1, p1 + Point::mm(0.0, 4.0), p2 + Point::mm(0.0, 4.0), p2]);
    let bc = b.bc();
    assert_eq!(bc.unrouted(), 0);
    assert!(bc.shorts.is_empty());
    let clearance = b.ed.project().board.rules.clearance as f64;
    let zones: Vec<_> = bc.items.iter().filter(|c| matches!(c.item, CopperItem::Zone { .. })).collect();
    for other in bc.items.iter().filter(|c| c.net != zones[0].net && !matches!(c.item, CopperItem::Zone { .. })) {
        for z in &zones {
            let d = z.geo.distance(&other.geo);
            assert!(d >= clearance - 1_000.0, "{:?} is {d} nm from the zone", other.item);
        }
    }
    // Inside the board outline by the edge clearance.
    for z in &zones {
        let r = z.geo.bounds();
        assert!(r.min.x >= mm(0.5) - 1_000 && r.min.y >= mm(0.5) - 1_000, "{r:?}");
        assert!(r.max.x <= mm(29.5) + 1_000 && r.max.y <= mm(19.5) + 1_000, "{r:?}");
    }
}

#[test]
fn own_pads_get_thermal_reliefs() {
    let (b, [f1, _], z) = grounded();
    let bc = b.bc();
    let zone = &bc.get(CopperItem::Zone { zone: z, part: 0 }).unwrap().geo;
    let c = b.pad(f1, "1");
    let fp = b.ed.project().board.footprints.get(f1).unwrap();
    let pad = editor_core::query::footprint_of_instance(b.ed.project(), fp)
        .unwrap()
        .pads
        .iter()
        .find(|p| p.name == "1")
        .unwrap()
        .clone();
    let (hw, hh) = (pad.size.w / 2, pad.size.h / 2);
    let gap = b.ed.project().board.rules.thermal_gap;
    // In the gap diagonally: no copper. On the spoke: copper.
    assert!(!zone.contains(c + Point::new(hw + gap / 2, hh + gap / 2)));
    assert!(zone.contains(c + Point::new(hw + gap / 2, 0)));
    assert!(zone.contains(c + Point::new(0, -(hh + gap / 2))));
    // And around it the zone is solid again.
    assert!(zone.contains(c + Point::new(hw + gap * 2, hh + gap * 2)));
}

#[test]
fn islands_without_their_net_are_removed() {
    let (mut b, _) = series();
    // A zone of a net that has no copper in it fills nothing.
    let z =
        add_zone(&mut b, LayerId::TOP_COPPER, "IN", Rect::from_points(Point::mm(50.0, 50.0), Point::mm(60.0, 60.0)), 0);
    let bc = b.bc();
    assert!(bc.fills.iter().find(|f| f.zone == z).unwrap().shapes.is_empty());
}

#[test]
fn higher_priority_zones_win() {
    let (mut b, [_, f2], z_gnd) = grounded();
    // A small zone of R2.1's net around R2, with higher priority.
    let p = b.pad(f2, "1");
    let r = Rect::from_points(p - Point::mm(3.0, 3.0), p + Point::mm(1.0, 3.0));
    let z_hi = add_zone(&mut b, LayerId::TOP_COPPER, "Net-(R1-2)", r, 5);
    let bc = b.bc();
    let hi = bc.fills.iter().find(|f| f.zone == z_hi).unwrap();
    assert!(!hi.shapes.is_empty());
    // The GND zone keeps its clearance from the higher-priority fill.
    let clearance = b.ed.project().board.rules.clearance as f64;
    let gnd_parts: Vec<_> =
        bc.items.iter().filter(|c| matches!(c.item, CopperItem::Zone { zone, .. } if zone == z_gnd)).collect();
    let hi_part = bc.get(CopperItem::Zone { zone: z_hi, part: 0 }).unwrap();
    for g in gnd_parts {
        assert!(g.geo.distance(&hi_part.geo) >= clearance - 1_000.0);
    }
    assert!(bc.shorts.is_empty(), "{:?}", bc.shorts);
}

#[test]
fn stitching_vias_join_the_zone() {
    let (mut b, _, _) = grounded();
    let via = b.via(Point::mm(5.0, 5.0));
    let bc = b.bc();
    assert_eq!(bc.net_of(CopperItem::Via(via)), Some("GND"));
    assert!(bc.flagged().next().is_none());
}

#[test]
fn tracks_without_a_net_keep_clear_of_the_zone() {
    let (mut b, _, z) = grounded();
    let (a, c) = (Point::mm(10.0, 15.0), Point::mm(20.0, 15.0));
    let track = b.track(LayerId::TOP_COPPER, &[a, c]);
    let bc = b.bc();
    // Not the zone's net: it touches no pad, and the fill keeps the clearance round it.
    assert_eq!(bc.net_of(CopperItem::Track(track)), None);
    assert!(bc.shorts.is_empty());
    let clearance = b.ed.project().board.rules.clearance as f64;
    let geo = &bc.get(CopperItem::Track(track)).unwrap().geo;
    for zone in bc.items.iter().filter(|c| matches!(c.item, CopperItem::Zone { zone, .. } if zone == z)) {
        let d = zone.geo.distance(geo);
        assert!(d >= clearance - 1_000.0, "{d} nm from the zone");
    }
}

/// A 20 × 10 mm zone without a net, and the shapes it fills around `obstacles` (tracks
/// 0.2 mm wide; the clearance is 0.2 mm, so the copper starts 0.3 mm from their line).
fn filled_around(obstacles: &[[Point; 2]]) -> Vec<Geo> {
    let (mut b, _) = series();
    let fps: Vec<ObjectId> = b.ed.project().board.footprints.iter().map(|f| ObjectId::Footprint(f.id)).collect();
    b.ed.execute(Command::Move { ids: fps, delta: Point::mm(100.0, 0.0), keep_connected: false }).unwrap();
    let mut rules = b.ed.project().board.rules.clone();
    (rules.min_track_width, rules.clearance) = (mm(0.15), mm(0.2));
    b.ed.execute(Command::SetDesignRules { rules }).unwrap();
    for &[a, c] in obstacles {
        let t = Track { id: Id::new(), layer: LayerId::TOP_COPPER, a, b: c, mid: None, width: mm(0.2), locked: false };
        b.ed.execute(Command::Insert { objects: vec![Object::Track(t)] }).unwrap();
    }
    let z = add_zone(&mut b, LayerId::TOP_COPPER, "", Rect::from_points(Point::ZERO, Point::mm(20.0, 10.0)), 0);
    let bc = b.bc();
    let parts = bc.items.iter().filter(|c| matches!(c.item, CopperItem::Zone { zone, .. } if zone == z));
    parts.map(|c| c.geo.clone()).collect()
}

#[test]
fn zones_have_no_copper_thinner_than_the_minimum_track_width() {
    // A wall across the zone with a channel `gap` wide between two lines along it.
    let channel = |gap: f64| {
        let (lo, hi) = (5.0 - gap / 2.0 - 0.3, 5.0 + gap / 2.0 + 0.3);
        let line = |x0, y0, x1, y1| [Point::mm(x0, y0), Point::mm(x1, y1)];
        filled_around(&[
            line(10.0, -1.0, 10.0, lo),
            line(10.0, 11.0, 10.0, hi),
            line(8.0, lo, 12.0, lo),
            line(8.0, hi, 12.0, hi),
        ])
    };
    let mid = Point::mm(10.0, 5.0);
    for (gap, stays) in [(0.05, false), (0.14, false), (0.16, true), (0.2, true)] {
        let parts = channel(gap);
        assert_eq!(parts.len(), if stays { 1 } else { 2 }, "a channel of {gap} mm");
        assert_eq!(parts.iter().any(|g| g.contains(mid)), stays, "a channel of {gap} mm");
    }
}

#[test]
fn a_short_pinch_parts_a_zone_too() {
    // Two round track ends facing each other: discs of the minimum width from both sides
    // still meet between them when the gap is only a little too small.
    let pinch = |gap: f64| {
        let (lo, hi) = (5.0 - gap / 2.0 - 0.3, 5.0 + gap / 2.0 + 0.3);
        filled_around(&[[Point::mm(10.0, -1.0), Point::mm(10.0, lo)], [Point::mm(10.0, 11.0), Point::mm(10.0, hi)]])
    };
    for (gap, parts) in [(0.05, 2), (0.135, 2), (0.145, 2), (0.16, 1), (0.3, 1)] {
        let fill = pinch(gap);
        assert_eq!(fill.len(), parts, "a pinch of {gap} mm");
        if let [a, b] = &fill[..] {
            assert!(a.distance(b) >= mm(0.1) as f64, "{} nm apart", a.distance(b));
        }
    }
}

#[test]
fn removing_thin_copper_leaves_the_rest_as_it_was() {
    let area = |g: &Geo| match g {
        Geo::Region { outer, holes } => {
            let a = |c: &Vec<Point>| {
                (0..c.len())
                    .map(|i| (c[i], c[(i + 1) % c.len()]))
                    .fold(0.0, |s, (p, q)| s + (p.x as f64 * q.y as f64 - q.x as f64 * p.y as f64) / 2e12)
            };
            (outer.len(), a(outer).abs() - holes.iter().map(|h| a(h).abs()).sum::<f64>())
        }
        g => panic!("{g:?}"),
    };
    // Nothing thin: not even the corners change.
    let parts = filled_around(&[]);
    let (corners, size) = area(&parts[0]);
    assert_eq!((corners, size), (4, 200.0));
    for p in [Point::mm(0.0, 5.0), Point::mm(20.0, 5.0), Point::mm(10.0, 0.0), Point::mm(10.0, 10.0)] {
        assert!(parts[0].distance(&Geo::Capsule { a: p, b: p, r: 0 }) < 10.0, "the edge at {p:?} moved");
    }
}

#[test]
fn spokes_set_thinner_than_the_minimum_track_width_stay() {
    let (mut b, _, z) = grounded();
    let min = b.ed.project().board.rules.min_track_width;
    for spoke in [min, min / 2] {
        update_zone(&mut b, z, |z| z.thermal_spoke = Some(spoke));
        assert_eq!(b.bc().unrouted(), 1, "spokes of {spoke} nm still connect the pads");
    }
}

#[test]
fn a_zone_can_have_its_own_minimum_width() {
    // The thermal spokes (0.5 mm) of solid pads don't matter; a 0.3 mm neck does.
    let (mut b, _, _) = grounded();
    let p = |x, y| Point::mm(x, y);
    let outline = vec![
        p(2.0, 14.0),
        p(8.0, 14.0),
        p(8.0, 15.85),
        p(12.0, 15.85),
        p(12.0, 14.0),
        p(18.0, 14.0),
        p(18.0, 18.0),
        p(12.0, 18.0),
        p(12.0, 16.15),
        p(8.0, 16.15),
        p(8.0, 18.0),
        p(2.0, 18.0),
    ];
    let zone = Zone { connection: ZoneConnection::Solid, ..Zone::new(LayerId::BOTTOM_COPPER, "", outline) };
    let id = zone.id;
    b.ed.execute(Command::Insert { objects: vec![Object::Zone(zone)] }).unwrap();
    let set_board_min = |b: &mut B, v: f64| {
        let mut rules = b.ed.project().board.rules.clone();
        rules.min_track_width = mm(v);
        b.ed.execute(Command::SetDesignRules { rules }).unwrap();
    };
    let neck = p(10.0, 16.0);
    assert!(filled(&b.bc(), id, neck), "the board's minimum is thinner");
    update_zone(&mut b, id, |z| z.min_width = Some(mm(0.35)));
    assert!(!filled(&b.bc(), id, neck), "the zone's own");
    set_board_min(&mut b, 0.4);
    update_zone(&mut b, id, |z| z.min_width = Some(mm(0.2)));
    assert!(filled(&b.bc(), id, neck), "the zone's own wins over a larger one of the board");
    update_zone(&mut b, id, |z| z.min_width = Some(0));
    assert!(filled(&b.bc(), id, neck), "0: no limit");
    update_zone(&mut b, id, |z| z.min_width = None);
    assert!(!filled(&b.bc(), id, neck), "the board's by default");
}

/// A document of [`grounded`] with a stitching via (no track) in the zone.
fn grounded_doc() -> (editor_core::DocCore, Id, Id) {
    let (b, _, z) = grounded();
    let mut doc = editor_core::DocCore::new(b.ed.project().clone());
    let add = Command::AddVia { pos: Point::mm(4.0, 16.0), diameter: None, drill: None, span: None };
    doc.execute(add).unwrap();
    let via = doc.project().board.vias.iter().next().unwrap().id;
    (doc, z, via)
}

#[test]
fn manual_zones_wait_to_be_filled() {
    let (mut doc, z, via) = grounded_doc();
    assert!(doc.current_copper().unfilled.is_empty() && !doc.has_passing_fills());
    let filled = doc.copper().clone();
    let zone = Zone { manual_fill: true, ..doc.project().board.zones.get(z).unwrap().clone() };
    doc.execute(Command::Update { objects: vec![Object::Zone(zone)] }).unwrap();
    let copper = doc.current_copper();
    assert!(copper.fills.is_empty() && copper.unfilled == [z]);
    // What it would connect counts as connected.
    assert_eq!(copper.unrouted(), filled.unrouted());
    assert_eq!(copper.net_of(CopperItem::Via(via)), Some("GND"));
    assert!(copper.flagged().next().is_none() && copper.shorts.is_empty());
    // Checks and exports see it filled, and leave it as it is.
    assert_eq!(doc.filled().1.fills, filled.fills);
    doc.run_drc();
    assert!(doc.copper().fills.is_empty());
    // Asked for: until the next edit.
    doc.fill_zones();
    assert_eq!(doc.copper().fills, filled.fills);
    assert!(doc.has_passing_fills());
    doc.execute(Command::Move { ids: vec![ObjectId::Via(via)], delta: Point::mm(1.0, 0.0), keep_connected: false })
        .unwrap();
    assert!(doc.current_copper().fills.is_empty());
    doc.fill_zones();
    doc.clear_fills();
    assert!(doc.copper().fills.is_empty() && !doc.has_passing_fills());
}

#[test]
fn slow_fills_wait_to_be_asked_for() {
    let (mut doc, z, via) = grounded_doc();
    let nudge = |doc: &mut editor_core::DocCore| {
        let ids = vec![ObjectId::Via(via)];
        doc.execute(Command::Move { ids, delta: Point::mm(0.1, 0.0), keep_connected: false }).unwrap();
        doc.update_connectivity(false);
        !doc.copper().fills.is_empty()
    };
    assert!(nudge(&mut doc), "no limit");
    doc.fill_limit = std::time::Duration::ZERO;
    assert!(!nudge(&mut doc), "every fill is too slow");
    doc.fill_zones();
    assert!(!doc.copper().fills.is_empty() && doc.has_passing_fills());
    assert!(!nudge(&mut doc));
    // Editing the zone itself shows what came of it, after the drag.
    let zone = Zone { priority: 1, ..doc.project().board.zones.get(z).unwrap().clone() };
    doc.execute(Command::Update { objects: vec![Object::Zone(zone)] }).unwrap();
    doc.update_connectivity(true);
    assert!(doc.copper().fills.is_empty(), "not while dragging");
    doc.update_connectivity(false);
    assert!(!doc.copper().fills.is_empty());
    assert!(!nudge(&mut doc));
    doc.fill_limit = std::time::Duration::MAX;
    assert!(nudge(&mut doc), "fast enough again");
}

// ---- Zone settings and keepouts

fn rect_points(a: (f64, f64), b: (f64, f64)) -> Vec<Point> {
    vec![Point::mm(a.0, a.1), Point::mm(b.0, a.1), Point::mm(b.0, b.1), Point::mm(a.0, b.1)]
}

fn update_zone(b: &mut B, z: Id, f: impl FnOnce(&mut Zone)) {
    let mut zone = b.ed.project().board.zones.get(z).unwrap().clone();
    f(&mut zone);
    b.ed.execute(Command::Update { objects: vec![Object::Zone(zone)] }).unwrap();
}

fn filled(bc: &BoardConnectivity, zone: Id, p: Point) -> bool {
    bc.items.iter().any(|c| matches!(c.item, CopperItem::Zone { zone: z, .. } if z == zone) && c.geo.contains(p))
}

fn add_keepout(b: &mut B, k: Keepout) -> Id {
    let id = k.id;
    b.ed.execute(Command::Insert { objects: vec![Object::Keepout(k)] }).unwrap();
    id
}

fn drc(b: &B) -> Vec<editor_core::drc::Violation> {
    editor_core::drc::run(b.ed.project(), &b.bc())
}

#[test]
fn zone_holes_and_keepouts() {
    let (mut b, _, gnd) = grounded();
    let inside = Point::mm(4.0, 4.0);
    assert!(filled(&b.bc(), gnd, inside));
    update_zone(&mut b, gnd, |z| z.holes = vec![rect_points((2.0, 2.0), (6.0, 6.0))]);
    let bc = b.bc();
    assert!(!filled(&bc, gnd, inside), "the hole stays empty");
    assert!(filled(&bc, gnd, Point::mm(7.0, 4.0)));

    // A lower-priority zone without a net fills the hole, it's not a keepout.
    let isolated =
        add_zone(&mut b, LayerId::TOP_COPPER, "", Rect::from_points(Point::mm(1.0, 1.0), Point::mm(7.0, 7.0)), 0);
    update_zone(&mut b, gnd, |z| z.priority = 1);
    assert!(filled(&b.bc(), isolated, inside), "zones without a net keep all their islands");
    assert!(drc(&b).iter().all(|v| v.kind != editor_core::drc::ViolationKind::ZoneNet), "no net on purpose");

    // A keepout keeps every zone out, on its layers only.
    let k = add_keepout(&mut b, Keepout::new(vec![LayerId::BOTTOM_COPPER], rect_points((2.0, 2.0), (6.0, 6.0))));
    assert!(filled(&b.bc(), isolated, inside), "other layer");
    let mut keepout = b.ed.project().board.keepouts.get(k).unwrap().clone();
    keepout.layers.clear();
    b.ed.execute(Command::Update { objects: vec![Object::Keepout(keepout)] }).unwrap();
    assert!(!filled(&b.bc(), isolated, inside), "all layers");

    // Holes and keepouts move with their object.
    let delta = Point::mm(1.0, 0.0);
    b.ed.execute(Command::Move { ids: vec![ObjectId::Zone(gnd), ObjectId::Keepout(k)], delta, keep_connected: false })
        .unwrap();
    let board = &b.ed.project().board;
    assert_eq!(board.zones.get(gnd).unwrap().holes[0][0], Point::mm(3.0, 2.0));
    assert_eq!(board.keepouts.get(k).unwrap().outline[0], Point::mm(3.0, 2.0));
}

#[test]
fn zone_connection_modes() {
    let (mut b, [f1, _], gnd) = grounded();
    let c = b.pad(f1, "1");
    let fp = b.ed.project().board.footprints.get(f1).unwrap();
    let pad = editor_core::query::footprint_of_instance(b.ed.project(), fp)
        .unwrap()
        .pads
        .iter()
        .find(|p| p.name == "1")
        .unwrap()
        .clone();
    let (hw, hh) = (pad.size.w / 2, pad.size.h / 2);
    let gap = b.ed.project().board.rules.thermal_gap;
    let diagonal = c + Point::new(hw + gap / 2, hh + gap / 2);
    assert!(!filled(&b.bc(), gnd, diagonal), "thermal relief");

    // SMD pads are flooded with solid and through-hole-only reliefs.
    for mode in [ZoneConnection::Solid, ZoneConnection::ThermalThroughHole] {
        update_zone(&mut b, gnd, |z| z.connection = mode);
        let bc = b.bc();
        assert!(filled(&bc, gnd, diagonal), "{mode:?}");
        assert_eq!(bc.unrouted(), 1, "{mode:?}");
    }
    // Not connected: the pads keep the clearance, GND is unrouted again.
    update_zone(&mut b, gnd, |z| z.connection = ZoneConnection::None);
    let bc = b.bc();
    assert!(!filled(&bc, gnd, c + Point::new(hw + gap / 2, 0)), "no spoke");
    assert_eq!(bc.unrouted(), 2);

    // A wider relief gap of its own.
    update_zone(&mut b, gnd, |z| {
        z.connection = ZoneConnection::Thermal;
        z.thermal_gap = Some(gap * 3);
    });
    assert!(!filled(&b.bc(), gnd, c + Point::new(hw + gap * 2, hh + gap * 2)), "inside the wider gap");
}

#[test]
fn island_removal_modes() {
    let (mut b, _) = series();
    // IN has copper, but not inside this zone: its whole fill is one island without it.
    let z =
        add_zone(&mut b, LayerId::TOP_COPPER, "IN", Rect::from_points(Point::mm(50.0, 50.0), Point::mm(60.0, 60.0)), 0);
    let shapes = |b: &B| b.bc().fills.iter().find(|f| f.zone == z).unwrap().shapes.len();
    assert_eq!(shapes(&b), 0);
    update_zone(&mut b, z, |z| z.islands = IslandRemoval::Never);
    assert_eq!(shapes(&b), 1);
    // 10 × 10 mm = 1e14 nm².
    update_zone(&mut b, z, |z| z.islands = IslandRemoval::BelowArea(50_000_000_000_000));
    assert_eq!(shapes(&b), 1);
    update_zone(&mut b, z, |z| z.islands = IslandRemoval::BelowArea(200_000_000_000_000));
    assert_eq!(shapes(&b), 0);
}

#[test]
fn keepouts_are_checked_by_drc() {
    use editor_core::drc::ViolationKind;
    let (mut b, [f1, f2]) = series();
    let (p1, p2) = (b.pad(f1, "2"), b.pad(f2, "1"));
    b.track(LayerId::TOP_COPPER, &[p1, p1 + Point::mm(0.0, 4.0), p2 + Point::mm(0.0, 4.0), p2]);
    let keepouts = |b: &B| drc(b).into_iter().filter(|v| v.kind == ViolationKind::Keepout).collect::<Vec<_>>();
    assert!(keepouts(&b).is_empty());

    // Across the track's middle, below the pads.
    let area = rect_points((14.0, 12.0), (16.0, 16.0));
    let k = add_keepout(&mut b, Keepout::new(vec![LayerId::BOTTOM_COPPER], area.clone()));
    assert!(keepouts(&b).is_empty(), "bottom only");
    b.ed.execute(Command::Delete { ids: vec![ObjectId::Keepout(k)] }).unwrap();
    let k = add_keepout(&mut b, Keepout::new(vec![], area));
    let v = keepouts(&b);
    assert_eq!(v.len(), 1, "{v:?}");
    assert!(v[0].message.contains("track"), "{}", v[0].message);
    assert!(v[0].objects.contains(&ObjectId::Keepout(k)));

    // Footprints: by courtyard, only when the keepout says so.
    let mut keepout = b.ed.project().board.keepouts.get(k).unwrap().clone();
    keepout.no_tracks = false;
    keepout.outline = rect_points((9.0, 9.0), (11.0, 11.0));
    b.ed.execute(Command::Update { objects: vec![Object::Keepout(keepout.clone())] }).unwrap();
    let v = keepouts(&b);
    assert!(v.iter().all(|v| v.message.starts_with("pad")), "{v:?}");
    keepout.no_pads = false;
    keepout.no_footprints = true;
    b.ed.execute(Command::Update { objects: vec![Object::Keepout(keepout)] }).unwrap();
    let v = keepouts(&b);
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].objects[0], ObjectId::Footprint(f1));
}

/// Raw updates are held to the same rules as the commands that make the objects.
#[test]
fn raw_updates_are_checked_like_the_adding_commands() {
    let mut ed = Editor::new(Project::new("t"));
    ed.execute(Command::AddVia { pos: Point::mm(1.0, 1.0), diameter: None, drill: None, span: None }).unwrap();
    let via = ed.project().board.vias.iter().next().unwrap().clone();
    let update = |ed: &mut Editor, v: Via| ed.execute(Command::Update { objects: vec![Object::Via(v)] });
    assert!(update(&mut ed, Via { drill: via.diameter, ..via.clone() }).is_err(), "drill as large as the via");
    assert!(update(&mut ed, Via { to: LayerId(7), ..via.clone() }).is_err(), "a layer the board doesn't have");
    assert!(update(&mut ed, Via { diameter: via.diameter + 100_000, ..via.clone() }).is_ok());

    let square = vec![Point::mm(0.0, 0.0), Point::mm(5.0, 0.0), Point::mm(5.0, 5.0)];
    let zone = Zone::new(LayerId::TOP_COPPER, "GND", square.clone());
    let silk = ed.project().board.layers.iter().find(|l| !l.id.is_copper()).unwrap().id;
    let insert = |ed: &mut Editor, z: Zone| ed.execute(Command::Insert { objects: vec![Object::Zone(z)] });
    assert!(insert(&mut ed, Zone { layer: silk, ..zone.clone() }).is_err(), "a zone off copper");
    assert!(insert(&mut ed, Zone { outline: square[..2].to_vec(), ..zone.clone() }).is_err(), "two corners");
    assert!(insert(&mut ed, zone).is_ok());
    assert_eq!(ed.project().validate(), Vec::<String>::new());
}

/// `validate` finds what the per-object rules find, in a project put together by hand.
#[test]
fn validate_checks_every_object() {
    let mut p = Project::new("t");
    let nowhere = Id::new();
    p.put(Object::BusWire(BusWire { id: Id::new(), sheet: nowhere, a: Point::ZERO, b: Point::mm(1.0, 0.0) }), None);
    p.put(Object::Track(Track::straight(LayerId(9), Point::ZERO, Point::mm(1.0, 0.0), 200_000)), None);
    let issues = p.validate();
    assert_eq!(issues.len(), 2, "{issues:?}");
}

#[test]
fn zone_fill_keeps_clear_of_non_plated_holes() {
    let (mut b, _, z) = grounded();
    b.ed.execute(Command::import_parts(&builtin::builtin_library(), &[builtin::PART_MOUNTING_HOLE]).unwrap()).unwrap();
    let part = b.ed.project().library.parts.get(builtin::PART_MOUNTING_HOLE).unwrap();
    let plain = part.variants.iter().find(|v| v.name == "Plain hole").unwrap().id;
    let at = Point::mm(5.0, 15.0);
    b.ed.execute(Command::PlaceBoardPart {
        part: builtin::PART_MOUNTING_HOLE,
        variant: Some(plain),
        pos: at,
        rotation: Angle::ZERO,
        side: Side::Top,
        refdes: None,
        value: None,
    })
    .unwrap();
    let bc = b.bc();
    // Ø3.2 mm, so the pour stays 1.6 mm + the clearance (0.2 mm) away from the centre.
    let clearance = b.ed.project().board.rules.clearance as f64;
    let hole = editor_core::copper::Geo::Capsule { a: at, b: at, r: mm(1.6) };
    for c in bc.items.iter().filter(|c| matches!(c.item, CopperItem::Zone { zone, .. } if zone == z)) {
        let d = c.geo.distance(&hole);
        assert!(d >= clearance - 1_000.0, "the fill is {d} nm from the hole");
    }
    assert!(!filled(&bc, z, at));
    assert!(!filled(&bc, z, at + Point::mm(1.7, 0.0)));
    assert!(filled(&bc, z, at + Point::mm(2.0, 0.0)), "the pour goes on outside the clearance");
}
