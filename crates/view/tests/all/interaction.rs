use editor_core::Command;
use model::*;
use view::demo::demo_project;
use view::{Document, Interaction, KeyAction, PointerInput, ProjectTarget, SnapKeys, Target, ViewId};

fn input(p: Point) -> PointerInput {
    PointerInput { world: Some(p), tolerance: mm(0.3), drag_threshold: mm(0.5), ..Default::default() }
}

fn press(it: &mut Interaction<ObjectId>, t: &mut ProjectTarget, p: Point) {
    it.pointer(t, &PointerInput { pressed: true, down: true, ..input(p) });
}

fn drag(it: &mut Interaction<ObjectId>, t: &mut ProjectTarget, p: Point) {
    it.pointer(t, &PointerInput { down: true, ..input(p) });
}

fn release(it: &mut Interaction<ObjectId>, t: &mut ProjectTarget, p: Point) {
    it.pointer(t, &PointerInput { released: true, ..input(p) });
}

fn symbol(doc: &Document, refdes: &str) -> SymbolInstance {
    let c = doc.project().schematic.component_by_refdes(refdes).unwrap().id;
    doc.project().schematic.symbols_of(c).next().unwrap().clone()
}

#[test]
fn click_selects_and_drag_is_one_undo_step() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    let r1 = symbol(&doc, "R1");
    // R1 is on the demo's Indicator sheet.
    let v = ViewId::Sheet(r1.sheet);
    let id = ObjectId::Symbol(r1.id);

    press(&mut it, &mut doc.target(v), r1.pos);
    assert_eq!(it.selection, vec![id]);
    // Several intermediate positions, final one off-grid: the result snaps.
    for x in [1.0, 2.0, 3.0, 5.3] {
        drag(&mut it, &mut doc.target(v), r1.pos + Point::mm(x, 0.0));
    }
    assert!(it.is_dragging());
    // The readout shows where the symbol is (snapped), not the pointer.
    assert_eq!(it.drag_position(), Some(r1.pos + Point::mm(5.08, 0.0)));
    release(&mut it, &mut doc.target(v), r1.pos + Point::mm(5.3, 0.0));
    assert_eq!(it.drag_position(), None);
    let moved = symbol(&doc, "R1");
    assert_eq!(moved.pos, r1.pos + Point::mm(5.08, 0.0));

    assert_eq!(doc.editor().history().undo_label(), Some("Move 1 object(s)"));
    doc.undo();
    assert_eq!(symbol(&doc, "R1").pos, r1.pos);
    assert!(!doc.is_modified());

    // Without snapping the drag lands exactly where the pointer went.
    it.snap = false;
    press(&mut it, &mut doc.target(v), r1.pos);
    drag(&mut it, &mut doc.target(v), r1.pos + Point::mm(5.3, 0.0));
    release(&mut it, &mut doc.target(v), r1.pos + Point::mm(5.3, 0.0));
    assert_eq!(symbol(&doc, "R1").pos, r1.pos + Point::mm(5.3, 0.0));
    assert_eq!(it.snap(Point::mm(0.123, 0.0)), Point::mm(0.123, 0.0));
}

#[test]
fn snapping_keys_pick_the_grid() {
    let mut it = Interaction::<ObjectId>::new(mm(1.27));
    it.fine = mm(0.254);
    let p = Point::mm(1.0, 0.3);
    assert_eq!(it.snap(p), Point::mm(1.27, 0.0));
    // Shift: the fine grid.
    it.keys = SnapKeys { fine: true, ..Default::default() };
    assert_eq!((it.step(), it.snap(p)), (mm(0.254), Point::mm(1.016, 0.254)));
    // Ctrl: nowhere, whatever else is held.
    it.keys = SnapKeys { fine: true, grid_only: true, free: true };
    assert_eq!(it.snap(p), p);
    assert!(!it.snaps());
    // Alt: the grid even with snapping off, Shift+Alt the fine one.
    it.snap = false;
    it.keys = SnapKeys::default();
    assert_eq!(it.snap(p), p);
    it.keys = SnapKeys { grid_only: true, ..Default::default() };
    assert_eq!(it.snap(p), Point::mm(1.27, 0.0));
    it.keys = SnapKeys { grid_only: true, fine: true, ..Default::default() };
    assert_eq!(it.snap(p), Point::mm(1.016, 0.254));
}

#[test]
fn a_drag_snaps_to_the_fine_grid_with_shift_and_nowhere_with_ctrl() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    it.fine = mm(0.254);
    let r1 = symbol(&doc, "R1");
    let v = ViewId::Sheet(r1.sheet);
    press(&mut it, &mut doc.target(v), r1.pos);
    it.keys.fine = true;
    drag(&mut it, &mut doc.target(v), r1.pos + Point::mm(1.0, 0.0));
    release(&mut it, &mut doc.target(v), r1.pos + Point::mm(1.0, 0.0));
    assert_eq!(symbol(&doc, "R1").pos, r1.pos + Point::mm(1.016, 0.0));
    it.keys = SnapKeys { free: true, ..Default::default() };
    let at = symbol(&doc, "R1").pos;
    press(&mut it, &mut doc.target(v), at);
    drag(&mut it, &mut doc.target(v), at + Point::mm(1.123, 0.0));
    release(&mut it, &mut doc.target(v), at + Point::mm(1.123, 0.0));
    assert_eq!(symbol(&doc, "R1").pos, at + Point::mm(1.123, 0.0));
}

#[test]
fn a_drag_can_go_back_to_where_it_started() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    let r1 = symbol(&doc, "R1");
    let v = ViewId::Sheet(r1.sheet);
    press(&mut it, &mut doc.target(v), r1.pos);
    drag(&mut it, &mut doc.target(v), r1.pos + Point::mm(1.0, 0.0));
    drag(&mut it, &mut doc.target(v), r1.pos + Point::mm(5.08, 0.0));
    assert_eq!(symbol(&doc, "R1").pos, r1.pos + Point::mm(5.08, 0.0));
    // Back at the start, the symbol is too (not held at its last place as if refused).
    drag(&mut it, &mut doc.target(v), r1.pos);
    assert_eq!(symbol(&doc, "R1").pos, r1.pos);
    release(&mut it, &mut doc.target(v), r1.pos);
    assert_eq!(symbol(&doc, "R1").pos, r1.pos);
    assert!(!doc.is_modified());
}

#[test]
fn escape_cancels_drag_including_rotation() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    let r1 = symbol(&doc, "R1");
    // R1 is on the demo's Indicator sheet.
    let v = ViewId::Sheet(r1.sheet);
    press(&mut it, &mut doc.target(v), r1.pos);
    drag(&mut it, &mut doc.target(v), r1.pos + Point::mm(10.0, 0.0));
    it.key(&mut doc.target(v), KeyAction::Rotate);
    assert_ne!(symbol(&doc, "R1").rotation, r1.rotation);
    it.key(&mut doc.target(v), KeyAction::Escape);
    assert_eq!(symbol(&doc, "R1"), r1);
    assert!(!doc.is_modified());
    assert!(!it.is_dragging());
}

#[test]
fn box_select_inside_and_crossing() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    let r1 = symbol(&doc, "R1");
    // R1 is on the demo's Indicator sheet.
    let v = ViewId::Sheet(r1.sheet);
    // A box around R1 only, from empty space.
    let a = r1.pos + Point::mm(-6.5, 6.0);
    let b = r1.pos + Point::mm(6.5, -6.0);
    // Without Shift, either direction selects what the box encloses.
    let mut inside = Vec::new();
    for (from, to) in [(a, b), (b, a)] {
        press(&mut it, &mut doc.target(v), from);
        drag(&mut it, &mut doc.target(v), to);
        assert!(it.box_rect().is_some_and(|(_, crossing)| !crossing));
        release(&mut it, &mut doc.target(v), to);
        assert!(it.selection.contains(&ObjectId::Symbol(r1.id)));
        inside.push(it.selection.clone());
    }
    assert_eq!(inside[0], inside[1]);

    // A thin box across R1's middle encloses nothing; with Alt it touches R1, which shows
    // as selected while dragging.
    let (c, d) = (r1.pos + Point::mm(-0.3, 6.0), r1.pos + Point::mm(0.3, -6.0));
    press(&mut it, &mut doc.target(v), c);
    drag(&mut it, &mut doc.target(v), d);
    release(&mut it, &mut doc.target(v), d);
    assert!(!it.selection.contains(&ObjectId::Symbol(r1.id)));
    let alt = |p| PointerInput { alt: true, ..input(p) };
    press(&mut it, &mut doc.target(v), c);
    it.pointer(&mut doc.target(v), &PointerInput { down: true, ..alt(d) });
    assert!(it.box_rect().is_some_and(|(_, crossing)| crossing));
    assert!(doc.view(v).is_highlighted(ObjectId::Symbol(r1.id)), "live preview");
    assert!(it.selection.is_empty(), "the box replaces the selection");
    it.pointer(&mut doc.target(v), &PointerInput { released: true, ..alt(d) });
    assert!(it.selection.contains(&ObjectId::Symbol(r1.id)));

    // Shift adds to the selection; the preview shows both.
    let selected = it.selection.clone();
    let shift = |p| PointerInput { shift: true, ..input(p) };
    let (e, f) = (a + Point::mm(30.0, 0.0), b + Point::mm(30.0, 0.0));
    press(&mut it, &mut doc.target(v), e);
    it.pointer(&mut doc.target(v), &PointerInput { down: true, ..shift(f) });
    assert!(selected.iter().all(|id| doc.view(v).is_highlighted(*id)));
    it.pointer(&mut doc.target(v), &PointerInput { released: true, ..shift(f) });
    assert!(selected.iter().all(|id| it.selection.contains(id)));

    // Clicking empty space clears.
    let far = Point::mm(500.0, 500.0);
    press(&mut it, &mut doc.target(v), far);
    release(&mut it, &mut doc.target(v), far);
    assert!(it.selection.is_empty());
}

#[test]
fn box_select_leaves_out_reference_and_value() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    let r1 = symbol(&doc, "R1");
    let v = ViewId::Sheet(r1.sheet);
    let fields: Vec<ObjectId> = doc
        .project()
        .schematic
        .fields
        .iter()
        .filter(|f| f.symbol == r1.id)
        .map(|f| ObjectId::SymbolField(f.id))
        .collect();
    assert!(!fields.is_empty());
    let alt = |p| PointerInput { alt: true, ..input(p) };
    let alt_box = |it: &mut Interaction<ObjectId>, doc: &mut Document, a: Point, b: Point| {
        press(it, &mut doc.target(v), a);
        it.pointer(&mut doc.target(v), &PointerInput { down: true, ..alt(b) });
        it.pointer(&mut doc.target(v), &PointerInput { released: true, ..alt(b) });
    };

    // A box enclosing just one field selects nothing.
    let field = doc.view(v).index.bounds(fields[0]).unwrap();
    // From a corner of the box in empty space, to the opposite one.
    let (lo, hi) = (field.min - Point::mm(0.5, 0.5), field.max + Point::mm(0.5, 0.5));
    let corners = [
        (lo, hi),
        (hi, lo),
        (Point::new(lo.x, hi.y), Point::new(hi.x, lo.y)),
        (Point::new(hi.x, lo.y), Point::new(lo.x, hi.y)),
    ];
    let (a, b) = corners.into_iter().find(|&(a, _)| doc.target(v).hit(a, mm(0.3)).is_none()).unwrap();
    press(&mut it, &mut doc.target(v), a);
    drag(&mut it, &mut doc.target(v), b);
    release(&mut it, &mut doc.target(v), b);
    assert!(fields.iter().all(|f| !it.selection.contains(f)));
    // Touching may catch the symbol's body next to it, but never the field alone.
    alt_box(&mut it, &mut doc, a, b);
    assert!(fields.iter().all(|f| !it.selection.contains(f)));

    // A box that takes the symbol leaves its fields out too, enclosed or touched.
    let body = doc.view(v).index.bounds(ObjectId::Symbol(r1.id)).unwrap();
    let c = Point::new((body.min.x + body.max.x) / 2, (body.min.y + body.max.y) / 2);
    alt_box(&mut it, &mut doc, c + Point::mm(-0.2, 8.0), c + Point::mm(0.2, -8.0));
    assert!(it.selection.contains(&ObjectId::Symbol(r1.id)));
    assert!(fields.iter().all(|f| !it.selection.contains(f)));
    let around = Rect::from_points(body.min - Point::mm(20.0, 20.0), body.max + Point::mm(20.0, 20.0));
    let found = doc.view(v).select_rect(doc.project(), around, false);
    assert!(found.contains(&ObjectId::Symbol(r1.id)));
    assert!(!found.iter().any(|id| matches!(id, ObjectId::SymbolField(_))));

    // On the board, the same for a footprint's texts.
    let fp = doc.project().board.footprints.iter().next().unwrap().clone();
    let texts: Vec<ObjectId> = doc
        .project()
        .board
        .fields
        .iter()
        .filter(|f| f.footprint == fp.id && !f.hidden)
        .map(|f| ObjectId::FootprintField(f.id))
        .collect();
    assert!(!texts.is_empty());
    let board = doc.view(ViewId::Board);
    let text = board.index.bounds(texts[0]).unwrap();
    assert!(!board.select_rect(doc.project(), text, false).iter().any(|id| texts.contains(id)));
    let whole = texts
        .iter()
        .filter_map(|&t| board.index.bounds(t))
        .fold(board.index.bounds(ObjectId::Footprint(fp.id)).unwrap(), |a, b| a.union(b));
    let found = board.select_rect(doc.project(), whole, false);
    assert!(found.contains(&ObjectId::Footprint(fp.id)));
    assert!(!found.iter().any(|id| texts.contains(id)));
}

#[test]
fn zones_drag_by_their_outline_and_box_from_inside() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(0.5));
    let v = ViewId::Board;
    let zone = doc.project().board.zones.iter().next().expect("the demo has a zone").clone();
    let id = ObjectId::Zone(zone.id);
    let outline = |doc: &Document| doc.project().board.zones.get(zone.id).unwrap().outline.clone();
    // A point inside where nothing but the zone is (a 0.5 mm search grid).
    let b = doc.view(v).index.bounds(id).unwrap();
    let inside = (0..)
        .map(|i| Point::new(b.min.x + mm(0.5) * (i % 200), b.min.y + mm(0.5) * (i / 200)))
        .take(200 * 200)
        .find(|&p| doc.target(v).hit(p, mm(0.3)) == Some(id) && !doc.target(v).grips(id, p, mm(0.3)))
        .expect("an empty spot in the zone");
    let away = inside + Point::mm(1.0, 0.6);

    // From inside, a drag draws a box and leaves the zone alone, selected or not.
    for selected in [false, true] {
        it.set_selection(&mut doc.target(v), if selected { vec![id] } else { Vec::new() });
        press(&mut it, &mut doc.target(v), inside);
        drag(&mut it, &mut doc.target(v), away);
        assert!(it.box_rect().is_some(), "boxing (zone selected: {selected})");
        release(&mut it, &mut doc.target(v), away);
        assert_eq!(outline(&doc), zone.outline);
        assert!(!it.selection.contains(&id), "a box inside the zone doesn't take it");
    }

    // A click inside selects it.
    press(&mut it, &mut doc.target(v), inside);
    release(&mut it, &mut doc.target(v), inside);
    assert_eq!(it.selection, vec![id]);

    // By its outline, it drags.
    let (a, c) = (zone.outline[0], zone.outline[1]);
    let edge = Point::new((a.x + c.x) / 2, (a.y + c.y) / 2);
    assert!(doc.target(v).grips(id, edge, mm(0.3)));
    it.set_selection(&mut doc.target(v), Vec::new());
    press(&mut it, &mut doc.target(v), edge);
    drag(&mut it, &mut doc.target(v), edge + Point::mm(2.0, 0.0));
    release(&mut it, &mut doc.target(v), edge + Point::mm(2.0, 0.0));
    assert_eq!(outline(&doc)[0], zone.outline[0] + Point::mm(2.0, 0.0));
    doc.undo();
    assert_eq!(outline(&doc), zone.outline);

    // Selected with something else, it moves along from inside too.
    let via = doc.project().board.vias.iter().next().expect("the demo has a via").clone();
    it.set_selection(&mut doc.target(v), vec![id, ObjectId::Via(via.id)]);
    press(&mut it, &mut doc.target(v), inside);
    drag(&mut it, &mut doc.target(v), inside + Point::mm(1.0, 0.0));
    release(&mut it, &mut doc.target(v), inside + Point::mm(1.0, 0.0));
    assert_eq!(outline(&doc)[0], zone.outline[0] + Point::mm(1.0, 0.0));
    assert_eq!(doc.project().board.vias.get(via.id).unwrap().pos, via.pos + Point::mm(1.0, 0.0));
    doc.undo();

    // Touching (Alt) takes it where the box crosses its outline, not inside it.
    let t = doc.target(v);
    let small = Rect::from_points(inside, away);
    assert!(!t.in_rect(small, true).contains(&id));
    assert!(t.in_rect(Rect::around(edge, mm(0.2)), true).contains(&id));
}

/// A 20 mm zone (GND, filled all over: islands stay) with two tracks of no net in it, 4 mm
/// apart, each in its clearance gap.
fn zone_board() -> (Document, ObjectId, [ObjectId; 2]) {
    let mut doc = Document::new(Project::new("T"));
    let corners = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)].map(|(x, y)| Point::mm(x, y));
    let mut zone = Zone::new(LayerId::TOP_COPPER, "GND", corners.to_vec());
    zone.islands = IslandRemoval::Never;
    let track = |y: f64| Track::straight(LayerId::TOP_COPPER, Point::mm(5.0, y), Point::mm(15.0, y), mm(0.25));
    let tracks = [track(8.0), track(12.0)];
    let ids = (ObjectId::Zone(zone.id), [ObjectId::Track(tracks[0].id), ObjectId::Track(tracks[1].id)]);
    let objects = std::iter::once(Object::Zone(zone)).chain(tracks.map(Object::Track)).collect();
    doc.execute(Command::Insert { objects }).unwrap();
    doc.update_connectivity(false);
    (doc, ids.0, ids.1)
}

#[test]
fn zones_are_hit_on_their_copper_and_outline() {
    let (mut doc, zone, _) = zone_board();
    let v = ViewId::Board;
    let tol = mm(0.02);
    let hit = |doc: &mut Document, x: f64, y: f64| doc.target(v).hit(Point::mm(x, y), tol);
    assert_eq!(hit(&mut doc, 10.0, 10.0), Some(zone), "on its copper");
    assert_eq!(hit(&mut doc, 10.0, 0.0), Some(zone), "on its outline");
    // Beside the track: no copper there.
    let gap = 8.0 + 0.125 + doc.project().board.rules.clearance as f64 * 1e-6 / 2.0;
    assert_eq!(hit(&mut doc, 10.0, gap), None);
    assert_eq!(hit(&mut doc, 25.0, 10.0), None);
    // Not filled: by its outline only.
    let ObjectId::Zone(id) = zone else { unreachable!() };
    let manual = Zone { manual_fill: true, ..doc.project().board.zones.get(id).unwrap().clone() };
    doc.execute(Command::Update { objects: vec![Object::Zone(manual)] }).unwrap();
    doc.update_connectivity(false);
    assert_eq!(hit(&mut doc, 10.0, 10.0), None);
    assert_eq!(hit(&mut doc, 10.0, 0.0), Some(zone));
}

#[test]
fn a_zone_clicked_inside_does_not_join_other_objects() {
    let (mut doc, zone, tracks) = zone_board();
    let v = ViewId::Board;
    let mut it = Interaction::new(mm(0.5));
    let (inside, edge) = (Point::mm(10.0, 10.0), Point::mm(10.0, 0.0));
    let on = [Point::mm(10.0, 8.0), Point::mm(10.0, 12.0)];
    let t = &mut doc.target(v);
    let shift = |it: &mut Interaction<ObjectId>, t: &mut ProjectTarget, p: Point| {
        it.pointer(t, &PointerInput { pressed: true, down: true, shift: true, ..input(p) });
        it.pointer(t, &PointerInput { released: true, shift: true, ..input(p) });
    };
    // Clicked by accident, then parts added one by one: it makes way.
    click(&mut it, t, inside);
    assert_eq!(it.selection, vec![zone]);
    shift(&mut it, t, on[0]);
    assert_eq!(it.selection, vec![tracks[0]]);
    // In between, too; a double click neither.
    shift(&mut it, t, inside);
    assert_eq!(it.selection, vec![tracks[0]]);
    assert!(it.message.is_some());
    shift(&mut it, t, inside);
    it.double_click(t, true);
    assert_eq!(it.selection, vec![tracks[0]]);
    shift(&mut it, t, on[1]);
    assert_eq!(it.selection, tracks);
    // Or added with a box.
    click(&mut it, t, inside);
    assert_eq!(it.selection, vec![zone]);
    let box_ = |p: Point, pressed: bool, released: bool| PointerInput {
        pressed,
        down: !released,
        released,
        shift: true,
        ..input(p)
    };
    it.pointer(t, &box_(Point::mm(3.0, 6.0), true, false));
    it.pointer(t, &box_(Point::mm(17.0, 14.0), false, false));
    it.pointer(t, &box_(Point::mm(17.0, 14.0), false, true));
    let (mut got, mut want) = (it.selection.clone(), tracks.to_vec());
    got.sort();
    want.sort();
    assert_eq!(got, want);
    // By its outline it joins, before or after the others.
    shift(&mut it, t, edge);
    assert!(it.selection.contains(&zone) && it.selection.len() == 3);
    click(&mut it, t, edge);
    shift(&mut it, t, on[0]);
    assert_eq!(it.selection, vec![zone, tracks[0]]);
}

#[test]
fn unfilled_drawings_are_hit_on_their_line_only() {
    // A polygon board outline (as KiCad imports and the amplifier have) around everything
    // else, and an arc.
    let mut doc = Document::new(Project::new("T"));
    let v = ViewId::Board;
    let corners = vec![Point::mm(0.0, 0.0), Point::mm(50.0, 0.0), Point::mm(50.0, 40.0), Point::mm(0.0, 40.0)];
    let outline = BoardGraphic {
        id: Id::new(),
        layer: LayerId::OUTLINE,
        shape: Shape::Polygon { points: corners, width: mm(0.1), fill: false, dash: None },
    };
    let arc = BoardGraphic {
        id: Id::new(),
        layer: LayerId::OUTLINE,
        shape: Shape::Arc {
            center: Point::mm(25.0, 20.0),
            radius: mm(5.0),
            start: Angle::ZERO,
            sweep: 90.0,
            width: mm(0.1),
            dash: None,
        },
    };
    let (o, a) = (ObjectId::BoardGraphic(outline.id), ObjectId::BoardGraphic(arc.id));
    doc.execute(Command::Insert { objects: vec![Object::BoardGraphic(outline.clone()), Object::BoardGraphic(arc)] })
        .unwrap();
    let tol = mm(0.3);

    // Inside the outline, away from its line: nothing to grab, so a drag boxes.
    let inside = Point::mm(10.0, 10.0);
    assert_eq!(doc.target(v).hit(inside, tol), None);
    assert_eq!(doc.target(v).hit(Point::mm(50.1, 20.0), tol), Some(o));
    let mut it = Interaction::new(mm(0.5));
    press(&mut it, &mut doc.target(v), inside);
    drag(&mut it, &mut doc.target(v), inside + Point::mm(5.0, 5.0));
    assert!(it.box_rect().is_some());
    release(&mut it, &mut doc.target(v), inside + Point::mm(5.0, 5.0));
    assert_eq!(doc.project().board.graphics.get(outline.id).unwrap(), &outline);

    // The arc: on it, not on the rest of its circle.
    assert_eq!(doc.target(v).hit(Point::mm(25.0, 25.0), tol), Some(a), "at 90°");
    assert_eq!(doc.target(v).hit(Point::mm(25.0, 15.0), tol), None, "at 270°: off the arc");

    // A touching box takes them only where it meets their line.
    let t = doc.target(v);
    let small = Rect::from_points(Point::mm(5.0, 5.0), Point::mm(15.0, 15.0));
    assert!(t.in_rect(small, true).is_empty());
    assert_eq!(t.in_rect(Rect::from_points(Point::mm(45.0, 5.0), Point::mm(55.0, 10.0)), true), vec![o]);
    assert_eq!(t.in_rect(Rect::from_points(Point::mm(24.0, 24.0), Point::mm(26.0, 26.0)), true), vec![a]);
}

#[test]
fn locked_footprints_do_not_move_and_delete_explains() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(0.5));
    let fp = doc.project().board.footprints.iter().next().unwrap().clone();
    let mut locked = fp.clone();
    locked.locked = true;
    doc.execute(editor_core::Command::Update { objects: vec![Object::Footprint(locked)] }).unwrap();

    it.set_selection(&mut doc.target(ViewId::Board), vec![ObjectId::Footprint(fp.id)]);
    press(&mut it, &mut doc.target(ViewId::Board), fp.pos);
    drag(&mut it, &mut doc.target(ViewId::Board), fp.pos + Point::mm(5.0, 0.0));
    release(&mut it, &mut doc.target(ViewId::Board), fp.pos + Point::mm(5.0, 0.0));
    assert_eq!(doc.project().board.footprints.get(fp.id).unwrap().pos, fp.pos);
    assert!(it.message.is_some());

    it.set_selection(&mut doc.target(ViewId::Board), vec![ObjectId::Footprint(fp.id)]);
    it.key(&mut doc.target(ViewId::Board), KeyAction::Delete);
    assert!(doc.project().board.footprints.contains(fp.id));
    assert!(it.message.as_deref().unwrap().contains("schematic"));
}

#[test]
fn footprints_turn_by_eighths() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(0.5));
    let fp = doc.project().board.footprints.iter().next().unwrap().clone();
    let start = fp.rotation;
    it.set_selection(&mut doc.target(ViewId::Board), vec![ObjectId::Footprint(fp.id)]);
    it.key(&mut doc.target(ViewId::Board), KeyAction::Rotate45);
    let turned = doc.project().board.footprints.get(fp.id).unwrap().clone();
    assert_eq!(turned.rotation, start.rotated_by(Angle::deg(45.0)));
    assert_eq!(turned.pos, fp.pos, "a lone footprint turns about its origin");
    it.key(&mut doc.target(ViewId::Board), KeyAction::Rotate);
    let rot = doc.project().board.footprints.get(fp.id).unwrap().rotation;
    assert_eq!(rot, start.rotated_by(Angle::deg(135.0)));
}

#[test]
fn incremental_views_match_rebuild() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    it.key(&mut doc.target(doc.root()), KeyAction::SelectAll);
    it.key(&mut doc.target(doc.root()), KeyAction::Rotate);
    it.key(&mut doc.target(doc.root()), KeyAction::Mirror);
    it.set_selection(&mut doc.target(doc.root()), vec![]);
    let r1 = symbol(&doc, "R1");
    let v = ViewId::Sheet(r1.sheet);
    it.set_selection(&mut doc.target(v), vec![ObjectId::Symbol(r1.id)]);
    it.key(&mut doc.target(v), KeyAction::Delete);
    doc.undo();
    it.set_selection(&mut doc.target(v), vec![]);

    doc.update_connectivity(false);
    let views: Vec<ViewId> = doc.sheet_views().iter().map(|v| v.id).chain([ViewId::Board]).collect();
    for kind in views {
        let mut fresh = view::View::new(kind, doc.project());
        fresh.set_connectivity(doc.connectivity());
        fresh.set_copper(doc.project(), doc.copper());
        let live = doc.view(kind);
        assert_eq!(live.scene.instance_count(), fresh.scene.instance_count(), "{kind:?}");
        assert_eq!(live.index.len(), fresh.index.len(), "{kind:?}");
        assert_eq!(live.bounds(), fresh.bounds(), "{kind:?}");
    }
}

#[test]
fn hit_prefers_wires_over_symbol_bodies() {
    let mut doc = Document::new(demo_project());
    let w = doc.project().schematic.wires.iter().next().unwrap().clone();
    let mid = Point::new((w.a.x + w.b.x) / 2, (w.a.y + w.b.y) / 2);
    assert_eq!(doc.view(ViewId::Sheet(w.sheet)).hit(doc.project(), mid, mm(0.2)), Some(ObjectId::Wire(w.id)));
    // Other sheets don't have it.
    let others: Vec<ViewId> = doc.sheet_views().iter().map(|v| v.id).filter(|v| *v != ViewId::Sheet(w.sheet)).collect();
    for other in others {
        assert_ne!(doc.view(other).hit(doc.project(), mid, mm(0.2)), Some(ObjectId::Wire(w.id)));
    }
}

#[test]
fn save_and_reopen_document() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo");
    let mut doc = Document::new(demo_project());
    assert!(doc.save().is_err(), "no path yet");
    let mut it = Interaction::new(mm(1.27));
    it.key(&mut doc.target(doc.root()), KeyAction::SelectAll);
    it.key(&mut doc.target(doc.root()), KeyAction::Rotate);
    assert!(doc.is_modified());
    doc.save_as(&path).unwrap();
    assert!(!doc.is_modified());
    let reopened = Document::open(&path).unwrap();
    assert_eq!(reopened.project(), doc.project());
    let mut fresh = view::View::new(doc.root(), doc.project());
    fresh.set_connectivity(reopened.connectivity());
    assert_eq!(reopened.view(reopened.root()).scene.instance_count(), fresh.scene.instance_count());
}

/// Library edits redraw only the symbols and footprints drawn from them, and must leave
/// the views as a full rebuild would. Graphics don't change connectivity; pads do.
#[test]
fn library_edits_redraw_their_users() {
    let mut doc = Document::new(demo_project());
    doc.update_connectivity(false);
    let r1 = symbol(&doc, "R1");
    let project = doc.project();
    let c = project.schematic.components.get(r1.component).unwrap();
    let part = project.library.parts.get(c.part).unwrap();
    let mut sym = project.library.symbols.get(part.units[r1.unit as usize].symbol).unwrap().clone();
    let mut fp = project.library.footprint_of(c.part, c.variant).unwrap().clone();
    let fp_inst = project.board.footprints.iter().find(|f| f.component == r1.component).unwrap().id;
    let (c_part, c_variant) = (c.part, c.variant);

    let matches_rebuild = |doc: &mut Document, step: &str| {
        doc.update_connectivity(false);
        let views: Vec<ViewId> = doc.sheet_views().iter().map(|v| v.id).chain([ViewId::Board]).collect();
        for kind in views {
            let mut fresh = view::View::new(kind, doc.project());
            fresh.set_connectivity(doc.connectivity());
            fresh.set_copper(doc.project(), doc.copper());
            let live = doc.view(kind);
            assert_eq!(live.scene.instance_count(), fresh.scene.instance_count(), "{step} {kind:?}");
            assert_eq!(live.bounds(), fresh.bounds(), "{kind:?}");
            for id in [ObjectId::Symbol(r1.id), ObjectId::Footprint(fp_inst)] {
                assert_eq!(live.index.bounds(id), fresh.index.bounds(id), "{kind:?} {id:?}");
            }
        }
    };

    // A line in the symbol: every resistor grows, nets stay as they are.
    let before = doc.view(ViewId::Sheet(r1.sheet)).index.bounds(ObjectId::Symbol(r1.id)).unwrap();
    sym.graphics.insert(SymbolGraphic::new(Shape::line(Point::mm(0.0, 0.0), Point::mm(20.0, 0.0), mm(0.25))));
    doc.execute(Command::Update { objects: vec![Object::LibSymbol(sym)] }).unwrap();
    assert!(!doc.core.update_connectivity(false), "graphics don't change connectivity");
    assert_ne!(doc.view(ViewId::Sheet(r1.sheet)).index.bounds(ObjectId::Symbol(r1.id)).unwrap(), before);
    matches_rebuild(&mut doc, "symbol line");

    // Moved pads: the footprints change, and so does the copper.
    let ids: Vec<Id> = fp.pads.ids().collect();
    for id in ids {
        fp.pads.get_mut(id).unwrap().pos.x += mm(3.0);
    }
    doc.execute(Command::Update { objects: vec![Object::LibFootprint(fp)] }).unwrap();
    assert!(doc.update_connectivity(false), "pads change connectivity");
    matches_rebuild(&mut doc, "pads moved");

    doc.undo();
    doc.undo();
    matches_rebuild(&mut doc, "undone");

    // Symbols show pad names, so a footprint redraws its symbols too.
    let fp_id = doc.project().library.footprint_of(c_part, c_variant).unwrap().id;
    let users = doc.view(ViewId::Sheet(r1.sheet)).users_of(doc.project(), &[ObjectId::LibFootprint(fp_id)]);
    assert!(users.contains(&ObjectId::Symbol(r1.id)));
    assert!(
        doc.view(ViewId::Board)
            .users_of(doc.project(), &[ObjectId::LibFootprint(fp_id)])
            .contains(&ObjectId::Footprint(fp_inst))
    );
    let sym_id = doc.project().library.parts.get(c_part).unwrap().units[0].symbol;
    assert!(doc.view(ViewId::Board).users_of(doc.project(), &[ObjectId::LibSymbol(sym_id)]).is_empty());
}

/// While dragging, slow library redraws wait for the drag to end.
#[test]
fn slow_library_redraws_wait_for_the_drag() {
    let mut doc = Document::new(demo_project());
    doc.core.slow = std::time::Duration::ZERO;
    let r1 = symbol(&doc, "R1");
    let c = doc.project().schematic.components.get(r1.component).unwrap();
    let part = doc.project().library.parts.get(c.part).unwrap();
    let mut sym = doc.project().library.symbols.get(part.units[r1.unit as usize].symbol).unwrap().clone();
    let bounds = |doc: &Document| doc.view(ViewId::Sheet(r1.sheet)).index.bounds(ObjectId::Symbol(r1.id)).unwrap();
    let mut grow = |doc: &mut Document, x: f64| {
        sym.graphics.insert(SymbolGraphic::new(Shape::line(Point::ZERO, Point::mm(x, 0.0), mm(0.25))));
        doc.execute_grouped(Command::Update { objects: vec![Object::LibSymbol(sym.clone())] }, Some(1)).unwrap();
    };

    doc.update_connectivity(true);
    let before = bounds(&doc);
    grow(&mut doc, 20.0);
    let first = bounds(&doc);
    assert_ne!(first, before, "the first step is drawn (and timed)");
    grow(&mut doc, 40.0);
    assert!(!doc.core.update_connectivity(true), "still dragging");
    assert_eq!(bounds(&doc), first, "waits for the drag");
    assert!(doc.update_connectivity(false));
    assert_ne!(bounds(&doc), first, "caught up");
    let fresh = view::View::new(ViewId::Sheet(r1.sheet), doc.project());
    assert_eq!(fresh.index.bounds(ObjectId::Symbol(r1.id)), Some(bounds(&doc)));
}

/// Pointer input with a screen position, at 10 points per mm.
fn on_screen(world: Point, screen: [f64; 2]) -> PointerInput {
    PointerInput { screen: Some(screen), nm_per_point: 100_000.0, ..input(world) }
}

#[test]
fn a_click_never_moves_when_the_view_shifts() {
    let mut doc = Document::new(demo_project());
    let mut it = Interaction::new(mm(1.27));
    let r1 = symbol(&doc, "R1");
    let v = ViewId::Sheet(r1.sheet);
    let at = [500.0, 300.0];

    // Pressed, then the canvas shifts 6 mm (a panel got wider) under the still pointer.
    it.pointer(&mut doc.target(v), &PointerInput { pressed: true, down: true, ..on_screen(r1.pos, at) });
    let shifted = r1.pos + Point::mm(6.0, 0.0);
    it.pointer(&mut doc.target(v), &PointerInput { down: true, ..on_screen(shifted, at) });
    assert!(!it.is_dragging(), "the hand didn't move");
    it.pointer(&mut doc.target(v), &PointerInput { released: true, ..on_screen(shifted, at) });
    assert_eq!(symbol(&doc, "R1").pos, r1.pos);
    assert!(!doc.is_modified());
    assert_eq!(it.selection, vec![ObjectId::Symbol(r1.id)]);

    // A real drag after such a shift moves by the hand's motion only (5.08 mm right).
    it.pointer(&mut doc.target(v), &PointerInput { pressed: true, down: true, ..on_screen(r1.pos, at) });
    it.pointer(&mut doc.target(v), &PointerInput { down: true, ..on_screen(shifted, at) });
    let hand = [at[0] + 50.8, at[1]];
    let pointer = shifted + Point::mm(5.08, 0.0);
    it.pointer(&mut doc.target(v), &PointerInput { down: true, ..on_screen(pointer, hand) });
    assert!(it.is_dragging());
    it.pointer(&mut doc.target(v), &PointerInput { released: true, ..on_screen(pointer, hand) });
    assert_eq!(symbol(&doc, "R1").pos, r1.pos + Point::mm(5.08, 0.0));
}

/// A wall along y = 0 and a dog-leg whose middle segment, along y = 3, is dragged.
fn shove_board(locked: bool) -> (Document, Vec<Track>, Id) {
    let mut doc = Document::new(Project::new("T"));
    let mut wall = Track::straight(LayerId::TOP_COPPER, Point::mm(0.0, 0.0), Point::mm(20.0, 0.0), mm(0.25));
    wall.locked = locked;
    let corners = [(0.0, 7.0), (4.0, 3.0), (16.0, 3.0), (20.0, 7.0)].map(|(x, y)| Point::mm(x, y));
    let leg: Vec<Track> =
        corners.windows(2).map(|w| Track::straight(LayerId::TOP_COPPER, w[0], w[1], mm(0.25))).collect();
    let middle = leg[1].id;
    let objects = std::iter::once(&wall).chain(&leg).cloned().map(Object::Track).collect();
    doc.execute(Command::Insert { objects }).unwrap();
    doc.parts().1.drag_shove = true;
    let before = doc.project().board.tracks.iter().cloned().collect();
    (doc, before, middle)
}

fn copper_clashes(doc: &mut Document) -> Vec<String> {
    doc.run_drc()
        .violations
        .iter()
        .filter(|v| matches!(v.kind, ViolationKind::Clearance | ViolationKind::Short))
        .map(|v| v.message.clone())
        .collect()
}

#[test]
fn dragging_a_segment_shoves_and_is_one_undo_step() {
    let (mut doc, before, middle) = shove_board(false);
    let mut it = Interaction::new(mm(0.5));
    let t = &mut doc.target(ViewId::Board);
    press(&mut it, t, Point::mm(10.0, 3.0));
    for y in [2.5, 1.5, 0.0, 1.0, 0.0] {
        drag(&mut it, t, Point::mm(10.0, y));
    }
    release(&mut it, t, Point::mm(10.0, 0.0));
    assert_eq!(doc.project().board.tracks.get(middle).unwrap().a.y, 0);
    let wall = before[0].id;
    assert_ne!(doc.project().board.tracks.get(wall), Some(&before[0]), "the wall goes round");
    assert!(copper_clashes(&mut doc).is_empty());
    doc.undo();
    assert_eq!(doc.project().board.tracks.iter().cloned().collect::<Vec<_>>(), before);
}

#[test]
fn a_shove_that_cannot_push_stops_the_drag() {
    let (mut doc, _, middle) = shove_board(true);
    let mut it = Interaction::new(mm(0.5));
    let t = &mut doc.target(ViewId::Board);
    press(&mut it, t, Point::mm(10.0, 3.0));
    for y in [2.5, 2.0, 1.5, 1.0, 0.5, 0.0] {
        drag(&mut it, t, Point::mm(10.0, y));
    }
    release(&mut it, t, Point::mm(10.0, 0.0));
    let y = doc.project().board.tracks.get(middle).unwrap().a.y;
    assert_eq!(y, mm(0.5), "stopped at the last step that worked");
    assert!(it.message.as_deref().unwrap_or("").contains("push"), "{:?}", it.message);
    assert!(copper_clashes(&mut doc).is_empty());
}

/// Two crossing tracks (top and bottom) with a via where they cross (which splits
/// them: five objects meet there).
fn crossing_board() -> (Document, ObjectId) {
    let mut doc = Document::new(Project::new("T"));
    let top = Track::straight(LayerId::TOP_COPPER, Point::mm(-5.0, 0.0), Point::mm(5.0, 0.0), mm(0.25));
    let bottom = Track::straight(LayerId::BOTTOM_COPPER, Point::mm(0.0, -5.0), Point::mm(0.0, 5.0), mm(0.25));
    let via = Via {
        id: Id::new(),
        pos: Point::ZERO,
        diameter: mm(0.6),
        drill: mm(0.3),
        from: LayerId::TOP_COPPER,
        to: LayerId::BOTTOM_COPPER,
        locked: false,
    };
    let id = ObjectId::Via(via.id);
    doc.execute(Command::Insert { objects: vec![Object::Track(top), Object::Track(bottom), Object::Via(via)] })
        .unwrap();
    (doc, id)
}

fn click(it: &mut Interaction<ObjectId>, t: &mut ProjectTarget, p: Point) {
    press(it, t, p);
    release(it, t, p);
}

#[test]
fn clicking_again_cycles_through_what_lies_under_the_pointer() {
    let (mut doc, via) = crossing_board();
    let v = ViewId::Board;
    let mut it = Interaction::new(mm(0.1));
    let at = Point::mm(0.05, 0.05);
    let under = doc.target(v).hits(at, mm(0.3));
    assert_eq!(under.len(), 5, "{under:?}");
    assert_eq!(under[0], via, "the via is on top of the tracks");

    // Each click there selects the next one, round and round.
    let mut seen = Vec::new();
    for _ in 0..6 {
        click(&mut it, &mut doc.target(v), at);
        assert_eq!(it.selection.len(), 1);
        seen.push(it.selection[0]);
    }
    assert_eq!(seen[..5], under[..]);
    assert_eq!(seen[5], under[0]);
    // The pointer is on the picked one: hovering there shows it, a drag moves it.
    click(&mut it, &mut doc.target(v), at);
    assert_eq!(it.selection, vec![under[1]]);
    it.pointer(&mut doc.target(v), &input(at));
    assert_eq!(it.hover, Some(under[1]));
    press(&mut it, &mut doc.target(v), at);
    drag(&mut it, &mut doc.target(v), at + Point::mm(1.0, 1.0));
    drag(&mut it, &mut doc.target(v), at + Point::mm(2.0, 2.0));
    release(&mut it, &mut doc.target(v), at + Point::mm(2.0, 2.0));
    assert_eq!(it.selection, vec![under[1]]);
    assert_eq!(doc.editor().history().undo_label(), Some("Move 1 object(s)"));
    doc.undo();

    // A click elsewhere starts over with the topmost one.
    click(&mut it, &mut doc.target(v), Point::mm(3.0, 0.0));
    click(&mut it, &mut doc.target(v), at);
    assert_eq!(it.selection, vec![under[0]]);
    // Shift adds rather than cycling.
    it.pointer(&mut doc.target(v), &PointerInput { pressed: true, down: true, shift: true, ..input(at) });
    it.pointer(&mut doc.target(v), &PointerInput { released: true, shift: true, ..input(at) });
    assert_eq!(it.selection, vec![under[0]]);
}

#[test]
fn a_double_click_acts_on_what_its_first_click_hit() {
    let (mut doc, _) = crossing_board();
    let v = ViewId::Board;
    let mut it = Interaction::new(mm(0.1));
    let at = Point::mm(0.05, 0.05);
    let under = doc.target(v).hits(at, mm(0.3));
    click(&mut it, &mut doc.target(v), at);
    // Its second click cycles on, but the double click takes the first click's pick.
    click(&mut it, &mut doc.target(v), at);
    assert_eq!(it.clicked_on(2), Some(under[0]));
    it.double_click(&mut doc.target(v), false);
    assert_eq!(it.selection, vec![under[0]]);
}

#[test]
fn a_dragged_track_snaps_to_where_the_section_next_to_it_is_gone() {
    // Horizontal, diagonal (dragged), a vertical one off the grid (by an odd nanometre,
    // too), diagonal.
    let end = Point::mm(14.0, 5.1) + Point::new(0, 1);
    let points = [Point::mm(0.0, 0.0), Point::mm(10.0, 0.0), Point::mm(14.0, 4.0), end, end + Point::mm(10.0, 10.0)];
    let tracks: Vec<Track> =
        points.windows(2).map(|w| Track::straight(LayerId::TOP_COPPER, w[0], w[1], mm(0.25))).collect();
    let dragged = |by: f64, keys: SnapKeys| {
        let mut doc = Document::new(Project::new("t"));
        doc.execute(Command::Insert { objects: tracks.iter().cloned().map(Object::Track).collect() }).unwrap();
        let mut it = Interaction::new(mm(0.5));
        it.keys = keys;
        let from = Point::mm(12.0, 2.0);
        press(&mut it, &mut doc.target(ViewId::Board), from);
        drag(&mut it, &mut doc.target(ViewId::Board), from + Point::mm(-3.0, 3.0));
        drag(&mut it, &mut doc.target(ViewId::Board), from + Point::mm(-by, by));
        release(&mut it, &mut doc.target(ViewId::Board), from + Point::mm(-by, by));
        let board = &doc.project().board;
        let t = board.tracks.get(tracks[1].id).unwrap();
        (board.tracks.len(), t.a, t.b)
    };
    let none = SnapKeys::default();
    // On the grid 0.1 mm would be left of it; at 0.55 it's gone, the diagonals are one.
    let gone = (2, Point::mm(8.9, 0.0) - Point::new(1, 0), points[4]);
    for by in [0.3, 0.5, 0.6] {
        assert_eq!(dragged(by, none), gone, "{by}");
    }
    // The start and the next grid step stay in reach.
    assert_eq!(dragged(0.1, none), (4, points[1], points[2]));
    assert_eq!(dragged(1.0, none).1, Point::mm(8.0, 0.0));
    // Alt: the grid only. Ctrl: where the pointer is.
    let alt = SnapKeys { grid_only: true, ..none };
    assert_eq!(dragged(0.5, alt), (4, Point::mm(9.0, 0.0), Point::mm(14.0, 5.0)));
    assert_eq!(dragged(0.52, SnapKeys { free: true, ..none }).0, 4);
}

/// Nested Zs (diagonal, horizontal, diagonal) 0.5 mm apart, 0.25 mm wide: the outermost
/// one's horizontal section, along y = 10, is dragged by `by` and let go.
fn drag_over_nested(by: &[Point], keys: SnapKeys, more: Vec<Object>) -> (Document, Track, Option<String>) {
    let mut doc = Document::new(Project::new("T"));
    let z = |x: f64, y: f64, w: f64| {
        let points = [(x - 8.0, y + 8.0), (x, y), (x + w, y), (x + w + 20.0, y - 20.0)].map(|(x, y)| Point::mm(x, y));
        points.windows(2).map(|w| Track::straight(LayerId::TOP_COPPER, w[0], w[1], mm(0.25))).collect::<Vec<_>>()
    };
    let outer = z(0.0, 10.0, 9.0);
    let id = outer[1].id;
    // The first one 3 mm below it, its diagonals off to the lower left.
    let inner = [z(2.0, 7.0, 6.0), z(1.5, 6.5, 6.0), z(1.0, 6.0, 6.0)].concat();
    doc.execute(Command::Insert { objects: [outer, inner].concat().into_iter().map(Object::Track).collect() }).unwrap();
    doc.execute(Command::Insert { objects: more }).unwrap();
    let before = doc.project().clone();
    let mut it = Interaction::new(mm(0.5));
    it.keys = keys;
    let from = Point::mm(4.0, 10.0);
    let t = &mut doc.target(ViewId::Board);
    press(&mut it, t, from);
    for &d in by {
        drag(&mut it, t, from + d);
    }
    let last = from + *by.last().unwrap();
    release(&mut it, t, last);
    let track = doc.project().board.tracks.get(id).unwrap().clone();
    if track.a.y != mm(10.0) {
        doc.undo();
        assert_eq!(doc.project().board, before.board, "one undo step");
        doc.redo();
    }
    (doc, track, it.message)
}

#[test]
fn a_dragged_track_stops_at_the_clearance_to_its_neighbours() {
    let none = SnapKeys::default();
    let clearance = Project::new("T").board.rules.clearance;
    let closest = mm(7.0) + mm(0.25) + clearance;
    let down = |y: f64| Point::mm(0.0, -y);
    // Onto the first neighbour, between two, past all of them: beside the first one.
    for y in [2.9, 3.0, 3.3, 3.5, 4.0, 6.0, 12.0] {
        let (mut doc, t, message) = drag_over_nested(&[down(1.0), down(y)], none, Vec::new());
        assert_eq!((t.a.y, t.b.y), (closest, closest), "{y}");
        assert_eq!(message, None);
        assert!(copper_clashes(&mut doc).is_empty(), "{y}");
    }
    // Where there's room: the grid, also after having been stopped.
    for by in [&[down(2.0)][..], &[down(8.0), down(2.1)]] {
        assert_eq!(drag_over_nested(by, none, Vec::new()).1.a.y, mm(8.0));
    }
    assert_eq!(drag_over_nested(&[down(8.0), down(0.0)], none, Vec::new()).1.a.y, mm(10.0));
    // Alt (on the grid) and Ctrl drag across them.
    let alt = SnapKeys { grid_only: true, ..none };
    assert_eq!(drag_over_nested(&[down(4.1)], alt, Vec::new()).1.a.y, mm(6.0));
    let ctrl = SnapKeys { free: true, ..none };
    assert_eq!(drag_over_nested(&[down(4.1)], ctrl, Vec::new()).1.a.y, mm(5.9));
}

#[test]
fn pressing_alt_drags_on_with_the_pointer_still() {
    let (mut doc, before, middle) = shove_board(false);
    doc.parts().1.drag_shove = false;
    let mut it = Interaction::new(mm(0.5));
    let t = &mut doc.target(ViewId::Board);
    press(&mut it, t, Point::mm(10.0, 3.0));
    let y = |t: &ProjectTarget| t.core.project().board.tracks.get(middle).unwrap().a.y;
    let at = Point::mm(10.0, 0.0);
    drag(&mut it, t, at); // starts the drag
    drag(&mut it, t, at);
    let stopped = y(t);
    assert!(stopped > mm(0.25));
    it.keys.grid_only = true;
    drag(&mut it, t, at);
    assert_eq!(y(t), 0);
    it.keys.grid_only = false;
    drag(&mut it, t, at);
    assert_eq!(y(t), stopped);
    it.key(t, KeyAction::Escape);
    assert_eq!(doc.project().board.tracks.iter().cloned().collect::<Vec<_>>(), before);
}

#[test]
fn a_dragged_track_goes_past_what_it_can_get_round() {
    let none = SnapKeys::default();
    let clearance = Project::new("T").board.rules.clearance;
    let via = Via {
        id: Id::new(),
        pos: Point::mm(4.0, 12.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        from: LayerId::TOP_COPPER,
        to: LayerId::BOTTOM_COPPER,
        locked: false,
    };
    let up = |y: f64| drag_over_nested(&[Point::mm(0.0, y)], none, vec![Object::Via(via.clone())]).1.a.y;
    let room = mm(0.3) + mm(0.125) + clearance;
    assert_eq!(up(1.0), mm(11.0));
    assert_eq!(up(2.0), mm(12.0) - room, "beside it");
    assert_eq!(up(3.0), mm(13.0), "on the other side there's room again");
}

#[test]
fn a_track_too_close_already_can_be_dragged_away() {
    let mut doc = Document::new(Project::new("T"));
    let track = |y: f64| Track::straight(LayerId::TOP_COPPER, Point::mm(0.0, y), Point::mm(10.0, y), mm(0.25));
    let (wall, other) = (track(0.0), track(0.3));
    let id = other.id;
    doc.execute(Command::Insert { objects: vec![Object::Track(wall), Object::Track(other)] }).unwrap();
    let mut to = |y: f64| {
        let mut it = Interaction::new(mm(0.1));
        let t = &mut doc.target(ViewId::Board);
        press(&mut it, t, Point::mm(5.0, 0.4));
        drag(&mut it, t, Point::mm(5.0, 3.0)); // starts the drag
        drag(&mut it, t, Point::mm(5.0, 0.4 + y));
        let at = t.core.project().board.tracks.get(id).unwrap().a.y;
        it.key(t, KeyAction::Escape);
        at
    };
    assert_eq!(to(0.1), mm(0.4), "further away, if still too close");
    assert_eq!(to(-0.1), mm(0.3), "no closer");
}

#[test]
fn dragging_again_at_the_clearance_gets_no_closer() {
    let (mut doc, _, middle) = shove_board(false);
    doc.parts().1.drag_shove = false;
    let mut from = mm(3.0);
    for _ in 0..3 {
        let mut it = Interaction::new(mm(0.5));
        let t = &mut doc.target(ViewId::Board);
        press(&mut it, t, Point::new(mm(10.0), from));
        drag(&mut it, t, Point::mm(10.0, -2.0));
        release(&mut it, t, Point::mm(10.0, -2.0));
        from = doc.project().board.tracks.get(middle).unwrap().a.y;
        assert_eq!(from, mm(0.25) + doc.project().board.rules.clearance);
        assert!(copper_clashes(&mut doc).is_empty());
    }
}
