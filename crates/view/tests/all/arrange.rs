//! Arranging selected parts in rows and columns.

use editor_core::Command;
use model::*;
use view::Document;
use view::arrange::{self, Arrange, applies, arrange, refused};
use view::demo::Example;

fn amp() -> Document {
    Document::new(Example::Amp.project())
}

fn component(doc: &Document, refdes: &str) -> Id {
    doc.project().schematic.component_by_refdes(refdes).unwrap().id
}

fn footprints(doc: &Document, refs: &[&str]) -> Vec<ObjectId> {
    refs.iter().map(|r| ObjectId::Footprint(doc.project().board.footprint_of(component(doc, r)).unwrap().id)).collect()
}

fn symbols(doc: &Document, refs: &[&str]) -> Vec<ObjectId> {
    let sch = &doc.project().schematic;
    refs.iter().map(|r| ObjectId::Symbol(sch.symbols_of(component(doc, r)).next().unwrap().id)).collect()
}

fn pos(doc: &Document, id: ObjectId) -> Point {
    match doc.project().get(id).unwrap() {
        Object::Footprint(f) => f.pos,
        Object::Symbol(s) => s.pos,
        _ => panic!(),
    }
}

fn run(doc: &mut Document, ids: &[ObjectId], how: Arrange) -> Vec<Point> {
    assert_eq!(arrange::run(doc.parts().0, ids, how), Ok(None));
    ids.iter().map(|&id| pos(doc, id)).collect()
}

/// Move the parts to `at` (mm).
fn put(doc: &mut Document, ids: &[ObjectId], at: &[(f64, f64)]) {
    for (&id, &(x, y)) in ids.iter().zip(at) {
        let delta = Point::mm(x, y) - pos(doc, id);
        doc.execute(Command::Move { ids: vec![id], delta, keep_connected: false }).unwrap();
    }
}

#[test]
fn rows_and_columns_go_through_the_middle_part() {
    let mut doc = amp();
    let ids = footprints(&doc, &["R1", "R2", "R3"]);
    put(&mut doc, &ids, &[(0.0, 0.0), (10.0, 1.0), (25.0, 7.0)]);
    let before: Vec<Point> = ids.iter().map(|&id| pos(&doc, id)).collect();
    let row = run(&mut doc, &ids, Arrange::Row);
    assert_eq!(row, [Point::mm(0.0, 1.0), Point::mm(10.0, 1.0), Point::mm(25.0, 1.0)]);
    assert!(arrange(doc.project(), &ids, Arrange::Row).is_empty(), "already is one");
    doc.undo();
    assert_eq!(ids.iter().map(|&id| pos(&doc, id)).collect::<Vec<_>>(), before, "one undo step");
    let column = run(&mut doc, &ids, Arrange::Column);
    assert_eq!(column, [Point::mm(10.0, 0.0), Point::mm(10.0, 1.0), Point::mm(10.0, 7.0)]);
}

#[test]
fn spacing_keeps_the_outermost_and_the_other_axis() {
    let mut doc = amp();
    // Not selected in their order on the board.
    let ids = footprints(&doc, &["R3", "R1", "R4", "R2"]);
    put(&mut doc, &ids, &[(30.0, 7.0), (0.0, 0.0), (28.0, 3.0), (1.0, 9.0)]);
    let across = run(&mut doc, &ids, Arrange::SpaceAcross);
    assert_eq!(across, [Point::mm(30.0, 7.0), Point::mm(0.0, 0.0), Point::mm(20.0, 3.0), Point::mm(10.0, 9.0)]);
    let down = run(&mut doc, &ids, Arrange::SpaceDown);
    assert_eq!(down, [Point::mm(30.0, 6.0), Point::mm(0.0, 0.0), Point::mm(20.0, 3.0), Point::mm(10.0, 9.0)]);
}

#[test]
fn symbols_stay_on_the_grid() {
    let mut doc = amp();
    let ids = symbols(&doc, &["R1", "R2", "R3", "R4"]);
    let g = 1.27;
    put(&mut doc, &ids, &[(0.0, 400.0), (2.0 * g, 400.0), (3.0 * g, 400.0), (40.0 * g, 400.0)]);
    let x: Vec<Coord> = run(&mut doc, &ids, Arrange::SpaceAcross).iter().map(|p| p.x).collect();
    assert_eq!(x, [0, mm(13.0 * g), mm(27.0 * g), mm(40.0 * g)]);
}

/// R1 to R4 in a row at 0, 20, 40 and 120 grid steps, each with a labelled wire at its upper
/// pin, `heights` grid steps long.
fn labelled(doc: &mut Document, heights: [f64; 4]) -> Vec<ObjectId> {
    let ids = symbols(doc, &["R1", "R2", "R3", "R4"]);
    let g = 1.27;
    let sheet = doc.project().schematic.sheets.iter().find(|s| s.is_root()).unwrap().id;
    put(doc, &ids, &[(0.0, 400.0), (20.0 * g, 400.0), (40.0 * g, 400.0), (120.0 * g, 400.0)]);
    for (i, &id) in ids.iter().enumerate() {
        let ObjectId::Symbol(s) = id else { panic!() };
        let p = doc.project();
        let s = p.schematic.symbols.get(s).unwrap();
        let def = editor_core::query::symbol_of_instance(p, s).unwrap();
        let pin = def.pins.iter().map(|pin| s.transform().point(pin.pos)).max_by_key(|p| p.y).unwrap();
        let end = pin + Point::mm(0.0, heights[i] * g);
        let label = NetLabel {
            id: Id::new(),
            sheet,
            name: format!("N{i}"),
            kind: LabelKind::Local,
            pos: end,
            rotation: Angle::ZERO,
            shape: LabelShape::Input,
            style: None,
        };
        let wire = Wire { id: Id::new(), sheet, a: pin, b: end };
        doc.execute(Command::Insert { objects: vec![Object::Wire(wire), Object::Label(label)] }).unwrap();
    }
    ids
}

/// The labelled nets with their number of pins.
fn nets(doc: &mut Document) -> Vec<(String, usize)> {
    let nets = doc.parts().0.current_connectivity().netlist();
    let labelled = nets.filter(|n| (0..4).any(|i| n.name.ends_with(&format!("N{i}"))));
    let mut nets: Vec<_> = labelled.map(|n| (n.name.clone(), n.pins.len())).collect();
    nets.sort();
    nets
}

/// A symbol lands where the next one was: their nets don't join on the way.
#[test]
fn symbols_moving_into_each_others_places_keep_their_nets() {
    let mut doc = amp();
    let ids = labelled(&mut doc, [4.0, 6.0, 8.0, 10.0]);
    let before = nets(&mut doc);
    assert_eq!(before.len(), 4);
    // To 0, 40, 80 and 120: R2 to where R3 is, which goes on.
    run(&mut doc, &ids, Arrange::SpaceAcross);
    assert_eq!(nets(&mut doc), before);
}

#[test]
fn warns_when_wires_come_to_touch() {
    let mut doc = amp();
    // The labels stay, so the wires from the moved pins to them run at one height.
    let ids = labelled(&mut doc, [4.0; 4]);
    let before = nets(&mut doc);
    let warning = arrange::run(doc.parts().0, &ids, Arrange::SpaceAcross).unwrap().expect("a warning");
    assert!(warning.contains("N1") && warning.contains("N2"), "{warning}");
    doc.undo();
    assert_eq!(nets(&mut doc), before);
}

#[test]
fn takes_parts_only_and_no_locked_ones() {
    let mut doc = amp();
    let ids = footprints(&doc, &["R1", "R2", "R3"]);
    let track = ObjectId::Track(doc.project().board.tracks.ids().next().unwrap());
    assert!(!applies(&[ids[0], track]));
    assert!(applies(&[ids[0], track, ids[1]]));
    assert_eq!(refused(doc.project(), &ids[..2], Arrange::Row), None);
    assert!(refused(doc.project(), &ids[..2], Arrange::SpaceAcross).is_some(), "nothing between two");
    let Some(Object::Footprint(mut f)) = doc.project().get(ids[1]) else { panic!() };
    f.locked = true;
    doc.execute(Command::Update { objects: vec![Object::Footprint(f)] }).unwrap();
    assert!(Arrange::ALL.iter().all(|&how| refused(doc.project(), &ids, how).is_some()));
}
