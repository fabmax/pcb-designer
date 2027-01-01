//! Dragging the loose end of a track or wire along its line (longer, shorter, gone).

use editor_core::Command;
use model::*;
use view::{Document, Interaction, KeyAction, PointerInput, ProjectTarget, SnapKeys, ViewId};

const TOP: LayerId = LayerId::TOP_COPPER;

fn track(a: (f64, f64), b: (f64, f64)) -> Track {
    Track::straight(TOP, Point::mm(a.0, a.1), Point::mm(b.0, b.1), mm(0.25))
}

fn board(tracks: &[&Track]) -> Document {
    let mut doc = Document::new(Project::new("T"));
    let objects = tracks.iter().map(|&t| Object::Track(t.clone())).collect();
    doc.execute(Command::Insert { objects }).unwrap();
    doc.parts().0.current_copper();
    doc
}

fn input(p: Point) -> PointerInput {
    PointerInput { world: Some(p), tolerance: mm(0.3), drag_threshold: mm(0.3), ..Default::default() }
}

fn start(it: &mut Interaction<ObjectId>, t: &mut ProjectTarget, from: Point) {
    it.pointer(t, &PointerInput { pressed: true, down: true, ..input(from) });
}

fn to(it: &mut Interaction<ObjectId>, t: &mut ProjectTarget, p: Point) {
    it.pointer(t, &PointerInput { down: true, ..input(p) });
}

/// Drag from `from` over `by` and let go.
fn drag(doc: &mut Document, keys: SnapKeys, from: Point, by: &[Point]) -> Interaction<ObjectId> {
    let mut it = Interaction::new(mm(0.5));
    it.keys = keys;
    let t = &mut doc.target(ViewId::Board);
    start(&mut it, t, from);
    for &d in by {
        to(&mut it, t, from + d);
        to(&mut it, t, from + d);
    }
    it.pointer(t, &PointerInput { released: true, ..input(from + *by.last().unwrap()) });
    it
}

fn ends(doc: &Document, t: &Track) -> Option<(Point, Point)> {
    doc.project().board.tracks.get(t.id).map(|t| (t.a, t.b))
}

const NONE: SnapKeys = SnapKeys { fine: false, grid_only: false, free: false };

#[test]
fn a_loose_end_makes_its_track_longer_and_shorter() {
    // An L whose horizontal section ends loose.
    let (up, t) = (track((0.0, 5.0), (0.0, 0.0)), track((0.0, 0.0), (10.0, 0.0)));
    for (x, sideways) in [(3.1, 0.0), (-4.2, 2.0)] {
        let mut doc = board(&[&up, &t]);
        let it = drag(&mut doc, NONE, t.b, &[Point::mm(x, sideways)]);
        let on_grid = (x * 2.0).round() / 2.0;
        assert_eq!(ends(&doc, &t), Some((t.a, Point::mm(10.0 + on_grid, 0.0))), "only along itself");
        assert_eq!(ends(&doc, &up), Some((up.a, up.b)));
        assert_eq!(it.selection, [ObjectId::Track(t.id)]);
        doc.undo();
        assert_eq!(ends(&doc, &t), Some((t.a, t.b)), "one undo step");
    }
    // The middle still moves across, and so does the attached end.
    for from in [Point::mm(5.0, 0.0), Point::mm(0.3, 0.0)] {
        let mut doc = board(&[&up, &t]);
        drag(&mut doc, NONE, from, &[Point::mm(1.0, -2.0)]);
        assert_eq!(ends(&doc, &t), Some((Point::mm(0.0, -2.0), Point::mm(10.0, -2.0))));
    }
}

#[test]
fn a_diagonal_end_stays_on_its_line() {
    let t = track((0.0, 0.0), (5.0, 5.0));
    let mut doc = board(&[&t]);
    drag(&mut doc, NONE, t.b, &[Point::mm(3.0, 1.2)]);
    assert_eq!(ends(&doc, &t), Some((t.a, Point::mm(7.0, 7.0))));
    // Its `a` end, off the grid without snapping.
    drag(&mut doc, SnapKeys { free: true, ..NONE }, t.a, &[Point::mm(-1.1, -1.1)]);
    assert_eq!(ends(&doc, &t), Some((Point::mm(-1.1, -1.1), Point::mm(7.0, 7.0))));
}

#[test]
fn drawn_back_to_its_other_end_the_track_is_gone() {
    let (up, t) = (track((0.0, 5.0), (0.0, 0.0)), track((0.0, 0.0), (3.0, 0.0)));
    for x in [-2.9, -3.0, -8.0] {
        let mut doc = board(&[&up, &t]);
        drag(&mut doc, NONE, t.b, &[Point::mm(x, 0.0)]);
        assert_eq!(ends(&doc, &t), None, "{x}");
        assert_eq!(ends(&doc, &up), Some((up.a, up.b)));
        doc.undo();
        assert_eq!(ends(&doc, &t), Some((t.a, t.b)));
    }
    // Back out again in the same drag, it returns, selected.
    let mut doc = board(&[&up, &t]);
    let it = drag(&mut doc, NONE, t.b, &[Point::mm(-8.0, 0.0), Point::mm(1.0, 0.0)]);
    assert_eq!(ends(&doc, &t), Some((t.a, Point::mm(4.0, 0.0))));
    assert_eq!(it.selection, [ObjectId::Track(t.id)]);
    // Esc takes it all back.
    let mut it = Interaction::new(mm(0.5));
    let target = &mut doc.target(ViewId::Board);
    start(&mut it, target, Point::mm(4.0, 0.0));
    to(&mut it, target, Point::mm(-4.0, 0.0));
    to(&mut it, target, Point::mm(-4.0, 0.0));
    it.key(target, KeyAction::Escape);
    assert_eq!(ends(&doc, &t), Some((t.a, Point::mm(4.0, 0.0))));
}

#[test]
fn a_longer_track_stops_at_the_clearance_or_shoves() {
    let (t, wall) = (track((0.0, 0.0), (5.0, 0.0)), track((10.0, -5.0), (10.0, 5.0)));
    let x = |doc: &Document| ends(doc, &t).unwrap().1.x;
    let clearance = Project::new("T").board.rules.clearance;
    for by in [5.0, 9.0] {
        let mut doc = board(&[&t, &wall]);
        drag(&mut doc, NONE, t.b, &[Point::mm(by, 0.0)]);
        assert_eq!(x(&doc), mm(10.0) - mm(0.25) - clearance, "{by}");
    }
    // Alt: across it.
    let mut doc = board(&[&t, &wall]);
    drag(&mut doc, SnapKeys { grid_only: true, ..NONE }, t.b, &[Point::mm(4.9, 0.0)]);
    assert!(doc.project().board.tracks.iter().any(|t| t.b == Point::mm(10.0, 0.0)));
    // Shove: the wall gives way.
    let mut doc = board(&[&t, &wall]);
    doc.parts().1.drag_shove = true;
    drag(&mut doc, NONE, t.b, &[Point::mm(5.0, 0.0)]);
    assert_eq!(x(&doc), mm(10.0));
    assert!(doc.project().board.tracks.len() > 2, "the wall goes round");
}

#[test]
fn only_loose_ends_of_a_track_on_its_own_are_offered() {
    let (up, t) = (track((0.0, 5.0), (0.0, 0.0)), track((0.0, 0.0), (10.0, 0.0)));
    let mut doc = board(&[&up, &t]);
    let mut it = Interaction::new(mm(0.5));
    let target = &mut doc.target(ViewId::Board);
    let mut at = |it: &mut Interaction<ObjectId>, x: f64, y: f64| {
        it.pointer(target, &input(Point::mm(x, y)));
        it.loose_end().map(|e| e.at)
    };
    assert_eq!(at(&mut it, 9.8, 0.1), Some(t.b));
    assert_eq!(at(&mut it, 10.3, 0.0), Some(t.b));
    assert_eq!(at(&mut it, 5.0, 0.0), None);
    assert_eq!(at(&mut it, 0.2, 0.0), None, "attached");
    assert_eq!(at(&mut it, 20.0, 0.0), None);
    // Selected together with others, they move together.
    it.selection = vec![ObjectId::Track(up.id), ObjectId::Track(t.id)];
    assert_eq!(at(&mut it, 9.8, 0.0), None);
}

#[test]
fn a_longer_track_snaps_to_its_nets_copper_off_the_grid() {
    let mut doc = Document::new(view::demo::demo_project());
    // A pad with a net, its part moved off to free space, and nothing routed.
    let fp = doc.project().board.footprints.iter().next().unwrap().clone();
    let all = doc.project().board.tracks.iter().map(|t| ObjectId::Track(t.id)).collect();
    doc.execute(Command::Delete { ids: all }).unwrap();
    let delta = Point::mm(400.0, 400.0) - fp.pos;
    doc.execute(Command::Move { ids: vec![ObjectId::Footprint(fp.id)], delta, keep_connected: false }).unwrap();
    let pad = editor_core::query::pad_positions(doc.project(), fp.id)[0].2;
    let layer = if fp.side == Side::Bottom { LayerId::BOTTOM_COPPER } else { TOP };
    let at = |x: f64, y: f64| pad + Point::mm(x, y);
    // From the pad up, over and back down 26.13 mm to its right; a stub between them.
    let corners = [at(0.0, 0.0), at(0.0, 30.0), at(26.13, 30.0), at(26.13, 10.0)];
    let mut tracks: Vec<Track> = corners.windows(2).map(|w| Track::straight(layer, w[0], w[1], mm(0.25))).collect();
    let stub = Track::straight(layer, at(0.0, 20.0), at(20.0, 20.0), mm(0.25));
    tracks.push(stub.clone());
    doc.execute(Command::Insert { objects: tracks.into_iter().map(Object::Track).collect() }).unwrap();
    doc.parts().0.current_copper();
    let end = |doc: &Document| ends(doc, &stub).unwrap().1 - pad;
    drag(&mut doc, NONE, stub.b, &[Point::mm(6.0, 0.0)]);
    assert_eq!(end(&doc), Point::mm(26.13, 20.0), "on the track there");
}

/// Drag on a sheet with `objects` (wires etc.) from `from` by `by`, on the 1.27 mm grid.
fn on_sheet(objects: impl Fn(Id) -> Vec<Object>, from: Point, by: Point) -> (Document, Interaction<ObjectId>) {
    let mut doc = Document::new(Project::new("T"));
    let sheet = doc.project().schematic.sheets.iter().next().unwrap().id;
    doc.execute(Command::Insert { objects: objects(sheet) }).unwrap();
    let mut it = Interaction::new(mm(1.27));
    let t = &mut doc.target(ViewId::Sheet(sheet));
    start(&mut it, t, from);
    to(&mut it, t, from + by);
    to(&mut it, t, from + by);
    it.pointer(t, &PointerInput { released: true, ..input(from + by) });
    (doc, it)
}

fn g(x: i64, y: i64) -> Point {
    Point::new(x * 1_270_000, y * 1_270_000)
}

fn wires(doc: &Document) -> Vec<(Point, Point)> {
    doc.project().schematic.wires.iter().map(|w| (w.a, w.b)).collect()
}

#[test]
fn a_loose_wire_end_makes_its_wire_longer_and_shorter() {
    let wire = |sheet, a, b| Object::Wire(Wire { id: Id::new(), sheet, a, b });
    let corner = |s| vec![wire(s, g(0, 8), g(0, 0)), wire(s, g(0, 0), g(10, 0))];
    for (by, end) in [(g(3, 2), Some(13)), (g(-4, 1), Some(6)), (g(-10, 0), None), (g(-15, 0), None)] {
        let (mut doc, _) = on_sheet(corner, g(10, 0), by);
        let mut expected = vec![(g(0, 8), g(0, 0))];
        expected.extend(end.map(|x| (g(0, 0), g(x, 0))));
        assert_eq!(wires(&doc), expected, "{by:?}");
        doc.undo();
        assert_eq!(wires(&doc).len(), 2, "one undo step");
        assert!(wires(&doc).contains(&(g(0, 0), g(10, 0))));
    }
    // The attached end drags the wire across itself, as before.
    let (doc, _) = on_sheet(corner, g(0, 0) + Point::mm(0.5, 0.0), g(0, -2));
    assert!(wires(&doc).contains(&(g(0, -2), g(10, -2))), "{:?}", wires(&doc));
    // 45°, and a bus.
    let (doc, _) = on_sheet(|s| vec![wire(s, g(0, 0), g(4, 4))], g(4, 4), g(2, 2));
    assert_eq!(wires(&doc), [(g(0, 0), g(6, 6))]);
    let bus = |sheet| vec![Object::BusWire(BusWire { id: Id::new(), sheet, a: g(0, 0), b: g(0, 9) })];
    let (doc, _) = on_sheet(bus, g(0, 9), g(1, -3));
    let bus = doc.project().schematic.bus_wires.iter().next().unwrap();
    assert_eq!((bus.a, bus.b), (g(0, 0), g(0, 6)));
}

#[test]
fn a_loose_wire_end_meets_wires_and_keeps_its_labels() {
    let wire = |sheet, a, b| Object::Wire(Wire { id: Id::new(), sheet, a, b });
    // A wire off the grid to its right: the end lands on it, as a tee.
    let x = g(14, 0).x + 400_000;
    let other = move |s| vec![wire(s, g(0, 0), g(10, 0)), wire(s, Point::new(x, -5_080_000), Point::new(x, 5_080_000))];
    let (doc, _) = on_sheet(other, g(10, 0), Point::new(x - g(10, 0).x - 100_000, 0));
    assert!(wires(&doc).contains(&(g(0, 0), Point::new(x, 0))), "{:?}", wires(&doc));
    assert_eq!(wires(&doc).len(), 3, "the other one is split there");
    // A label on the wire: no further back than to it.
    let labelled = |at| {
        move |s| {
            let mut doc = Document::new(Project::new("T"));
            doc.execute(Command::AddLabel {
                sheet: None,
                name: "A".into(),
                pos: at,
                rotation: Angle::ZERO,
                kind: LabelKind::default(),
                shape: LabelShape::default(),
                style: None,
            })
            .unwrap();
            let mut label = doc.project().schematic.labels.iter().next().unwrap().clone();
            label.sheet = s;
            vec![wire(s, g(0, 0), g(10, 0)), Object::Label(label)]
        }
    };
    let (doc, _) = on_sheet(labelled(g(4, 0)), g(10, 0), g(-9, 0));
    assert_eq!(wires(&doc), [(g(0, 0), g(4, 0))]);
    // At the end: not loose.
    let (doc, _) = on_sheet(labelled(g(10, 0)), g(10, 0) - Point::mm(0.4, 0.0), g(-3, 0));
    assert!(!wires(&doc).contains(&(g(0, 0), g(7, 0))));
}

#[test]
fn a_dragged_end_is_not_offered_where_it_was() {
    let t = track((0.0, 0.0), (10.0, 0.0));
    let (mut doc, mut it) = (board(&[&t]), Interaction::new(mm(0.5)));
    let target = &mut doc.target(ViewId::Board);
    let at = |it: &Interaction<ObjectId>| it.loose_end().map(|e| e.at);
    // A click keeps it.
    start(&mut it, target, t.b);
    it.pointer(target, &PointerInput { released: true, ..input(t.b) });
    assert_eq!(at(&it), Some(t.b));
    let new = Point::mm(13.0, 0.0);
    start(&mut it, target, t.b);
    to(&mut it, target, new);
    to(&mut it, target, new);
    assert_eq!(at(&it), Some(new));
    // The frame of the release, then hovering.
    it.pointer(target, &PointerInput { released: true, ..input(new) });
    assert_eq!(at(&it), None);
    it.pointer(target, &input(new));
    assert_eq!(at(&it), Some(new));
}
