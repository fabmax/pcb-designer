//! Reference and value texts of placed footprints: created with the footprint, selected
//! and dragged on their own, carried along by the footprint.

use editor_core::Command;
use model::*;
use view::demo::demo_project;
use view::{Document, Interaction, KeyAction, PointerInput, ViewId};

fn input(p: Point) -> PointerInput {
    PointerInput { world: Some(p), tolerance: mm(0.1), drag_threshold: mm(0.2), ..Default::default() }
}

/// R1's reference text and where it is on the board.
fn r1_reference(doc: &Document) -> (Id, Point) {
    let p = doc.project();
    let r1 = p.schematic.component_by_refdes("R1").unwrap().id;
    let fp = p.board.footprint_of(r1).unwrap();
    let field =
        p.board.fields.iter().find(|f| f.footprint == fp.id && f.text.text == "${REF}" && !f.back).expect("reference");
    (field.id, fp.transform().point(field.text.pos))
}

fn click(it: &mut Interaction<ObjectId>, doc: &mut Document, at: Point) {
    let mut t = doc.target(ViewId::Board);
    it.pointer(&mut t, &PointerInput { pressed: true, down: true, ..input(at) });
    it.pointer(&mut t, &PointerInput { released: true, ..input(at) });
}

/// Drag from `at` by `by`; `shift` held.
fn drag(it: &mut Interaction<ObjectId>, doc: &mut Document, at: Point, by: Point, shift: bool) {
    let mut t = doc.target(ViewId::Board);
    it.pointer(&mut t, &PointerInput { pressed: true, down: true, shift, ..input(at) });
    it.pointer(&mut t, &PointerInput { down: true, shift, ..input(at + by) });
    it.pointer(&mut t, &PointerInput { released: true, shift, ..input(at + by) });
}

/// A drag on a text that isn't selected moves its footprint, and what is selected with it.
#[test]
fn dragging_an_unselected_text_moves_its_footprint() {
    let mut doc = Document::new(demo_project());
    let (field, at) = r1_reference(&doc);
    let text = doc.project().board.fields.get(field).unwrap().clone();
    let fp = ObjectId::Footprint(text.footprint);
    let pos = |doc: &Document, id| match doc.project().get(id) {
        Some(Object::Footprint(f)) => f.pos,
        _ => panic!(),
    };
    let before = pos(&doc, fp);
    let by = Point::mm(3.0, 2.0);
    let near = |a: Point, b: Point| (a - b).x.abs() <= mm(0.1) && (a - b).y.abs() <= mm(0.1);

    let mut it = Interaction::new(mm(0.1));
    drag(&mut it, &mut doc, at, by, false);
    assert_eq!(it.selection, [fp]);
    assert!(near(pos(&doc, fp), before + by));
    assert_eq!(doc.project().board.fields.get(field), Some(&text), "goes along, where it is on the footprint");
    doc.undo();
    assert_eq!(pos(&doc, fp), before, "one undo step");

    // The footprint is selected with another one: both move.
    let other = doc.project().board.footprints.ids().map(ObjectId::Footprint).find(|&f| f != fp).unwrap();
    let other_before = pos(&doc, other);
    it.selection = vec![other, fp];
    drag(&mut it, &mut doc, at, by, false);
    assert_eq!(it.selection, [other, fp]);
    assert!(near(pos(&doc, fp), before + by) && near(pos(&doc, other), other_before + by));
    doc.undo();
    // With Shift it joins the selection; without, it replaces it.
    it.selection = vec![other];
    drag(&mut it, &mut doc, at, by, true);
    assert_eq!(it.selection, [other, fp]);
    doc.undo();
    it.selection = vec![other];
    drag(&mut it, &mut doc, at, by, false);
    assert_eq!(it.selection, [fp]);
    assert_eq!(pos(&doc, other), other_before);
    doc.undo();

    // A locked footprint stays, and so does its text.
    let Some(Object::Footprint(mut f)) = doc.project().get(fp) else { panic!() };
    f.locked = true;
    doc.execute(Command::Update { objects: vec![Object::Footprint(f)] }).unwrap();
    drag(&mut it, &mut doc, at, by, false);
    assert_eq!((pos(&doc, fp), doc.project().board.fields.get(field)), (before, Some(&text)));
}

#[test]
fn texts_are_hit_where_their_letters_are() {
    let doc = Document::new(demo_project());
    let (field, _) = r1_reference(&doc);
    let id = ObjectId::FootprintField(field);
    let view = doc.view(ViewId::Board);
    let b = view.index.bounds(id).unwrap();
    // "R1" upright: as high as its capitals, no room for descenders.
    let size = doc.project().board.fields.get(field).unwrap().text.size;
    let height = if b.width() > b.height() { b.height() } else { b.width() };
    assert!((height - size).abs() < size / 20, "{height} for capitals of {size}");
    assert_eq!(view.hit(doc.project(), b.center(), 0), Some(id));
}

/// Beside its letters, on the part: the part, though the text is within reach.
#[test]
fn a_part_beats_a_text_that_is_only_near() {
    let mut doc = Document::new(demo_project());
    let (field, _) = r1_reference(&doc);
    let Some(Object::FootprintField(mut f)) = doc.project().get(ObjectId::FootprintField(field)) else { panic!() };
    // Into the middle of its footprint, small enough to leave some of it free.
    (f.text.pos, f.text.size) = (Point::ZERO, mm(0.2));
    let fp = ObjectId::Footprint(f.footprint);
    doc.execute(Command::Update { objects: vec![Object::FootprintField(f)] }).unwrap();
    let view = doc.view(ViewId::Board);
    let b = view.index.bounds(ObjectId::FootprintField(field)).unwrap();
    let hits = |p| view.hits(doc.project(), p, mm(0.1));
    assert_eq!(hits(b.center())[0], ObjectId::FootprintField(field));
    let beside = hits(Point::new(b.center().x, b.max.y + mm(0.05)));
    let place = |id| beside.iter().position(|&x| x == id).expect("both are in reach");
    assert!(place(fp) < place(ObjectId::FootprintField(field)), "{beside:?}");
}

#[test]
fn every_placed_footprint_has_its_texts() {
    let doc = Document::new(demo_project());
    let p = doc.project();
    for f in p.board.footprints.iter() {
        let def = editor_core::query::footprint_of_instance(p, f).unwrap();
        let templates = def.texts.iter().filter(|t| t.is_field()).count();
        assert!(templates > 0);
        assert_eq!(p.board.fields.iter().filter(|x| x.footprint == f.id).count(), templates);
    }
    assert_eq!(p.validate(), Vec::<String>::new());
}

#[test]
fn drag_a_reference_then_move_its_footprint() {
    let mut doc = Document::new(demo_project());
    let v = ViewId::Board;
    let (field, at) = r1_reference(&doc);
    assert_eq!(doc.view(v).hit(doc.project(), at, mm(0.1)), Some(ObjectId::FootprintField(field)), "text wins");

    // Click it, then drag it 2 mm to the right: only the text moves.
    let mut it = Interaction::new(mm(0.1));
    click(&mut it, &mut doc, at);
    assert_eq!(it.selection, [ObjectId::FootprintField(field)]);
    let fp_before = doc.project().board.fields.get(field).unwrap().footprint;
    let fp_pos = doc.project().board.footprints.get(fp_before).unwrap().pos;
    let to = at + Point::mm(2.0, 0.0);
    it.pointer(&mut doc.target(v), &PointerInput { pressed: true, down: true, ..input(at) });
    it.pointer(&mut doc.target(v), &PointerInput { down: true, ..input(to) });
    it.pointer(&mut doc.target(v), &PointerInput { released: true, ..input(to) });
    assert_eq!(it.selection, [ObjectId::FootprintField(field)]);
    // It snaps to the grid.
    let moved = r1_reference(&doc).1;
    assert!((moved - to).x.abs() <= mm(0.1) && (moved - to).y.abs() <= mm(0.1), "{moved:?}");
    let to = moved;
    assert_eq!(doc.project().board.footprints.get(fp_before).unwrap().pos, fp_pos);

    // R turns it in place; Delete leaves it (texts are hidden, not deleted).
    it.key(&mut doc.target(v), KeyAction::Rotate);
    assert_eq!(doc.project().board.fields.get(field).unwrap().text.rotation.degrees().rem_euclid(360.0), 90.0);
    assert_eq!(r1_reference(&doc).1, to, "turned in place");
    it.key(&mut doc.target(v), KeyAction::Delete);
    assert!(doc.project().board.fields.contains(field));

    // Moving and rotating the footprint carries the text along.
    let delta = Point::mm(5.0, 3.0);
    doc.execute(Command::Move { ids: vec![ObjectId::Footprint(fp_before)], delta, keep_connected: false }).unwrap();
    assert_eq!(r1_reference(&doc).1, to + delta);
    let center = doc.project().board.footprints.get(fp_before).unwrap().pos;
    doc.execute(Command::Rotate {
        ids: vec![ObjectId::Footprint(fp_before), ObjectId::FootprintField(field)],
        center,
        angle: Angle::DEG90,
        keep_connected: false,
    })
    .unwrap();
    let expected = Transform::new(Point::ZERO, Angle::DEG90, false).point(to + delta - center) + center;
    let got = r1_reference(&doc).1;
    assert!((got.x - expected.x).abs() <= 1 && (got.y - expected.y).abs() <= 1, "{got:?} vs {expected:?}");
    // Flipping the footprint takes the text to the bottom silkscreen.
    doc.execute(Command::FlipSide {
        ids: vec![ObjectId::Footprint(fp_before), ObjectId::FootprintField(field)],
        axis_x: center.x,
        keep_connected: false,
    })
    .unwrap();
    let p = doc.project();
    let fp = p.board.footprints.get(fp_before).unwrap();
    assert_eq!(p.board.fields.get(field).unwrap().board_layer(fp.side), LayerId::BOTTOM_SILK);
}

#[test]
fn board_parts_are_deleted_with_their_texts() {
    let mut doc = Document::new(demo_project());
    doc.execute(Command::import_parts(&builtin::builtin_library(), &[builtin::PART_MOUNTING_HOLE]).unwrap()).unwrap();
    let changes = doc
        .execute(Command::PlaceBoardPart {
            part: builtin::PART_MOUNTING_HOLE,
            variant: None,
            pos: Point::mm(3.0, 3.0),
            rotation: Angle::ZERO,
            side: Side::Top,
            refdes: None,
            value: None,
        })
        .unwrap();
    let f = changes.ids().find_map(|id| if let ObjectId::Footprint(f) = id { Some(f) } else { None }).unwrap();
    assert!(doc.project().board.fields.iter().any(|x| x.footprint == f));
    let v = ViewId::Board;
    let mut it = Interaction::new(mm(0.1));
    it.selection = vec![ObjectId::Footprint(f)];
    it.key(&mut doc.target(v), KeyAction::Delete);
    let p = doc.project();
    assert!(!p.board.footprints.contains(f), "the Delete key removes board parts");
    assert!(!p.board.fields.iter().any(|x| x.footprint == f));
    assert_eq!(p.validate(), Vec::<String>::new());
}

/// One function says how a field is on the board: the painter, Gerber and the design
/// rule check all ask it.
#[test]
fn a_placed_field_reads_its_component_and_follows_its_footprint() {
    let mut doc = Document::new(demo_project());
    let (id, at) = r1_reference(&doc);
    let p = doc.project();
    let field = p.board.fields.get(id).unwrap();
    let placed = p.placed_field(field).unwrap();
    assert_eq!((placed.text.text.as_str(), placed.text.pos), ("R1", at));
    assert_eq!(placed.layer, LayerId::TOP_SILK);
    assert_eq!(p.placed_fields().count(), p.board.fields.iter().filter(|f| !f.hidden).count());
    // Readable however the footprint is turned.
    let fp = p.board.footprints.get(field.footprint).unwrap().id;
    let turn =
        Command::Rotate { ids: vec![ObjectId::Footprint(fp)], center: at, angle: Angle::DEG180, keep_connected: false };
    doc.execute(turn).unwrap();
    let p = doc.project();
    let placed = p.placed_field(p.board.fields.get(id).unwrap()).unwrap();
    assert_eq!(placed.text.rotation, field_rotation(&doc, id).rotated_by(Angle::DEG180), "kept upright");
    // On the bottom with its footprint.
    doc.execute(Command::FlipSide { ids: vec![ObjectId::Footprint(fp)], axis_x: at.x, keep_connected: false }).unwrap();
    let p = doc.project();
    assert_eq!(p.placed_field(p.board.fields.get(id).unwrap()).unwrap().layer, LayerId::BOTTOM_SILK);
    // Hidden: not on the board at all.
    let mut hidden = p.board.fields.get(id).unwrap().clone();
    hidden.hidden = true;
    doc.execute(Command::Update { objects: vec![Object::FootprintField(hidden)] }).unwrap();
    let p = doc.project();
    assert!(p.placed_field(p.board.fields.get(id).unwrap()).is_none());
    assert_eq!(fill_fields("${REF} = ${VALUE}", "R1", "330"), "R1 = 330");
}

/// The rotation the field would have without being kept readable.
fn field_rotation(doc: &Document, id: Id) -> Angle {
    let p = doc.project();
    let field = p.board.fields.get(id).unwrap();
    let fp = p.board.footprints.get(field.footprint).unwrap();
    field.text.transformed(&fp.transform()).rotation
}
