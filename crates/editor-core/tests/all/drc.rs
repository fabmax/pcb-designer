//! Design rule check on a small board with seeded errors.

use editor_core::connectivity::Connectivity;
use editor_core::copper::BoardConnectivity;
use editor_core::drc::{self, ViolationKind as K};
use editor_core::query::{pad_positions, pin_positions};
use editor_core::{Command, Editor};
use model::builtin::{self, PART_RESISTOR};
use model::*;

fn place(ed: &mut Editor, x: f64, at: Point) -> (Id, Id) {
    let c = ed
        .execute(Command::PlacePart {
            part: PART_RESISTOR,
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
    let pos = ed.project().board.footprints.get(fp).unwrap().pos;
    ed.execute(Command::Move { ids: vec![ObjectId::Footprint(fp)], delta: at - pos, keep_connected: false }).unwrap();
    (sym, fp)
}

fn pad(ed: &Editor, f: Id, name: &str) -> Point {
    pad_positions(ed.project(), f).into_iter().find(|p| p.1 == name).unwrap().2
}

fn check(ed: &Editor) -> Vec<drc::Violation> {
    let p = ed.project();
    drc::run(p, &BoardConnectivity::build(p, &Connectivity::build(p)))
}

fn kinds(v: &[drc::Violation]) -> Vec<K> {
    v.iter().map(|v| v.kind).collect()
}

/// R1 and R2 in series on a 30 × 20 mm board.
fn board() -> (Editor, [Id; 2]) {
    let mut ed = Editor::new(Project::new("drc"));
    ed.execute(Command::import_parts(&builtin::builtin_library(), &[PART_RESISTOR]).unwrap()).unwrap();
    let (s1, f1) = place(&mut ed, 0.0, Point::mm(10.0, 10.0));
    let (s2, f2) = place(&mut ed, 20.32, Point::mm(20.0, 10.0));
    let pin = |ed: &Editor, s, n| pin_positions(ed.project(), s).into_iter().find(|p| p.1 == n).unwrap().2;
    let (a, b) = (pin(&ed, s1, "2"), pin(&ed, s2, "1"));
    ed.execute(Command::AddWire { sheet: None, points: vec![a, b] }).unwrap();
    let outline = Shape::rect(Point::mm(0.0, 0.0), Point::mm(30.0, 20.0), 100_000);
    let g = BoardGraphic { id: Id::new(), layer: LayerId::OUTLINE, shape: outline };
    ed.execute(Command::Insert { objects: vec![Object::BoardGraphic(g)] }).unwrap();
    (ed, [f1, f2])
}

#[test]
fn clean_board_after_routing() {
    let (mut ed, [f1, f2]) = board();
    assert_eq!(kinds(&check(&ed)), vec![K::Unrouted]);
    let (a, b) = (pad(&ed, f1, "2"), pad(&ed, f2, "1"));
    ed.execute(Command::AddTrack { layer: LayerId::TOP_COPPER, points: vec![a, b], width: None, mids: Vec::new() })
        .unwrap();
    assert_eq!(check(&ed), vec![]);
}

#[test]
fn finds_seeded_errors() {
    let (mut ed, [f1, f2]) = board();
    let (p12, p21, p11) = (pad(&ed, f1, "2"), pad(&ed, f2, "1"), pad(&ed, f1, "1"));
    let top = LayerId::TOP_COPPER;
    ed.execute(Command::AddTrack { layer: top, points: vec![p12, p21], width: None, mids: Vec::new() }).unwrap();
    // 1. A stub of R1.2's net passing 0.1 mm above R1.1 (pad top edge at y + 0.475 mm).
    let y = p11.y + mm(0.475) + mm(0.125) + mm(0.1);
    ed.execute(Command::AddTrack {
        layer: top,
        points: vec![p12, Point::new(p12.x, y), Point::new(p11.x, y)],
        width: None,
        mids: Vec::new(),
    })
    .unwrap();
    // 2. A thin, dangling track.
    let thin = vec![Point::mm(5.0, 15.0), Point::mm(8.0, 15.0)];
    ed.execute(Command::AddTrack { layer: top, points: thin, width: Some(mm(0.1)), mids: Vec::new() }).unwrap();
    // 3. A via with a tiny drill, 4. one at the board edge (both dangling).
    ed.execute(Command::AddVia { pos: Point::mm(25.0, 15.0), diameter: None, drill: Some(mm(0.1)), span: None })
        .unwrap();
    ed.execute(Command::AddVia { pos: Point::mm(0.2, 5.0), diameter: None, drill: None, span: None }).unwrap();
    // 5. R3 overlapping R2's courtyard (pads keep their clearance).
    let (_, f3) = place(&mut ed, 40.0, Point::mm(20.0, 11.3));
    let v = check(&ed);
    let count = |k| v.iter().filter(|x| x.kind == k).count();
    assert_eq!(count(K::Clearance), 1);
    let c = v.iter().find(|x| x.kind == K::Clearance).unwrap();
    assert!(c.message.contains("R1.1") && c.message.contains("0.100 mm"), "{}", c.message);
    assert!(c.objects.contains(&ObjectId::Footprint(f1)));
    assert_eq!(count(K::TrackWidth), 1);
    assert_eq!(count(K::Drill), 1);
    assert_eq!(count(K::BoardEdge), 1);
    assert_eq!(count(K::Courtyard), 1);
    let cy = v.iter().find(|x| x.kind == K::Courtyard).unwrap();
    assert!(cy.objects.contains(&ObjectId::Footprint(f2)) && cy.objects.contains(&ObjectId::Footprint(f3)));
    assert_eq!(count(K::Unconnected), 3, "thin track and both vias");
    assert_eq!(count(K::Unrouted), 0);
    assert_eq!(count(K::Short), 0);
    // Errors first (by kind), then warnings.
    assert!(v.windows(2).all(|w| (w[0].severity, w[0].kind) <= (w[1].severity, w[1].kind)));
    assert_eq!(cy.severity, Severity::Warning);

    // Ignored kinds go; excluded findings stay, last and flagged.
    let mut drc = ed.project().board.drc.clone();
    drc.set_severity(K::Drill, Severity::Ignore);
    drc.exclusions.push(Exclusion { key: cy.key.clone(), message: cy.message.clone(), comment: String::new() });
    ed.execute(Command::SetDrcSettings { drc }).unwrap();
    let v = check(&ed);
    assert!(v.iter().all(|x| x.kind != K::Drill));
    let last = v.last().unwrap();
    assert!(last.excluded && last.kind == K::Courtyard);
}

#[test]
fn shorts_are_violations() {
    let (mut ed, [f1, f2]) = board();
    // R1.1 (unnamed net of its own) to R2.1.
    let (a, b) = (pad(&ed, f1, "1"), pad(&ed, f2, "1"));
    let y = a.y - mm(2.0);
    let pts = vec![a, Point::new(a.x, y), Point::new(b.x, y), b];
    ed.execute(Command::AddTrack { layer: LayerId::TOP_COPPER, points: pts, width: None, mids: Vec::new() }).unwrap();
    let v = check(&ed);
    let s: Vec<_> = v.iter().filter(|x| x.kind == K::Short).collect();
    assert_eq!(s.len(), 1, "{v:?}");
    assert_eq!(s[0].objects.len(), 3, "the three track segments");
}

#[test]
fn zone_on_a_renamed_net_is_flagged() {
    let (mut ed, [f1, f2]) = board();
    let (a, b) = (pad(&ed, f1, "2"), pad(&ed, f2, "1"));
    ed.execute(Command::AddTrack { layer: LayerId::TOP_COPPER, points: vec![a, b], width: None, mids: Vec::new() })
        .unwrap();
    // Name the R1–R2 net with a label on its wire, then pour a zone on it.
    let wire = ed.project().schematic.wires.iter().next().unwrap().clone();
    let changes = ed
        .execute(Command::AddLabel {
            sheet: None,
            pos: wire.a,
            name: "MID".into(),
            kind: LabelKind::default(),
            shape: LabelShape::default(),
            style: None,
            rotation: Angle::ZERO,
        })
        .unwrap();
    let label = changes.ids().find_map(|id| if let ObjectId::Label(l) = id { Some(l) } else { None }).unwrap();
    let zone = Zone::new(
        LayerId::BOTTOM_COPPER,
        "/MID", // local labels are qualified by their sheet path
        vec![Point::mm(1.0, 1.0), Point::mm(29.0, 1.0), Point::mm(29.0, 19.0), Point::mm(1.0, 19.0)],
    );
    ed.execute(Command::Insert { objects: vec![Object::Zone(zone.clone())] }).unwrap();
    assert!(!kinds(&check(&ed)).contains(&K::ZoneNet));

    let mut l = ed.project().schematic.labels.get(label).unwrap().clone();
    l.name = "MIDDLE".into();
    ed.execute(Command::Update { objects: vec![Object::Label(l)] }).unwrap();
    let v = check(&ed);
    let z: Vec<_> = v.iter().filter(|v| v.kind == K::ZoneNet).collect();
    assert_eq!(z.len(), 1, "{v:?}");
    assert_eq!(z[0].objects, vec![ObjectId::Zone(zone.id)]);
    assert!(z[0].message.contains("MID"));
}

/// A zone put on a net through the document remembers a pad of it, and follows when
/// the net gets another name in the schematic.
#[test]
fn a_zone_follows_its_renamed_net() {
    use editor_core::DocCore;
    let (ed, _) = board();
    let mut doc = DocCore::new(ed.into_project());
    let wire = doc.project().schematic.wires.iter().next().unwrap().clone();
    let label = |name: &str| Command::AddLabel {
        sheet: None,
        pos: wire.a,
        name: name.into(),
        kind: LabelKind::default(),
        shape: LabelShape::default(),
        style: None,
        rotation: Angle::ZERO,
    };
    let changes = doc.execute(label("MID")).unwrap();
    let label = changes.ids().find_map(|id| if let ObjectId::Label(l) = id { Some(l) } else { None }).unwrap();
    let corners = vec![Point::mm(1.0, 1.0), Point::mm(29.0, 1.0), Point::mm(29.0, 19.0), Point::mm(1.0, 19.0)];
    let zone = Zone::new(LayerId::BOTTOM_COPPER, "/MID", corners);
    doc.execute(Command::Insert { objects: vec![Object::Zone(zone.clone())] }).unwrap();
    let stored = |doc: &DocCore| doc.project().board.zones.get(zone.id).unwrap().clone();
    let anchor = stored(&doc).anchor.expect("a pad of /MID");
    assert_eq!(
        doc.current_copper()
            .net_of(editor_core::copper::CopperItem::Pad { footprint: anchor.footprint, pad: anchor.pad }),
        Some("/MID")
    );

    // Renamed: the zone is on the net under its new name, filled and without a finding.
    let mut l = doc.project().schematic.labels.get(label).unwrap().clone();
    l.name = "MIDDLE".into();
    doc.execute(Command::Update { objects: vec![Object::Label(l)] }).unwrap();
    doc.update_connectivity(false);
    let z = stored(&doc);
    assert_eq!((z.net.as_str(), doc.copper().zone_net(&z)), ("/MID", "/MIDDLE"), "the stored name is the old one");
    assert!(doc.copper().fills.iter().any(|f| f.zone == zone.id && f.net == "/MIDDLE"));
    assert!(!kinds(&doc.run_drc().violations).contains(&K::ZoneNet));
    // The next edit of the zone writes the name down.
    let mut edited = z.clone();
    edited.priority = 3;
    doc.execute(Command::Update { objects: vec![Object::Zone(edited)] }).unwrap();
    assert_eq!(stored(&doc).net, "/MIDDLE");

    // A name the board has no net for: no pad to remember, and the check says so.
    let mut wrong = stored(&doc);
    wrong.net = "/NOPE".into();
    doc.execute(Command::Update { objects: vec![Object::Zone(wrong)] }).unwrap();
    assert_eq!(stored(&doc).anchor, None);
    assert!(kinds(&doc.run_drc().violations).contains(&K::ZoneNet));
    // Without a net: isolated copper, nothing to remember.
    let mut none = stored(&doc);
    none.net.clear();
    doc.execute(Command::Update { objects: vec![Object::Zone(none)] }).unwrap();
    assert_eq!(stored(&doc).anchor, None);
    assert!(!kinds(&doc.run_drc().violations).contains(&K::ZoneNet));
}

#[test]
fn copper_near_a_non_plated_hole_is_flagged() {
    let (mut ed, _) = board();
    ed.execute(Command::import_parts(&builtin::builtin_library(), &[builtin::PART_MOUNTING_HOLE]).unwrap()).unwrap();
    let part = ed.project().library.parts.get(builtin::PART_MOUNTING_HOLE).unwrap();
    let plain = part.variants.iter().find(|v| v.name == "Plain hole").unwrap().id;
    ed.execute(Command::PlaceBoardPart {
        part: builtin::PART_MOUNTING_HOLE,
        variant: Some(plain),
        pos: Point::mm(5.0, 15.0),
        rotation: Angle::ZERO,
        side: Side::Top,
        refdes: None,
        value: None,
    })
    .unwrap();
    let clearance = |ed: &Editor| -> Vec<String> {
        check(ed).into_iter().filter(|v| v.kind == K::Clearance).map(|v| v.message).collect()
    };
    assert_eq!(clearance(&ed), Vec::<String>::new(), "the hole alone is fine");

    // Ø3.2 mm: a 0.2 mm track 1.8 mm from its centre (0.1 mm from the hole's edge) is too
    // close, one through it crosses it.
    let track = |ed: &mut Editor, y: f64| {
        let cs = ed
            .execute(Command::AddTrack {
                layer: LayerId::BOTTOM_COPPER,
                points: vec![Point::mm(1.0, y), Point::mm(9.0, y)],
                width: Some(mm(0.2)),
                mids: Vec::new(),
            })
            .unwrap();
        cs.ids().find(|id| matches!(id, ObjectId::Track(_))).unwrap()
    };
    let near = track(&mut ed, 15.0 + 1.8);
    let found = clearance(&ed);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("from a non-plated hole of H1"), "{found:?}");
    ed.execute(Command::Delete { ids: vec![near] }).unwrap();
    track(&mut ed, 15.0);
    let found = clearance(&ed);
    assert!(found.len() == 1 && found[0].contains("crosses a non-plated hole"), "{found:?}");
}

/// Copper keeps the edge clearance from the outline, whatever the clearance between nets:
/// the check and the routing check agree on it.
#[test]
fn the_board_edge_has_a_clearance_of_its_own() {
    let (mut ed, _) = board();
    // 0.4 mm between the edge at x = 0 and the copper.
    let (a, b, width) = (Point::mm(0.5, 5.0), Point::mm(0.5, 15.0), mm(0.2));
    let top = LayerId::TOP_COPPER;
    ed.execute(Command::AddTrack { layer: top, points: vec![a, b], width: Some(width), mids: Vec::new() }).unwrap();
    let edge = |ed: &Editor| check(ed).into_iter().find(|v| v.kind == K::BoardEdge);
    let routed = |ed: &Editor| {
        let copper = BoardConnectivity::build(ed.project(), &Connectivity::build(ed.project()));
        let probe = editor_core::route_check::Probe::Track { layer: top, a, b, mid: None, width };
        editor_core::route_check::check(ed.project(), &copper, &[probe], None, &[(top, a)]).map(|c| c.message)
    };
    let v = edge(&ed).expect("closer than 0.5 mm");
    assert!(v.message.contains("0.400 mm") && v.message.contains("0.500 mm"), "{}", v.message);
    assert!(routed(&ed).is_some_and(|m| m.contains("board edge (clearance 0.500 mm)")));

    let mut rules = ed.project().board.rules.clone();
    (rules.edge_clearance, rules.clearance) = (mm(0.3), mm(0.6));
    ed.execute(Command::SetDesignRules { rules }).unwrap();
    assert_eq!(edge(&ed), None);
    assert_eq!(routed(&ed), None);
}

/// A via has to join two layers: by tracks, pads or zone fills.
#[test]
fn finds_vias_connected_on_one_layer_only() {
    let (mut ed, [f1, f2]) = board();
    let (a, b) = (pad(&ed, f1, "2"), pad(&ed, f2, "1"));
    let track = |ed: &mut Editor, layer, points: Vec<Point>| {
        ed.execute(Command::AddTrack { layer, points, width: None, mids: Vec::new() }).unwrap();
    };
    let via = |ed: &mut Editor, pos| {
        let c = ed.execute(Command::AddVia { pos, diameter: None, drill: None, span: None }).unwrap();
        c.ids().find(|id| matches!(id, ObjectId::Via(_))).unwrap()
    };
    let dangling = |ed: &Editor| -> Vec<(Vec<ObjectId>, String)> {
        let v = check(ed).into_iter().filter(|v| v.kind == K::ViaDangling);
        v.map(|v| (v.objects, v.message)).collect()
    };
    // On the track between the pads, with nothing on the bottom.
    track(&mut ed, LayerId::TOP_COPPER, vec![a, b]);
    let at = Point::new((a.x + b.x) / 2, a.y);
    let v = via(&mut ed, at);
    let found = dangling(&ed);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, [v]);
    assert!(found[0].1.contains("Top") && found[0].1.ends_with("only"), "{}", found[0].1);

    // Copper on the bottom that keeps clear of it changes nothing, a track from it does.
    track(&mut ed, LayerId::BOTTOM_COPPER, vec![at + Point::mm(0.0, 2.0), at + Point::mm(3.0, 2.0)]);
    assert_eq!(dangling(&ed).len(), 1);
    track(&mut ed, LayerId::BOTTOM_COPPER, vec![at, at + Point::mm(0.0, 2.0)]);
    assert_eq!(dangling(&ed), []);
    ed.undo();
    assert_eq!(dangling(&ed).len(), 1);

    // So does a zone of its net.
    let net = Connectivity::build(ed.project()).nets.iter().find(|n| n.pins.len() == 2).unwrap().name.clone();
    let outline = vec![Point::mm(1.0, 1.0), Point::mm(29.0, 1.0), Point::mm(29.0, 19.0), Point::mm(1.0, 19.0)];
    let zone = Zone::new(LayerId::BOTTOM_COPPER, &net, outline);
    ed.execute(Command::Insert { objects: vec![Object::Zone(zone)] }).unwrap();
    assert_eq!(dangling(&ed), []);

    // One that touches no pad is reported as that, once.
    let lone = via(&mut ed, Point::mm(25.0, 0.6));
    let v: Vec<K> = check(&ed).into_iter().filter(|v| v.objects == [lone]).map(|v| v.kind).collect();
    assert!(v.contains(&K::Unconnected) && !v.contains(&K::ViaDangling), "{v:?}");
}

/// Both ends of a track have to touch something: a pad, a via, another track, a zone.
#[test]
fn finds_tracks_with_a_loose_end() {
    let (mut ed, [f1, f2]) = board();
    let (a, b) = (pad(&ed, f1, "2"), pad(&ed, f2, "1"));
    let top = LayerId::TOP_COPPER;
    let track = |ed: &mut Editor, points: Vec<Point>| {
        ed.execute(Command::AddTrack { layer: top, points, width: None, mids: Vec::new() }).unwrap();
    };
    let loose = |ed: &Editor| -> Vec<Point> {
        check(ed).into_iter().filter(|v| v.kind == K::TrackDangling).map(|v| v.pos).collect()
    };
    track(&mut ed, vec![a, b]);
    assert_eq!(loose(&ed), []);
    // A stub off the middle, with a corner: only its last piece ends in nothing.
    let mid = Point::new((a.x + b.x) / 2, a.y);
    let (corner, end) = (mid + Point::mm(0.0, 3.0), mid + Point::mm(2.0, 3.0));
    track(&mut ed, vec![mid, corner, end]);
    assert_eq!(loose(&ed), [end]);

    // Also when that piece is shorter than its width, so that it touches the one before.
    ed.undo();
    let short = corner + Point::mm(0.1, 0.0);
    track(&mut ed, vec![mid, corner, short]);
    assert_eq!(loose(&ed), [short]);
    ed.undo();
    track(&mut ed, vec![mid, corner, end]);

    // A via at the end takes it (and is dangling itself); so does a zone of the net.
    ed.execute(Command::AddVia { pos: end, diameter: None, drill: None, span: None }).unwrap();
    assert_eq!(loose(&ed), []);
    ed.undo();
    assert_eq!(loose(&ed), [end]);
    let net = Connectivity::build(ed.project()).nets.iter().find(|n| n.pins.len() == 2).unwrap().name.clone();
    let outline =
        vec![corner, corner + Point::mm(5.0, 0.0), corner + Point::mm(5.0, 4.0), corner + Point::mm(0.0, 4.0)];
    ed.execute(Command::Insert { objects: vec![Object::Zone(Zone::new(top, &net, outline))] }).unwrap();
    assert_eq!(loose(&ed), []);

    // A track that touches no pad is unconnected, not loose as well.
    track(&mut ed, vec![Point::mm(3.0, 3.0), Point::mm(6.0, 3.0)]);
    assert_eq!(loose(&ed), []);
    assert_eq!(check(&ed).iter().filter(|v| v.kind == K::Unconnected).count(), 1);
}
