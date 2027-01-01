//! Board tools driven like the GUI does: hover (raw + snapped position) and click.

use editor_core::Command;
use editor_core::query::{pad_positions, pin_positions};
use model::builtin::{self, PART_HEADER_1X4, PART_RESISTOR};
use model::*;
use view::Document;
use view::drawing::Draw;
use view::pcb_tools::{MAX_STEPPED_WIDTH, PcbGhost, PcbPlacer, PcbTool, width_at_position, width_position, width_step};

fn place(doc: &mut Document, part: Id, x: f64, at: Point) -> (Id, Id) {
    place_at(doc, part, Point::mm(x, 0.0), at)
}

/// Places `part`'s symbol at `sch` and its footprint at `at`.
fn place_at(doc: &mut Document, part: Id, sch: Point, at: Point) -> (Id, Id) {
    let c = doc
        .execute(Command::PlacePart {
            part,
            variant: None,
            sheet: None,
            pos: sch,
            rotation: Angle::ZERO,
            mirror: false,
            refdes: None,
            value: None,
        })
        .unwrap();
    let sym = c.ids().find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None }).unwrap();
    let fp = c.ids().find_map(|id| if let ObjectId::Footprint(f) = id { Some(f) } else { None }).unwrap();
    let pos = doc.project().board.footprints.get(fp).unwrap().pos;
    doc.execute(Command::Move { ids: vec![ObjectId::Footprint(fp)], delta: at - pos, keep_connected: false }).unwrap();
    (sym, fp)
}

fn pin(doc: &Document, s: Id, name: &str) -> Point {
    pin_positions(doc.project(), s).into_iter().find(|p| p.1 == name).unwrap().2
}

fn pad(doc: &Document, f: Id, name: &str) -> Point {
    pad_positions(doc.project(), f).into_iter().find(|p| p.1 == name).unwrap().2
}

/// Hover near `p` (slightly off, as a hand would) and click.
fn click_near(t: &mut PcbPlacer, doc: &mut Document, p: Point) -> bool {
    let raw = p + Point::new(70_000, -40_000);
    let snapped = Point::new((raw.x / 500_000) * 500_000, (raw.y / 500_000) * 500_000);
    t.hover(doc, Some((raw, snapped)), mm(0.3));
    t.click(doc).unwrap()
}

#[test]
fn route_two_nets_with_a_layer_change() {
    let mut doc = Document::new(Project::new("T"));
    let parts = vec![PART_RESISTOR, PART_HEADER_1X4];
    doc.execute(Command::import_parts(&builtin::builtin_library(), &parts).unwrap()).unwrap();
    let (sj, fj) = place(&mut doc, PART_HEADER_1X4, 0.0, Point::mm(0.0, 0.0));
    let (sr, fr) = place_at(&mut doc, PART_RESISTOR, Point::mm(20.32, -7.62), Point::mm(10.0, 0.0));
    for (a, b) in [((sj, "1"), (sr, "1")), ((sj, "2"), (sr, "2"))] {
        let (pa, pb) = (pin(&doc, a.0, a.1), pin(&doc, b.0, b.1));
        let pts = if pa.x == pb.x || pa.y == pb.y { vec![pa, pb] } else { vec![pa, Point::new(pb.x, pa.y), pb] };
        doc.execute(Command::AddWire { sheet: None, points: pts }).unwrap();
    }
    assert_eq!(doc.current_copper().unrouted(), 2);

    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    // J1.1 → R1.1 on top: start on the pad (snaps to its center), one corner, end on the pad.
    let (j1, r1) = (pad(&doc, fj, "1"), pad(&doc, fr, "1"));
    assert!(!click_near(&mut t, &mut doc, j1));
    assert!(t.routing_net().is_some(), "the net being routed is known");
    let corner = Point::new(j1.x + mm(3.0), j1.y + mm(3.0));
    assert!(!click_near(&mut t, &mut doc, corner));
    t.hover(&mut doc, Some((r1, r1)), mm(0.3));
    assert!(t.ghosts(&doc).iter().any(|g| matches!(g, PcbGhost::Target(_))));
    assert!(t.click(&mut doc).unwrap(), "ends on the pad");
    assert_eq!(doc.current_copper().unrouted(), 1);
    // Tracks start exactly at the pad center.
    assert!(doc.project().board.tracks.iter().any(|tr| tr.a == j1));

    // J1.2 → R1.2: start on top, switch to the bottom (via), come back up with a via.
    let (j2, r2) = (pad(&doc, fj, "2"), pad(&doc, fr, "2"));
    click_near(&mut t, &mut doc, j2);
    let down = Point::new(j2.x + mm(2.0), j2.y - mm(2.0));
    t.hover(&mut doc, Some((down, down)), mm(0.3));
    t.click(&mut doc).unwrap();
    t.next_layer(&mut doc);
    t.click(&mut doc).unwrap(); // the via, at the leg's start
    assert_eq!(t.settings.layer, LayerId::BOTTOM_COPPER);
    assert_eq!(doc.project().board.vias.len(), 1);
    let up = Point::new(r2.x, down.y);
    t.hover(&mut doc, Some((up, up)), mm(0.3));
    t.click(&mut doc).unwrap();
    t.next_layer(&mut doc);
    t.click(&mut doc).unwrap(); // the via, at the leg's start
    assert_eq!(doc.project().board.vias.len(), 2);
    t.hover(&mut doc, Some((r2, r2)), mm(0.3));
    assert!(t.click(&mut doc).unwrap());
    let copper = doc.current_copper();
    assert_eq!(copper.unrouted(), 0, "{:?}", copper.ratsnest);
    assert!(copper.shorts.is_empty());
    assert!(doc.project().board.tracks.iter().any(|tr| tr.layer == LayerId::BOTTOM_COPPER));
}

#[test]
fn track_widths_step_finer_when_narrow() {
    let up = |w: f64| width_step(mm(w), true, mm(0.15)) as f64 / 1e6;
    let down = |w: f64| width_step(mm(w), false, mm(0.15)) as f64 / 1e6;
    assert_eq!(
        (up(0.2), up(0.254), up(0.45), up(0.5), up(1.95), up(2.0), up(9.9)),
        (0.25, 0.3, 0.5, 0.6, 2.0, 2.25, 10.0)
    );
    assert_eq!(
        (down(0.254), down(0.5), down(0.55), down(2.0), down(2.1), down(10.0)),
        (0.25, 0.45, 0.5, 1.9, 2.0, 9.75)
    );
    // Not below the design rules' minimum, nor above the maximum.
    assert_eq!((down(0.2), down(0.15), up(10.0)), (0.15, 0.15, 10.0));
    assert_eq!(width_step(mm(0.15), true, mm(0.15)), mm(0.2));
    assert_eq!(width_step(mm(0.05), false, 0), mm(0.05), "a minimum of 0 stops at one step");
    assert_eq!(width_step(mm(30.0), false, 0), MAX_STEPPED_WIDTH);
}

/// The width field drags over whole positions: the same widths the wheel steps through.
#[test]
fn width_positions_are_the_steps() {
    let mut w = mm(0.05);
    while w < MAX_STEPPED_WIDTH {
        let p = width_position(w);
        assert_eq!(p, p.round(), "{w}");
        assert_eq!(width_at_position(p + 1.0), width_step(w, true, 0), "{w}");
        w = width_step(w, true, 0);
    }
    assert_eq!(width_position(MAX_STEPPED_WIDTH), 57.0);
    // Widths off the steps keep their place in between.
    assert_eq!(width_at_position(width_position(mm(0.127))), mm(0.127));
    assert_eq!(width_at_position(width_position(mm(3.1))), mm(3.1));
}

/// Cmd+wheel while routing: the leg being drawn takes the new width at once, and so does
/// the track the click adds.
#[test]
fn stepping_the_width_while_routing_widens_the_leg() {
    let mut doc = Document::new(Project::new("T"));
    let rules_width = doc.project().board.rules.track_width;
    let mut t = PcbPlacer::default();
    assert_eq!(t.step_width(&doc, 1), None, "only the Route tool");
    t.set_tool(PcbTool::Route);
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(5.0, 0.0));
    t.hover(&mut doc, Some((a, a)), mm(0.3));
    t.click(&mut doc).unwrap();
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    let leg = |t: &PcbPlacer, doc: &Document| {
        t.ghosts(doc).iter().find_map(|g| if let PcbGhost::Track { width, .. } = g { Some(*width) } else { None })
    };
    assert_eq!(leg(&t, &doc), Some(rules_width));
    let wider = t.step_width(&doc, 2).unwrap();
    assert_eq!(wider, width_step(width_step(rules_width, true, 0), true, 0));
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    assert_eq!(leg(&t, &doc), Some(wider));
    assert_eq!(t.step_width(&doc, -1), Some(width_step(wider, false, 0)));
    let w = t.settings.width.unwrap();
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.tracks.iter().next().unwrap().width, w);
}

#[test]
fn outline_and_vias() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Outline);
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(30.0, 20.0));
    t.hover(&mut doc, Some((a, a)), mm(0.3));
    assert!(!t.click(&mut doc).unwrap());
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    assert!(t.ghosts(&doc).contains(&PcbGhost::Outline(Rect::from_points(a, b))));
    assert!(t.click(&mut doc).unwrap());
    let g = doc.project().board.graphics.iter().next().unwrap();
    assert_eq!(g.layer, LayerId::OUTLINE);
    assert_eq!(g.shape.bounds().width(), mm(30.0) + 100_000);

    t.set_tool(PcbTool::Via);
    // On the board edge: refused, shown red with a marker.
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    assert!(t.ghosts(&doc).iter().any(|g| matches!(g, PcbGhost::Via { bad: true, .. })));
    assert!(t.ghosts(&doc).iter().any(|g| matches!(g, PcbGhost::Clash(_))));
    let refused = t.click(&mut doc).unwrap_err();
    assert!(refused.contains("board edge") && refused.contains("double click"), "{refused}");
    assert!(doc.project().board.vias.is_empty());
    // A double click adds it: its second click at the refused point …
    t.again = true;
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.vias.len(), 1);
    doc.undo();
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    // … not when the first click was elsewhere …
    t.click(&mut doc).unwrap_err();
    let near = b + Point::mm(0.01, 0.0);
    t.hover(&mut doc, Some((near, near)), mm(0.3));
    t.again = true;
    t.click(&mut doc).unwrap_err();
    // … nor when it was added (the double click on a via in the open).
    t.again = true;
    t.click(&mut doc).unwrap();
    doc.undo();
    t.hover(&mut doc, Some((near, near)), mm(0.3));
    t.again = true;
    t.click(&mut doc).unwrap_err();
    assert!(doc.project().board.vias.is_empty());
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    // Forced this once …
    t.force = true;
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.vias.len(), 1);
    t.force = false;
    assert!(t.click(&mut doc).is_err());
    // … or violations are allowed.
    t.settings.allow_violations = true;
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.vias.len(), 2);
    t.settings.allow_violations = false;
    let inside = Point::mm(10.0, 10.0);
    t.hover(&mut doc, Some((inside, inside)), mm(0.3));
    assert!(t.clash().is_none());
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.vias.len(), 3);
    assert!(t.escape());
    assert_eq!(t.tool(), PcbTool::Select);
}

#[test]
fn draw_a_zone_that_connects_its_net() {
    let mut doc = Document::new(Project::new("T"));
    let parts = vec![PART_RESISTOR, PART_HEADER_1X4];
    doc.execute(Command::import_parts(&builtin::builtin_library(), &parts).unwrap()).unwrap();
    let (sj, fj) = place(&mut doc, PART_HEADER_1X4, 0.0, Point::mm(0.0, 0.0));
    let (sr, _) = place_at(&mut doc, PART_RESISTOR, Point::mm(20.32, -7.62), Point::mm(10.0, 0.0));
    for (a, b) in [((sj, "1"), (sr, "1")), ((sj, "2"), (sr, "2"))] {
        let (pa, pb) = (pin(&doc, a.0, a.1), pin(&doc, b.0, b.1));
        let pts = if pa.x == pb.x || pa.y == pb.y { vec![pa, pb] } else { vec![pa, Point::new(pb.x, pa.y), pb] };
        doc.execute(Command::AddWire { sheet: None, points: pts }).unwrap();
    }
    assert_eq!(doc.current_copper().unrouted(), 2);

    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Zone);
    let j1 = pad(&doc, fj, "1");
    let copper = doc.current_copper();
    let j1_net = copper.at(j1, LayerId::TOP_COPPER).and_then(|c| copper.net_of(c.item)).unwrap().to_string();
    t.settings.zone_net = Some(j1_net.clone());
    let corners = [j1, Point::mm(-5.0, -10.0), Point::mm(20.0, -10.0), Point::mm(20.0, 10.0), Point::mm(-5.0, 10.0)];
    for c in corners {
        t.hover(&mut doc, Some((c, c)), mm(0.3));
        assert!(!t.click(&mut doc).unwrap());
    }
    assert_eq!(t.zone_net(doc.current_copper()), Some(j1_net.as_str()));
    assert!(matches!(&t.ghosts(&doc)[0], PcbGhost::Zone { points, .. } if points.len() == 6));
    // Click the last corner again: closed.
    let last = corners[4];
    t.hover(&mut doc, Some((last, last)), mm(0.3));
    assert!(t.click(&mut doc).unwrap());
    let z = doc.project().board.zones.iter().next().unwrap();
    assert_eq!((z.net.as_str(), z.outline.len(), z.layer), (j1_net.as_str(), 5, LayerId::TOP_COPPER));
    let copper = doc.current_copper();
    assert!(copper.fills[0].shapes.len() == 1);
    assert_eq!(copper.unrouted(), 1, "the zone connects J1.1 and R1.1: {:?}", copper.ratsnest);
    assert!(copper.shorts.is_empty());
}

#[test]
fn new_zones_are_on_gnd_unless_another_net_is_chosen() {
    let nets = |names: &[&str]| {
        let mut doc = Document::new(Project::new("T"));
        doc.execute(Command::import_parts(&builtin::builtin_library(), &[PART_HEADER_1X4]).unwrap()).unwrap();
        let (s, _) = place(&mut doc, PART_HEADER_1X4, 0.0, Point::mm(0.0, 0.0));
        for (i, name) in names.iter().enumerate() {
            let at = pin(&doc, s, &(i + 1).to_string());
            let (kind, shape) = (LabelKind::Global, LabelShape::default());
            let name = name.to_string();
            let label =
                Command::AddLabel { sheet: None, pos: at, name, kind, shape, style: None, rotation: Angle::ZERO };
            doc.execute(label).unwrap();
        }
        doc
    };
    let mut s = view::pcb_tools::PcbSettings::default();
    let mut doc = nets(&["AAA", "GND", "VCC"]);
    let copper = doc.current_copper();
    assert_eq!(s.zone_net(copper), Some("GND"));
    s.zone_net = Some("VCC".into());
    assert_eq!(s.zone_net(copper), Some("VCC"));
    s.zone_net = Some("gone".into());
    assert_eq!(s.zone_net(copper), Some("GND"), "a net the board doesn't have");
    let mut doc = nets(&["VCC", "AAA"]);
    let copper = doc.current_copper();
    assert_eq!(s.zone_net(copper), Some(copper.nets[0].as_str()), "no GND: the first net");

    // Without any net a zone can't start.
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Zone);
    let p = Point::mm(0.0, 0.0);
    t.hover(&mut doc, Some((p, p)), mm(0.3));
    assert!(t.click(&mut doc).is_err() && !t.in_progress());
}

#[test]
fn measure_between_pads_snaps_and_leaves_the_board_unchanged() {
    let mut doc = Document::new(Project::new("T"));
    let parts = vec![PART_RESISTOR];
    doc.execute(Command::import_parts(&builtin::builtin_library(), &parts).unwrap()).unwrap();
    let r = doc.project().library.parts.iter().next().unwrap().id;
    let (_, f) = place(&mut doc, r, 0.0, Point::mm(10.0, 10.0));
    let (a, b) = (pad(&doc, f, "1"), pad(&doc, f, "2"));
    let revision = doc.revision;
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Measure);
    assert!(!click_near(&mut t, &mut doc, a));
    assert_eq!(t.measure().unwrap().target, Some(a), "snapped to the pad centre");
    assert!(!click_near(&mut t, &mut doc, b));
    assert!(t.measure().unwrap().is_pinned());
    assert_eq!(t.measure().unwrap().segment(), Some((a, b)));
    assert_eq!(t.measure().unwrap().reading().unwrap().length, (b - a).length());
    // Alt: the grid point, not the pad.
    t.keys.grid_only = true;
    let grid = a + Point::new(100_000, 0);
    t.hover(&mut doc, Some((a + Point::new(70_000, 0), grid)), mm(0.3));
    assert_eq!(t.measure().unwrap().target, None);
    assert_eq!(t.position(), Some(grid));
    t.keys.grid_only = false;
    // Esc clears, a second Esc leaves the tool; the board never changed.
    assert!(!t.escape());
    assert_eq!(t.measure().unwrap().segment(), None);
    assert!(t.escape());
    assert_eq!(doc.revision, revision);
}

#[test]
fn place_board_parts_with_rotation_and_side() {
    // The header's footprint as a board part (no symbol).
    let lib = builtin::builtin_library();
    let mut b = lib.bundles(&[PART_HEADER_1X4]).unwrap().remove(0);
    b.part.id = Id::new();
    b.part.prefix = "H".into();
    b.part.units.clear();
    b.symbols.clear();
    b.part.variants.iter_mut().for_each(|v| v.connections.clear());
    let part = b.part.id;
    let mut doc = Document::new(Project::new("t"));
    doc.execute(Command::ImportParts { parts: vec![b] }).unwrap();

    let mut t = PcbPlacer::default();
    t.place(part);
    assert_eq!(t.tool(), PcbTool::Place);
    t.rotate();
    t.flip();
    let at = Point::mm(10.0, 10.0);
    t.hover(&mut doc, Some((at, at)), mm(0.3));
    t.click(&mut doc).unwrap();
    assert!(matches!(t.ghosts(&doc)[..], [PcbGhost::Footprint { side: Side::Bottom, .. }]));
    click_near(&mut t, &mut doc, Point::mm(20.0, 10.0));
    let p = doc.project();
    let refs: Vec<&str> = p.schematic.components.iter().map(|c| c.refdes.as_str()).collect();
    assert_eq!(refs, ["H1", "H2"], "placing continues after a click");
    let f = p.board.footprints.iter().next().unwrap();
    assert_eq!((f.pos, f.rotation, f.side), (at, Angle::DEG90, Side::Bottom));
    assert!(p.schematic.symbols.is_empty());
    // Esc leaves the tool, and a new placement starts on top again.
    assert!(t.escape());
    t.place(part);
    assert_eq!((t.settings.rotation, t.settings.side), (Angle::ZERO, Side::Top));
}

#[test]
fn route_with_rounded_corners() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.corners = view::bend::Corners::Arc90;
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(10.0, 4.0));
    t.hover(&mut doc, Some((a, a)), mm(0.3));
    t.click(&mut doc).unwrap();
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    let ghosts = t.ghosts(&doc);
    assert!(ghosts.iter().any(|g| matches!(g, PcbGhost::Track { mid: Some(_), .. })), "{ghosts:?}");
    t.click(&mut doc).unwrap();
    let tracks: Vec<&Track> = doc.project().board.tracks.iter().collect();
    assert_eq!(tracks.len(), 2);
    assert_eq!((tracks[0].a, tracks[0].b, tracks[0].mid), (a, Point::mm(6.0, 0.0), None));
    assert!(tracks[1].mid.is_some() && tracks[1].b == b);
}

#[test]
fn routing_keeps_clearance_to_other_nets() {
    let mut doc = Document::new(Project::new("T"));
    let parts = vec![PART_RESISTOR, PART_HEADER_1X4];
    doc.execute(Command::import_parts(&builtin::builtin_library(), &parts).unwrap()).unwrap();
    let (sj, fj) = place(&mut doc, PART_HEADER_1X4, 0.0, Point::mm(0.0, 0.0));
    let (sr, _) = place_at(&mut doc, PART_RESISTOR, Point::mm(20.32, -7.62), Point::mm(10.0, 0.0));
    for (a, b) in [((sj, "1"), (sr, "1")), ((sj, "2"), (sr, "2"))] {
        let (pa, pb) = (pin(&doc, a.0, a.1), pin(&doc, b.0, b.1));
        let pts = if pa.x == pb.x || pa.y == pb.y { vec![pa, pb] } else { vec![pa, Point::new(pb.x, pa.y), pb] };
        doc.execute(Command::AddWire { sheet: None, points: pts }).unwrap();
    }
    let (j1, j2) = (pad(&doc, fj, "1"), pad(&doc, fj, "2"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.route_mode = view::pcb_tools::RouteMode::Highlight;
    t.settings.corners = view::bend::Corners::Deg90;
    t.hover(&mut doc, Some((j1, j1)), mm(0.3));
    t.click(&mut doc).unwrap();
    let hint = t.status_hint(&doc);
    assert!(!hint.warn && hint.text.starts_with(PcbTool::Route.hint()), "{hint:?}");
    // Straight onto the pad of the other net: refused, and the status bar says why.
    t.hover(&mut doc, Some((j2, j2)), mm(0.3));
    let clash = t.clash().expect("a clash").clone();
    assert!(clash.message.contains("touch"), "{}", clash.message);
    let hint = t.status_hint(&doc);
    assert!(hint.warn && hint.text.starts_with("Can't add here") && hint.text.contains(&clash.message), "{hint:?}");
    assert!(t.click(&mut doc).is_err());
    assert!(doc.project().board.tracks.is_empty());
    // Away from it: fine.
    let away = j1 + Point::mm(-5.0, 0.0);
    t.hover(&mut doc, Some((away, away)), mm(0.3));
    assert!(t.clash().is_none(), "{:?}", t.clash());
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.tracks.len(), 1);
    t.escape();

    // Started in free space, a route may end on any pad (it takes that net)...
    let free = j2 + Point::mm(-5.0, 0.0);
    t.hover(&mut doc, Some((free, free)), mm(0.3));
    t.click(&mut doc).unwrap();
    t.hover(&mut doc, Some((j2, j2)), mm(0.3));
    assert!(t.clash().is_none(), "{:?}", t.clash());
    // ...but not cross copper it doesn't connect to (the first track).
    t.settings.bend = view::bend::Bend::First;
    let across = j1 + (j1 - j2) + Point::mm(-4.0, 0.0);
    t.hover(&mut doc, Some((across, across)), mm(0.0));
    assert!(t.clash().is_some_and(|c| c.message.contains("touch")), "{:?}", t.clash());
}

#[test]
fn routes_and_vias_take_their_net_class_sizes() {
    let mut doc = Document::new(Project::new("T"));
    let parts = vec![PART_RESISTOR, PART_HEADER_1X4];
    doc.execute(Command::import_parts(&builtin::builtin_library(), &parts).unwrap()).unwrap();
    let (sj, fj) = place(&mut doc, PART_HEADER_1X4, 0.0, Point::mm(0.0, 0.0));
    let (sr, fr) = place_at(&mut doc, PART_RESISTOR, Point::mm(20.32, -7.62), Point::mm(10.0, 0.0));
    let (pa, pb) = (pin(&doc, sj, "1"), pin(&doc, sr, "1"));
    let pts = if pa.x == pb.x || pa.y == pb.y { vec![pa, pb] } else { vec![pa, Point::new(pb.x, pa.y), pb] };
    doc.execute(Command::AddWire { sheet: None, points: pts }).unwrap();
    let mut rules = doc.project().board.rules.clone();
    rules.net_classes = vec![NetClass {
        name: "Power".into(),
        track_width: Some(mm(0.6)),
        via_diameter: Some(mm(0.9)),
        via_drill: Some(mm(0.4)),
        nets: vec!["*".into()],
        ..Default::default()
    }];
    doc.execute(Command::SetDesignRules { rules }).unwrap();

    // The Route tool: J1.1 → a corner, a via there.
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    let j1 = pad(&doc, fj, "1");
    click_near(&mut t, &mut doc, j1);
    let corner = Point::new(j1.x + mm(3.0), j1.y + mm(3.0));
    t.hover(&mut doc, Some((corner, corner)), mm(0.3));
    t.click(&mut doc).unwrap();
    t.next_layer(&mut doc);
    t.click(&mut doc).unwrap(); // the via, at the leg's start
    let board = &doc.project().board;
    assert!(board.tracks.iter().all(|tr| tr.width == mm(0.6)));
    let via = board.vias.iter().next().unwrap();
    assert_eq!((via.diameter, via.drill), (mm(0.9), mm(0.4)));

    // Commands without sizes (as an agent sends them) too; copper without a net doesn't.
    let r1 = pad(&doc, fr, "1");
    let points = vec![r1, Point::new(r1.x, r1.y + mm(2.0))];
    doc.execute(Command::AddTrack { layer: LayerId::TOP_COPPER, points, width: None, mids: Vec::new() }).unwrap();
    let free = vec![Point::mm(30.0, 30.0), Point::mm(32.0, 30.0)];
    doc.execute(Command::AddTrack { layer: LayerId::TOP_COPPER, points: free, width: None, mids: Vec::new() }).unwrap();
    let widths: Vec<Coord> = doc.project().board.tracks.iter().map(|t| t.width).collect();
    assert_eq!(widths.iter().filter(|&&w| w == mm(0.6)).count(), widths.len() - 1, "{widths:?}");
    assert!(widths.contains(&doc.project().board.rules.track_width));
}

/// The first leg follows the way the raw cursor leaves the start on screen, not the
/// first grid point it snaps to.
#[test]
fn route_posture_follows_the_cursor_on_screen() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.corners = view::bend::Corners::Deg45;
    let a = Point::mm(0.0, 0.0);
    // A point is 25 µm (40 points: 1 mm). The cursor goes off diagonally; snapped to a coarse grid it
    // would still read as straight right.
    t.steer(Point::mm(0.02, 0.01), 2.5e4);
    t.hover(&mut doc, Some((a, a)), mm(0.3));
    t.click(&mut doc).unwrap();
    t.steer(Point::mm(0.9, 0.8), 2.5e4);
    let b = Point::mm(5.0, 2.0);
    t.hover(&mut doc, Some((b, b)), mm(0.3));
    let ghosts = t.ghosts(&doc);
    let first = ghosts.iter().find_map(|g| match g {
        PcbGhost::Track { a, b, .. } => Some((*a, *b)),
        _ => None,
    });
    assert_eq!(first, Some((a, Point::mm(2.0, 2.0))), "diagonal first: {ghosts:?}");
}

#[test]
fn walk_around_mode_routes_round_copper_and_stops_short() {
    let mut doc = Document::new(Project::new("T"));
    let wall = Track::straight(LayerId::TOP_COPPER, Point::mm(10.0, -3.0), Point::mm(10.0, 3.0), mm(0.25));
    let k = Keepout::new(
        Vec::new(),
        vec![Point::mm(28.0, -2.0), Point::mm(32.0, -2.0), Point::mm(32.0, 2.0), Point::mm(28.0, 2.0)],
    );
    doc.execute(Command::Insert { objects: vec![Object::Track(wall), Object::Keepout(k)] }).unwrap();
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    assert_eq!(t.settings.route_mode, view::pcb_tools::RouteMode::Walkaround, "the default");
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(20.0, 0.0));
    t.hover(&mut doc, Some((a, a)), mm(0.0));
    t.click(&mut doc).unwrap();
    t.hover(&mut doc, Some((b, b)), mm(0.0));
    assert!(t.clash().is_none(), "nothing to refuse: {:?}", t.clash());
    let ghosts = t.ghosts(&doc);
    let legs = ghosts.iter().filter(|g| matches!(g, PcbGhost::Track { bad: false, .. })).count();
    assert!(legs > 2, "round the wall: {ghosts:?}");
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.tracks.len(), 1 + legs, "one track per corner");
    let bad: Vec<_> = doc
        .run_drc()
        .violations
        .iter()
        .filter(|v| matches!(v.kind, ViolationKind::Clearance | ViolationKind::Short | ViolationKind::Keepout))
        .map(|v| v.message.clone())
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
    // Into the keepout: stops short; a click adds up to there and goes on from it.
    let c = Point::mm(30.0, 0.0);
    t.hover(&mut doc, Some((c, c)), mm(0.0));
    let stop = *t.stopped_short().expect("stops short").points.last().unwrap();
    assert!(stop.x < mm(28.0), "{stop:?}");
    assert!(!t.click(&mut doc).unwrap(), "the route goes on");
    let ends: Vec<Point> = doc.project().board.tracks.iter().map(|t| t.b).collect();
    assert!(ends.contains(&stop));
}

#[test]
fn shove_mode_pushes_tracks_live_and_commits_one_undo_step() {
    let mut doc = Document::new(Project::new("T"));
    let wall = Track::straight(LayerId::TOP_COPPER, Point::mm(0.0, 0.0), Point::mm(20.0, 0.0), mm(0.25));
    doc.execute(Command::Insert { objects: vec![Object::Track(wall.clone())] }).unwrap();
    let original: Vec<Track> = doc.project().board.tracks.iter().cloned().collect();
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.route_mode = view::pcb_tools::RouteMode::Shove;
    let (a, b) = (Point::mm(10.0, -5.0), Point::mm(10.0, 1.0));
    t.hover(&mut doc, Some((a, a)), mm(0.0));
    t.click(&mut doc).unwrap();
    assert!(t.wants_route_preview());
    // The wall bulges round the head's end, live.
    t.hover(&mut doc, Some((b, b)), mm(0.0));
    assert!(doc.project().board.tracks.len() > 1, "pushed: {:?}", doc.project().board.tracks);
    assert!(doc.project().board.tracks.iter().any(|t| t.a.y > mm(1.0) || t.b.y > mm(1.0)));
    // Back below it: it springs back.
    let low = Point::mm(10.0, -2.0);
    t.hover(&mut doc, Some((low, low)), mm(0.0));
    assert_eq!(doc.project().board.tracks.iter().cloned().collect::<Vec<_>>(), original);
    // Up again and click: the leg and the pushed wall, as one undo step.
    t.hover(&mut doc, Some((b, b)), mm(0.0));
    let pushed = doc.project().board.tracks.len();
    t.click(&mut doc).unwrap();
    assert_eq!(doc.project().board.tracks.len(), pushed + 1);
    assert!(!t.wants_route_preview() || t.clash().is_none());
    doc.undo();
    assert_eq!(doc.project().board.tracks.iter().cloned().collect::<Vec<_>>(), original);
    // A preview left behind (Esc) is dropped, never kept.
    doc.redo();
    doc.undo();
    t.escape();
    t.hover(&mut doc, Some((a, a)), mm(0.0));
    t.click(&mut doc).unwrap();
    t.hover(&mut doc, Some((b, b)), mm(0.0));
    assert!(doc.project().board.tracks.len() > 1);
    t.escape();
    assert!(!t.wants_route_preview());
    doc.drop_route_preview();
    assert_eq!(doc.project().board.tracks.iter().cloned().collect::<Vec<_>>(), original);
    // Nothing of it kept: one undo takes back the wall itself.
    doc.undo();
    assert!(doc.project().board.tracks.is_empty());
}

#[test]
fn a_via_added_while_routing_pushes_tracks_aside() {
    let mut doc = Document::new(Project::new("T"));
    let wall = Track::straight(LayerId::TOP_COPPER, Point::mm(10.6, -3.0), Point::mm(10.6, 3.0), mm(0.25));
    doc.execute(Command::Insert { objects: vec![Object::Track(wall)] }).unwrap();
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.route_mode = view::pcb_tools::RouteMode::Shove;
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(10.0, 0.0));
    t.hover(&mut doc, Some((a, a)), mm(0.0));
    t.click(&mut doc).unwrap();
    t.hover(&mut doc, Some((b, b)), mm(0.0));
    t.click(&mut doc).unwrap();
    let before: Vec<Track> = doc.project().board.tracks.iter().cloned().collect();
    t.next_layer(&mut doc);
    t.click(&mut doc).unwrap();
    let board = &doc.project().board;
    assert_eq!(board.vias.len(), 1);
    assert_eq!(board.vias.iter().next().unwrap().pos, b);
    assert!(board.tracks.len() > before.len(), "the wall goes round the via");
    let bad: Vec<_> = doc
        .run_drc()
        .violations
        .iter()
        .filter(|v| matches!(v.kind, ViolationKind::Clearance | ViolationKind::Short))
        .map(|v| v.message.clone())
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
    // One undo takes the via and its pushes back.
    doc.undo();
    assert_eq!(doc.project().board.vias.len(), 0);
    let after: Vec<Track> = doc.project().board.tracks.iter().cloned().collect();
    assert_eq!(after, before);
}

#[test]
fn shove_mode_keeps_square_corners_where_nothing_is_walked_round() {
    // Nothing in the way, and a track the leg pushes: either way the corner stays 90°.
    for wall in [false, true] {
        let mut doc = Document::new(Project::new("T"));
        if wall {
            // Below the first leg, its ends well clear of it: pushed down.
            let t = Track::straight(LayerId::TOP_COPPER, Point::mm(-5.0, -0.3), Point::mm(20.0, -0.3), mm(0.25));
            doc.execute(Command::Insert { objects: vec![Object::Track(t)] }).unwrap();
        }
        let mut t = PcbPlacer::default();
        t.set_tool(PcbTool::Route);
        t.settings.route_mode = view::pcb_tools::RouteMode::Shove;
        t.settings.corners = view::bend::Corners::Deg90;
        let (a, b) = (Point::mm(0.0, 0.0), Point::mm(10.0, 5.0));
        t.hover(&mut doc, Some((a, a)), mm(0.0));
        t.click(&mut doc).unwrap();
        t.hover(&mut doc, Some((b, b)), mm(0.0));
        t.click(&mut doc).unwrap();
        let new: Vec<&Track> = doc.project().board.tracks.iter().filter(|t| t.a == a || t.b == b).collect();
        assert_eq!(new.len(), 2, "two legs (wall: {wall}): {new:?}");
        if wall {
            assert!(doc.project().board.tracks.len() > 3, "the wall was pushed");
        }
        for t in new {
            assert!(t.a.x == t.b.x || t.a.y == t.b.y, "horizontal or vertical (wall: {wall}): {t:?}");
        }
    }
}

#[test]
fn the_route_tool_snaps_to_the_middle_of_off_grid_tracks() {
    let mut doc = Document::new(Project::new("T"));
    let l = LayerId::TOP_COPPER;
    // Off the 0.5 mm grid (as between header pins), and a wide one.
    let thin = Track::straight(l, Point::mm(0.0, 1.27), Point::mm(20.0, 1.27), mm(0.25));
    let wide = Track::straight(l, Point::mm(0.0, 5.19), Point::mm(20.0, 5.19), mm(0.4));
    let diag = Track::straight(l, Point::mm(0.0, 10.0), Point::mm(5.0, 15.0), mm(0.25));
    let ids = [thin.id, wide.id, diag.id];
    doc.execute(Command::Insert { objects: [thin, wide, diag].map(Object::Track).to_vec() }).unwrap();
    let snap =
        |doc: &mut Document, raw: Point, grid: Point| view::pcb_tools::snap_to_copper(doc, raw, grid, l, mm(0.3));
    // On the thin one: no grid point lies on it.
    let (p, item) = snap(&mut doc, Point::mm(10.1, 1.3), Point::mm(10.0, 1.5));
    assert_eq!(p, Point::mm(10.0, 1.27));
    assert_eq!(item, Some(editor_core::copper::CopperItem::Track(ids[0])));
    // Beside it, within the tolerance: still its middle.
    assert_eq!(snap(&mut doc, Point::mm(10.0, 1.6), Point::mm(10.0, 1.5)).0, Point::mm(10.0, 1.27));
    // On the wide one, a grid point at its edge: its middle, not the edge.
    assert_eq!(snap(&mut doc, Point::mm(10.0, 5.05), Point::mm(10.0, 5.0)).0, Point::mm(10.0, 5.19));
    // A diagonal one: the grid point projected onto it.
    let (p, item) = snap(&mut doc, Point::mm(2.6, 12.5), Point::mm(2.5, 12.5));
    assert_eq!(item, Some(editor_core::copper::CopperItem::Track(ids[2])));
    assert_eq!(p.y - p.x, mm(10.0), "on the line: {p:?}");
    // Track ends still win, and free space keeps the grid point.
    assert_eq!(snap(&mut doc, Point::mm(0.1, 1.3), Point::mm(0.0, 1.5)).0, Point::mm(0.0, 1.27));
    assert_eq!(snap(&mut doc, Point::mm(10.1, 3.1), Point::mm(10.0, 3.0)).0, Point::mm(10.0, 3.0));
}

#[test]
fn switching_back_to_the_layer_takes_the_via_back() {
    use view::pcb_tools::{RouteMode, ViaAt};
    for mode in [RouteMode::Shove, RouteMode::Walkaround, RouteMode::Highlight] {
        for via_at in ViaAt::ALL {
            let mut doc = Document::new(Project::new("T"));
            let mut t = PcbPlacer::default();
            t.set_tool(PcbTool::Route);
            t.settings.route_mode = mode;
            t.settings.via_at = *via_at;
            let (a, b) = (Point::mm(0.0, 0.0), Point::mm(10.0, 0.0));
            t.hover(&mut doc, Some((a, a)), mm(0.0));
            t.click(&mut doc).unwrap();
            t.hover(&mut doc, Some((b, b)), mm(0.0));
            t.click(&mut doc).unwrap();
            let top = t.settings.layer;
            // The pointer is still where the leg starts: the via waits for the click.
            t.next_layer(&mut doc);
            assert_eq!(leg_ghosts(&t, &doc).1, Some(b), "{mode:?}");
            assert_eq!((doc.project().board.vias.len(), t.settings.layer), (0, top), "{mode:?}");
            t.next_layer(&mut doc);
            assert_eq!((t.via_to(), leg_ghosts(&t, &doc).1), (None, None), "{mode:?}");
            // A click there places just the via, and the track goes on.
            t.next_layer(&mut doc);
            assert!(!t.click(&mut doc).unwrap());
            let board = &doc.project().board;
            assert_eq!((board.vias.len(), board.tracks.len()), (1, 1), "{mode:?}");
            assert_ne!(t.settings.layer, top);
            // On the via no other one is needed to go back.
            t.next_layer(&mut doc);
            assert_eq!(leg_ghosts(&t, &doc).1, None, "{mode:?}");
            assert!(!t.click(&mut doc).unwrap());
            assert_eq!((doc.project().board.vias.len(), t.settings.layer), (1, top), "{mode:?}");
            assert!(t.click(&mut doc).unwrap(), "another click ends the track");
        }
    }
}

#[test]
fn the_via_position_cycles_while_routing() {
    use view::pcb_tools::{RouteMode, ViaAt};
    let (top, bottom) = (LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER);
    let (a, b, corner) = (Point::mm(0.0, 0.0), Point::mm(10.0, 4.0), Point::mm(6.0, 0.0));
    for mode in [RouteMode::Shove, RouteMode::Walkaround, RouteMode::Highlight] {
        for armed_with in ViaAt::ALL {
            let mut doc = Document::new(Project::new("T"));
            // Beside the leg's start (pushed in Shove mode).
            let wall = Track::straight(bottom, Point::mm(-0.6, -3.0), Point::mm(-0.6, 3.0), mm(0.25));
            let shoves = mode == RouteMode::Shove;
            if shoves {
                doc.execute(Command::Insert { objects: vec![Object::Track(wall.clone())] }).unwrap();
            }
            let mut t = PcbPlacer::default();
            t.set_tool(PcbTool::Route);
            t.settings.route_mode = mode;
            t.settings.bend = view::bend::Bend::First;
            t.settings.via_at = *armed_with;
            t.hover(&mut doc, Some((a, a)), mm(0.3));
            t.click(&mut doc).unwrap();
            // Armed with the pointer still on the start, whatever the position is.
            t.next_layer(&mut doc);
            for _ in 0..2 * ViaAt::ALL.len() {
                t.settings.via_at = t.settings.via_at.next();
                t.hover(&mut doc, Some((b, b)), mm(0.3));
                let (layers, via) = match t.settings.via_at {
                    ViaAt::Pointer => ([top, top], b),
                    ViaAt::Corner => ([top, bottom], corner),
                    ViaAt::Start => ([bottom, bottom], a),
                };
                let tracks = vec![(layers[0], a, corner), (layers[1], corner, b)];
                assert_eq!(leg_ghosts(&t, &doc), (tracks, Some(via)), "{mode:?}");
                assert!(t.clash().is_none(), "{mode:?}: {:?}", t.clash());
                assert!(doc.project().board.vias.is_empty());
                let pushed = shoves && doc.project().board.tracks.get(wall.id) != Some(&wall);
                assert_eq!(pushed, shoves && t.settings.via_at == ViaAt::Start, "{mode:?}");
            }
            t.settings.via_at = ViaAt::Start;
            t.hover(&mut doc, Some((b, b)), mm(0.3));
            t.click(&mut doc).unwrap();
            let board = &doc.project().board;
            assert_eq!(board.vias.iter().map(|v| v.pos).collect::<Vec<_>>(), vec![a], "{mode:?}");
            assert!(board.tracks.iter().all(|t| t.layer == bottom), "{mode:?}");
            assert_eq!((t.settings.layer, t.via_to()), (bottom, None));
            let report = doc.run_drc();
            let bad = |v: &&_| matches!(v, ViolationKind::Clearance | ViolationKind::Short);
            assert_eq!(report.violations.iter().map(|v| &v.kind).filter(bad).count(), 0, "{mode:?}");
            doc.undo();
            let board = &doc.project().board;
            assert!(board.vias.is_empty() && board.tracks.len() == shoves as usize, "one undo step");
        }
    }
}

#[test]
fn a_via_at_the_start_that_breaks_a_rule_is_refused() {
    use view::pcb_tools::{RouteMode, ViaAt};
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(10.0, 0.0));
    for mode in [RouteMode::Shove, RouteMode::Walkaround, RouteMode::Highlight] {
        for end in [a, b] {
            let mut doc = Document::new(Project::new("T"));
            let mut wall =
                Track::straight(LayerId::BOTTOM_COPPER, Point::mm(-0.5, -3.0), Point::mm(-0.5, 3.0), mm(0.25));
            wall.locked = true;
            doc.execute(Command::Insert { objects: vec![Object::Track(wall)] }).unwrap();
            let mut t = PcbPlacer::default();
            t.set_tool(PcbTool::Route);
            t.settings.route_mode = mode;
            t.settings.via_at = ViaAt::Start;
            t.hover(&mut doc, Some((a, a)), mm(0.0));
            t.click(&mut doc).unwrap();
            t.next_layer(&mut doc);
            t.hover(&mut doc, Some((end, end)), mm(0.0));
            assert!(t.clash().is_some(), "{mode:?}");
            assert!(t.click(&mut doc).is_err(), "{mode:?}");
            assert!(doc.project().board.vias.is_empty());
        }
    }
}

#[test]
fn l_arms_a_via_at_the_pointer_that_the_click_places() {
    use view::pcb_tools::RouteMode;
    for mode in [RouteMode::Shove, RouteMode::Walkaround, RouteMode::Highlight] {
        let mut doc = Document::new(Project::new("T"));
        // A track the via comes close to (pushed in Shove mode).
        let wall = Track::straight(LayerId::TOP_COPPER, Point::mm(0.0, 8.6), Point::mm(20.0, 8.6), mm(0.25));
        doc.execute(Command::Insert { objects: vec![Object::Track(wall.clone())] }).unwrap();
        let mut t = PcbPlacer::default();
        t.set_tool(PcbTool::Route);
        t.settings.route_mode = mode;
        assert_eq!(t.settings.via_at, view::pcb_tools::ViaAt::Pointer, "the default");
        let (a, b, c) = (Point::mm(0.0, 0.0), Point::mm(10.0, 0.0), Point::mm(10.0, 8.0));
        t.hover(&mut doc, Some((a, a)), mm(0.0));
        t.click(&mut doc).unwrap();
        let top = t.settings.layer;
        t.hover(&mut doc, Some((b, b)), mm(0.0));
        // L arms it: nothing placed, the leg stays on top, the via follows the pointer.
        t.next_layer(&mut doc);
        assert_eq!(t.settings.layer, top);
        assert!(t.via_to().is_some_and(|l| l != top));
        assert_eq!((doc.project().board.vias.len(), doc.project().board.tracks.len()), (0, 1), "{mode:?}");
        let via_at = |t: &PcbPlacer, doc: &Document| {
            t.ghosts(doc).iter().find_map(|g| match g {
                PcbGhost::Via { pos, .. } => Some(*pos),
                _ => None,
            })
        };
        assert_eq!(via_at(&t, &doc), Some(b));
        // Esc takes it off; L again arms it.
        assert!(!t.escape());
        assert_eq!(t.via_to(), None);
        t.next_layer(&mut doc);
        // On to c, by the wall.
        t.hover(&mut doc, Some((c, c)), mm(0.0));
        assert_eq!(via_at(&t, &doc), Some(c), "{mode:?}");
        if mode == RouteMode::Shove {
            assert!(t.clash().is_none(), "{:?}", t.clash());
            assert_ne!(doc.project().board.tracks.get(wall.id), Some(&wall), "the via pushes the wall");
        } else {
            assert!(t.clash().is_some(), "the via is too close to the wall ({mode:?})");
            t.force = true;
            t.hover(&mut doc, Some((c, c)), mm(0.0));
        }
        let before = doc.project().board.tracks.len();
        t.click(&mut doc).unwrap();
        t.force = false;
        let board = &doc.project().board;
        assert_eq!(board.vias.iter().map(|v| v.pos).collect::<Vec<_>>(), vec![c], "{mode:?}");
        assert!(board.tracks.iter().any(|t| t.layer == top && (t.b == c || t.a == c)), "the leg to it on top");
        assert_ne!(t.settings.layer, top, "goes on on the other layer");
        assert_eq!(t.via_to(), None);
        if mode == RouteMode::Shove {
            let bad: Vec<_> = doc
                .run_drc()
                .violations
                .iter()
                .filter(|v| matches!(v.kind, ViolationKind::Clearance | ViolationKind::Short))
                .map(|v| v.message.clone())
                .collect();
            assert!(bad.is_empty(), "{bad:?}");
        }
        // One undo step: leg, via and pushes.
        doc.undo();
        assert_eq!(doc.project().board.vias.len(), 0, "{mode:?}");
        assert!(doc.project().board.tracks.len() < before + 1);
        assert_eq!(doc.project().board.tracks.get(wall.id), Some(&wall), "{mode:?}");
        // L twice: off again (two layers).
        let mut t2 = PcbPlacer::default();
        t2.set_tool(PcbTool::Route);
        t2.hover(&mut doc, Some((a, a)), mm(0.0));
        t2.click(&mut doc).unwrap();
        t2.hover(&mut doc, Some((b, b)), mm(0.0));
        t2.next_layer(&mut doc);
        t2.next_layer(&mut doc);
        assert_eq!(t2.via_to(), None);
        assert_eq!(t2.settings.layer, top);
    }
}

/// The track ghosts (layer, from, to) and the via ghost.
fn leg_ghosts(t: &PcbPlacer, doc: &Document) -> (Vec<(LayerId, Point, Point)>, Option<Point>) {
    let ghosts = t.ghosts(doc);
    let tracks = ghosts.iter().filter_map(|g| match g {
        PcbGhost::Track { layer, a, b, .. } => Some((*layer, *a, *b)),
        _ => None,
    });
    let via = ghosts.iter().find_map(|g| if let PcbGhost::Via { pos, .. } = g { Some(*pos) } else { None });
    (tracks.collect(), via)
}

#[test]
fn l_puts_the_via_at_the_corner() {
    use view::pcb_tools::{RouteMode, ViaAt};
    let (top, bottom) = (LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER);
    for mode in [RouteMode::Shove, RouteMode::Walkaround, RouteMode::Highlight] {
        let mut doc = Document::new(Project::new("T"));
        let mut t = PcbPlacer::default();
        t.set_tool(PcbTool::Route);
        t.settings.route_mode = mode;
        t.settings.bend = view::bend::Bend::First;
        t.settings.via_at = ViaAt::Corner;
        let (a, b, corner) = (Point::mm(0.0, 0.0), Point::mm(10.0, 4.0), Point::mm(6.0, 0.0));
        t.hover(&mut doc, Some((a, a)), mm(0.0));
        t.click(&mut doc).unwrap();
        t.hover(&mut doc, Some((b, b)), mm(0.0));
        t.next_layer(&mut doc);
        assert_eq!(leg_ghosts(&t, &doc), (vec![(top, a, corner), (bottom, corner, b)], Some(corner)), "{mode:?}");
        // No corner: at the pointer.
        let c = Point::mm(10.0, 0.0);
        t.hover(&mut doc, Some((c, c)), mm(0.0));
        assert_eq!(leg_ghosts(&t, &doc), (vec![(top, a, c)], Some(c)), "{mode:?}");
        // Another place while it's armed.
        t.hover(&mut doc, Some((b, b)), mm(0.0));
        t.settings.via_at = ViaAt::Pointer;
        t.hover(&mut doc, Some((b, b)), mm(0.0));
        assert_eq!(leg_ghosts(&t, &doc).1, Some(b), "{mode:?}");
        t.settings.via_at = ViaAt::Corner;
        t.hover(&mut doc, Some((b, b)), mm(0.0));
        t.click(&mut doc).unwrap();
        let board = &doc.project().board;
        assert_eq!(board.vias.iter().map(|v| v.pos).collect::<Vec<_>>(), vec![corner], "{mode:?}");
        let tracks: Vec<_> = board.tracks.iter().map(|t| (t.layer, t.a, t.b)).collect();
        assert_eq!(tracks, vec![(top, a, corner), (bottom, corner, b)], "{mode:?}");
        assert_eq!((t.settings.layer, t.via_to()), (bottom, None), "goes on on the other layer");
        doc.undo();
        assert!(doc.project().board.tracks.is_empty() && doc.project().board.vias.is_empty(), "one undo step");
    }
}

#[test]
fn both_layers_give_way_to_a_leg_with_a_via_at_its_corner() {
    use view::pcb_tools::{RouteMode, ViaAt};
    let (top, bottom) = (LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER);
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(10.0, 4.0));
    for mode in [RouteMode::Shove, RouteMode::Walkaround] {
        let mut doc = Document::new(Project::new("T"));
        // Beside the first part, across the second one, and ending where the pointer goes.
        let first = Track::straight(top, Point::mm(1.0, 0.3), Point::mm(4.0, 0.3), mm(0.25));
        let second = Track::straight(bottom, Point::mm(3.0, 2.0), Point::mm(14.0, 2.0), mm(0.25));
        // On the first part's layer the second one doesn't mind it.
        let above = Track::straight(top, Point::mm(9.0, 2.0), Point::mm(9.0, 6.0), mm(0.25));
        let walls = [&first, &second, &above].map(|t| Object::Track(t.clone())).to_vec();
        doc.execute(Command::Insert { objects: walls }).unwrap();
        let mut t = PcbPlacer::default();
        t.set_tool(PcbTool::Route);
        t.settings.route_mode = mode;
        t.settings.bend = view::bend::Bend::First;
        t.settings.via_at = ViaAt::Corner;
        t.hover(&mut doc, Some((a, a)), mm(0.0));
        t.click(&mut doc).unwrap();
        t.hover(&mut doc, Some((b, b)), mm(0.0));
        t.next_layer(&mut doc);
        assert!(t.clash().is_none() && t.stopped_short().is_none(), "{mode:?}: {:?}", t.stopped_short());
        t.click(&mut doc).unwrap();
        let board = &doc.project().board;
        assert_eq!(board.vias.len(), 1);
        assert_eq!(board.tracks.get(above.id), Some(&above), "{mode:?}");
        if mode == RouteMode::Walkaround {
            assert_eq!(board.tracks.get(second.id), Some(&second), "nothing moves");
        }
        assert!(board.tracks.iter().any(|t| t.layer == bottom && (t.a == b || t.b == b)), "gets there");
        let bad: Vec<_> = doc
            .run_drc()
            .violations
            .iter()
            .filter(|v| matches!(v.kind, ViolationKind::Clearance | ViolationKind::Short))
            .map(|v| v.message.clone())
            .collect();
        assert!(bad.is_empty(), "{mode:?}: {bad:?}");
        doc.undo();
        assert_eq!(doc.project().board.tracks.len(), 3, "{mode:?}");
        assert_eq!(doc.project().board.tracks.get(second.id), Some(&second), "{mode:?}");
    }
}

#[test]
fn a_leg_with_a_via_at_its_corner_ends_on_the_other_layers_copper() {
    let (a, b) = (Point::mm(0.0, 0.0), Point::mm(10.0, 4.0));
    let mut doc = Document::new(Project::new("T"));
    let goal = Track::straight(LayerId::BOTTOM_COPPER, b, Point::mm(14.0, 4.0), mm(0.25));
    doc.execute(Command::Insert { objects: vec![Object::Track(goal)] }).unwrap();
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.bend = view::bend::Bend::First;
    t.settings.via_at = view::pcb_tools::ViaAt::Corner;
    t.hover(&mut doc, Some((a, a)), mm(0.3));
    t.click(&mut doc).unwrap();
    let near = Point::mm(10.1, 4.1);
    t.hover(&mut doc, Some((near, near)), mm(0.3));
    t.next_layer(&mut doc);
    t.hover(&mut doc, Some((near, near)), mm(0.3));
    assert_eq!(t.position(), Some(b), "snaps to it");
    t.click(&mut doc).unwrap();
    let board = &doc.project().board;
    assert_eq!((board.vias.len(), board.tracks.len()), (1, 3));
    assert!(leg_ghosts(&t, &doc).0.is_empty(), "the track ended");
}

#[test]
fn the_via_position_saved_as_a_flag_is_kept() {
    use view::pcb_tools::{PcbSettings, ViaAt};
    let load = |json: &str| serde_json::from_str::<PcbSettings>(json).unwrap().via_at;
    assert_eq!(load(r#"{"via_at_cursor": false}"#), ViaAt::Start);
    assert_eq!(load(r#"{"via_at_cursor": true}"#), ViaAt::Pointer);
    for v in ViaAt::ALL {
        let saved = serde_json::to_string(&PcbSettings { via_at: *v, ..Default::default() }).unwrap();
        assert_eq!(load(&saved), *v);
    }
}

#[test]
fn routing_inside_a_zone_goes_on_after_each_leg() {
    // The demo's bottom layer is a GND zone.
    let mut doc = Document::new(view::demo::demo_project());
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.layer = LayerId::BOTTOM_COPPER;
    let (a, b, c) = (Point::mm(20.0, 5.0), Point::mm(25.0, 5.0), Point::mm(25.0, 7.0));
    t.hover(&mut doc, Some((a, a)), mm(0.0));
    assert!(!t.click(&mut doc).unwrap());
    assert_eq!(t.routing_net(), None, "free space in a zone is no net");
    t.hover(&mut doc, Some((b, b)), mm(0.0));
    assert!(!t.click(&mut doc).unwrap(), "the track goes on");
    t.hover(&mut doc, Some((c, c)), mm(0.0));
    assert!(!t.click(&mut doc).unwrap(), "and on");
    assert!(t.ghosts(&doc).iter().all(|g| !matches!(g, PcbGhost::Target(_))), "no target in the zone");
}

#[test]
fn draw_silkscreen_lines_snapping_to_pads() {
    let mut doc = Document::new(Project::new("T"));
    doc.execute(Command::import_parts(&builtin::builtin_library(), &[PART_RESISTOR]).unwrap()).unwrap();
    let (_, fp) = place(&mut doc, PART_RESISTOR, 0.0, Point::mm(10.0, 10.0));
    let p1 = pad(&doc, fp, "1");
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Draw(Draw::Line));
    t.settings.line.dashed = true;
    // The first point snaps to the pad's centre.
    assert!(!click_near(&mut t, &mut doc, p1));
    let end = Point::mm(30.0, 30.0);
    t.hover(&mut doc, Some((end, end)), mm(0.3));
    let ghost = PcbGhost::Graphic { layer: LayerId::TOP_SILK, shape: t.settings.line.line(p1, end, mm(0.15)) };
    assert!(t.ghosts(&doc).contains(&ghost), "{:?}", t.ghosts(&doc));
    assert!(!t.click(&mut doc).unwrap());
    // F: the next one goes on the bottom.
    t.flip();
    let corner = Point::mm(30.0, 40.0);
    t.hover(&mut doc, Some((corner, corner)), mm(0.3));
    t.click(&mut doc).unwrap();
    // Clicking the last point again ends the chain.
    assert!(t.click(&mut doc).unwrap() && !t.in_progress());
    let g: Vec<&BoardGraphic> = doc.project().board.graphics.iter().collect();
    assert_eq!(g.len(), 2);
    assert_eq!(g[0].shape, ghost_shape(&ghost));
    assert_eq!((g[0].layer, g[1].layer), (LayerId::TOP_SILK, LayerId::BOTTOM_SILK));
    assert!(t.escape(), "Esc with no line going leaves the tool");
}

fn ghost_shape(g: &PcbGhost) -> Shape {
    let PcbGhost::Graphic { shape, .. } = g else { panic!() };
    shape.clone()
}

#[test]
fn draw_a_filled_polygon_on_the_silkscreen() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Draw(Draw::Polygon));
    t.settings.fill = true;
    let corners = [Point::mm(0.0, 0.0), Point::mm(10.0, 0.0), Point::mm(5.0, 8.0)];
    for q in corners {
        t.hover(&mut doc, Some((q, q)), mm(0.3));
        assert!(!t.click(&mut doc).unwrap());
    }
    t.hover(&mut doc, Some((corners[0], corners[0])), mm(0.3));
    assert!(t.click(&mut doc).unwrap(), "closing it finishes it");
    let g = doc.project().board.graphics.iter().next().unwrap();
    assert_eq!(g.layer, LayerId::TOP_SILK);
    assert_eq!(g.shape, Shape::Polygon { points: corners.to_vec(), width: mm(0.15), fill: true, dash: None });
    // `/` turns an arc being drawn, not a track's corner.
    t.set_tool(PcbTool::Draw(Draw::Arc));
    for q in [Point::mm(20.0, 0.0), Point::mm(25.0, 0.0), Point::mm(20.0, 5.0)] {
        t.hover(&mut doc, Some((q, q)), mm(0.3));
        if q != Point::mm(20.0, 5.0) {
            t.click(&mut doc).unwrap();
        }
    }
    t.flip_arc();
    assert!(t.click(&mut doc).unwrap());
    let arc = doc.project().board.graphics.iter().last().unwrap();
    assert!(matches!(arc.shape, Shape::Arc { sweep, .. } if (sweep + 270.0).abs() < 1e-6), "{:?}", arc.shape);
}

#[test]
fn backspace_takes_back_the_routed_legs_one_by_one() {
    use view::pcb_tools::RouteMode;
    let (top, bottom) = (LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER);
    for mode in [RouteMode::Shove, RouteMode::Walkaround, RouteMode::Highlight] {
        let mut doc = Document::new(Project::new("T"));
        // The second leg ends across it: pushed in Shove mode.
        let wall = Track::straight(top, Point::mm(4.0, 5.5), Point::mm(16.0, 5.5), mm(0.25));
        if mode == RouteMode::Shove {
            doc.execute(Command::Insert { objects: vec![Object::Track(wall)] }).unwrap();
        }
        let board = |doc: &Document| {
            let b = &doc.project().board;
            (b.tracks.iter().cloned().collect::<Vec<_>>(), b.vias.len())
        };
        let mut t = PcbPlacer::default();
        t.set_tool(PcbTool::Route);
        t.settings.route_mode = mode;
        let click = |t: &mut PcbPlacer, doc: &mut Document, x, y| {
            let p = Point::mm(x, y);
            t.hover(doc, Some((p, p)), mm(0.0));
            assert!(!t.click(doc).unwrap(), "{mode:?}");
        };
        assert_eq!(t.step_back(&mut doc), Ok(false), "nothing is routed");
        let empty = board(&doc);
        click(&mut t, &mut doc, 0.0, 0.0);
        click(&mut t, &mut doc, 10.0, 0.0);
        let one = board(&doc);
        click(&mut t, &mut doc, 10.0, 5.2);
        let two = board(&doc);
        t.go_to_layer(&mut doc, bottom);
        click(&mut t, &mut doc, 10.0, 12.0);
        assert_eq!((t.settings.layer, board(&doc).1), (bottom, 1), "{mode:?}");

        // The leg and its via go together, back on the layer before.
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert_eq!((t.settings.layer, board(&doc)), (top, two.clone()), "{mode:?}");
        // An armed via goes first.
        t.go_to_layer(&mut doc, bottom);
        assert_eq!(t.via_to(), Some(bottom));
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert_eq!(t.via_to(), None);
        doc.drop_route_preview();
        assert_eq!(board(&doc), two, "{mode:?}");
        // The pushed wall springs back with its leg, and the track goes on from there.
        assert_eq!(t.step_back(&mut doc), Ok(true));
        doc.drop_route_preview();
        assert_eq!(board(&doc), one, "{mode:?}");
        click(&mut t, &mut doc, 14.0, 0.0);
        assert!(doc.project().board.tracks.iter().any(|t| t.a.y == 0 && t.b.y == 0 && t.a.x.max(t.b.x) == mm(14.0)));
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert_eq!(t.step_back(&mut doc), Ok(true));
        doc.drop_route_preview();
        assert_eq!(board(&doc), empty, "{mode:?}");
        // Then the start; the tool stays.
        assert!(t.in_progress());
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert!(!t.in_progress());
        assert_eq!((t.tool(), t.step_back(&mut doc)), (PcbTool::Route, Ok(false)));
        assert_eq!(board(&doc), empty, "{mode:?}");
    }
}

#[test]
fn backspace_while_routing_only_takes_back_the_tracks_own_legs() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    for x in [0.0, 5.0, 10.0] {
        let p = Point::mm(x, x);
        t.hover(&mut doc, Some((p, p)), mm(0.0));
        t.click(&mut doc).unwrap();
    }
    // Edited by someone else meanwhile (an agent): that isn't undone.
    let other = Track::straight(LayerId::TOP_COPPER, Point::mm(50.0, 0.0), Point::mm(60.0, 0.0), mm(0.25));
    doc.execute(Command::Insert { objects: vec![Object::Track(other.clone())] }).unwrap();
    assert!(t.step_back(&mut doc).is_err());
    assert!(t.in_progress() && doc.project().board.tracks.get(other.id).is_some());
    doc.undo();
    // A leg undone already only moves the start back.
    doc.undo();
    let tracks = doc.project().board.tracks.len();
    assert_eq!(t.step_back(&mut doc), Ok(true));
    assert_eq!(doc.project().board.tracks.len(), tracks);
    assert_eq!(t.step_back(&mut doc), Ok(true));
    assert!(doc.project().board.tracks.is_empty() && t.in_progress());
}

#[test]
fn the_layer_keys_go_to_a_layer_or_arm_a_via_to_it() {
    let (top, bottom) = (LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER);
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.go_to_layer(&mut doc, bottom);
    assert_eq!(t.settings.layer, bottom);
    t.go_to_layer(&mut doc, LayerId::inner(1));
    assert_eq!(t.settings.layer, bottom, "the board has no inner layers");
    t.go_to_layer(&mut doc, top);
    t.set_tool(PcbTool::Route);
    let p = Point::mm(0.0, 0.0);
    t.hover(&mut doc, Some((p, p)), mm(0.0));
    t.click(&mut doc).unwrap();
    for _ in 0..2 {
        t.go_to_layer(&mut doc, bottom);
        assert_eq!((t.settings.layer, t.via_to()), (top, Some(bottom)), "stays armed");
    }
    t.go_to_layer(&mut doc, top);
    assert_eq!(t.via_to(), None, "the leg's own layer takes the via back");
}

fn hover_click(t: &mut PcbPlacer, doc: &mut Document, x: f64, y: f64) {
    let p = Point::mm(x, y);
    t.hover(doc, Some((p, p)), mm(0.0));
    assert!(!t.click(doc).unwrap(), "goes on");
}

/// The tracks as (layer, ends in order), sorted; and the vias.
fn routed(doc: &Document) -> (Vec<(LayerId, Point, Point)>, Vec<Point>) {
    let b = &doc.project().board;
    let key = |p: &Point| (p.x, p.y);
    let ends = |t: &Track| if key(&t.a) <= key(&t.b) { (t.layer, t.a, t.b) } else { (t.layer, t.b, t.a) };
    let mut tracks: Vec<_> = b.tracks.iter().map(ends).collect();
    tracks.sort_by_key(|t| (key(&t.1), key(&t.2)));
    (tracks, b.vias.iter().map(|v| v.pos).collect())
}

#[test]
fn backspace_takes_back_a_leg_with_a_corner_in_two_steps() {
    use view::pcb_tools::{RouteMode, ViaAt};
    let (top, bottom) = (LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER);
    let (a, corner, b) = (Point::mm(0.0, 0.0), Point::mm(6.0, 0.0), Point::mm(10.0, 4.0));
    for mode in [RouteMode::Shove, RouteMode::Walkaround, RouteMode::Highlight] {
        // Without a via, then with one at each position.
        for via_at in [None, Some(ViaAt::Pointer), Some(ViaAt::Corner), Some(ViaAt::Start)] {
            let mut doc = Document::new(Project::new("T"));
            let mut t = PcbPlacer::default();
            t.set_tool(PcbTool::Route);
            t.settings.route_mode = mode;
            t.settings.bend = view::bend::Bend::First;
            hover_click(&mut t, &mut doc, 0.0, 0.0);
            if let Some(at) = via_at {
                t.settings.via_at = at;
                t.go_to_layer(&mut doc, bottom);
            }
            hover_click(&mut t, &mut doc, 10.0, 4.0);
            let why = format!("{mode:?} {via_at:?}");
            let (l1, l2, vias) = match via_at {
                None => (top, top, vec![]),
                Some(ViaAt::Pointer) => (top, top, vec![b]),
                Some(ViaAt::Corner) => (top, bottom, vec![corner]),
                Some(ViaAt::Start) => (bottom, bottom, vec![a]),
            };
            assert_eq!(routed(&doc), (vec![(l1, a, corner), (l2, corner, b)], vias.clone()), "{why}");
            // The section after the corner: a via at the end goes with it, the others stay.
            assert_eq!(t.step_back(&mut doc), Ok(true));
            let vias = if via_at == Some(ViaAt::Pointer) { vec![] } else { vias };
            let layer = if vias.is_empty() { top } else { bottom };
            assert_eq!(routed(&doc), (vec![(l1, a, corner)], vias), "{why}");
            assert_eq!(t.settings.layer, layer, "{why}");
            assert_eq!(leg_ghosts(&t, &doc).0.first().map(|g| (g.0, g.1)), Some((layer, corner)), "{why}");
            // The rest, back on the first layer.
            assert_eq!(t.step_back(&mut doc), Ok(true));
            assert_eq!((routed(&doc), t.settings.layer), ((vec![], vec![]), top), "{why}");
            assert!(t.in_progress());
            assert_eq!(t.step_back(&mut doc), Ok(true));
            assert!(!t.in_progress());
            // One undo step a click: nothing of it is left to undo.
            assert!(doc.undo().is_none(), "{why}");
        }
    }
}

#[test]
fn backspace_to_the_corner_lets_pushed_tracks_spring_back() {
    use view::pcb_tools::RouteMode;
    let mut doc = Document::new(Project::new("T"));
    // Only the second section runs into it.
    let wall = Track::straight(LayerId::TOP_COPPER, Point::mm(2.0, 5.5), Point::mm(20.0, 5.5), mm(0.25));
    doc.execute(Command::Insert { objects: vec![Object::Track(wall.clone())] }).unwrap();
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.route_mode = RouteMode::Shove;
    t.settings.corners = view::bend::Corners::Deg90;
    t.settings.bend = view::bend::Bend::First;
    hover_click(&mut t, &mut doc, 0.0, 0.0);
    hover_click(&mut t, &mut doc, 10.0, 5.2);
    assert_ne!(doc.project().board.tracks.get(wall.id), Some(&wall), "pushed");
    assert_eq!(t.step_back(&mut doc), Ok(true));
    doc.drop_route_preview();
    let top = LayerId::TOP_COPPER;
    let expected = vec![(top, Point::mm(0.0, 0.0), Point::mm(10.0, 0.0)), (top, wall.a, wall.b)];
    assert_eq!(routed(&doc).0, expected);
}

#[test]
fn backspace_takes_a_rounded_corner_with_the_section_after_it() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Route);
    t.settings.corners = view::bend::Corners::Arc90;
    hover_click(&mut t, &mut doc, 0.0, 0.0);
    hover_click(&mut t, &mut doc, 10.0, 4.0);
    assert!(doc.project().board.tracks.iter().any(|t| t.mid.is_some()));
    assert_eq!(t.step_back(&mut doc), Ok(true));
    assert!(doc.project().board.tracks.iter().all(|t| t.mid.is_none()));
    assert!(doc.project().board.tracks.len() <= 1);
}

#[test]
fn backspace_takes_back_corners_of_areas_and_points_of_drawings() {
    let mut doc = Document::new(Project::new("T"));
    for tool in [PcbTool::Keepout, PcbTool::Draw(Draw::Polygon)] {
        let mut t = PcbPlacer::default();
        t.set_tool(tool);
        assert_eq!(t.step_back(&mut doc), Ok(false));
        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (20.0, 20.0)] {
            hover_click(&mut t, &mut doc, x, y);
        }
        assert_eq!(t.step_back(&mut doc), Ok(true));
        hover_click(&mut t, &mut doc, 10.0, 10.0);
        let p = Point::mm(0.0, 0.0);
        t.hover(&mut doc, Some((p, p)), mm(0.0));
        assert!(t.click(&mut doc).unwrap(), "closed");
    }
    let corners = vec![Point::mm(0.0, 0.0), Point::mm(10.0, 0.0), Point::mm(10.0, 10.0)];
    let board = &doc.project().board;
    assert_eq!(board.keepouts.iter().next().unwrap().outline, corners);
    let drawn = board.graphics.iter().next().unwrap();
    assert!(matches!(&drawn.shape, Shape::Polygon { points, .. } if *points == corners));

    // A line chain: with the line that led there.
    let mut doc = Document::new(Project::new("T"));
    let mut t = PcbPlacer::default();
    t.set_tool(PcbTool::Draw(Draw::Line));
    for (x, lines) in [(0.0, 0), (5.0, 1), (9.0, 2)] {
        hover_click(&mut t, &mut doc, x, x);
        assert_eq!(doc.project().board.graphics.len(), lines);
    }
    for lines in [1, 0] {
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert_eq!(doc.project().board.graphics.len(), lines);
        assert!(t.in_progress());
    }
    assert_eq!(t.step_back(&mut doc), Ok(true));
    assert_eq!((t.in_progress(), t.step_back(&mut doc)), (false, Ok(false)));
}
