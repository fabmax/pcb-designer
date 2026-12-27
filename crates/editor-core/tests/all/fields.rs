//! Reference and value texts of placed symbols (`SymbolField`) and footprints
//! (`FootprintField`).

use editor_core::{Command, Editor, SymbolTextPlace, clip};
use model::builtin::{self, PART_RESISTOR};
use model::*;

fn placed() -> (Editor, Id) {
    let mut ed = Editor::new(Project::new("T"));
    ed.execute(Command::import_parts(&builtin::builtin_library(), &[PART_RESISTOR]).unwrap()).unwrap();
    let c = ed
        .execute(Command::PlacePart {
            part: PART_RESISTOR,
            variant: None,
            sheet: None,
            pos: Point::mm(10.0, 10.0),
            rotation: Angle::ZERO,
            mirror: false,
            refdes: None,
            value: None,
        })
        .unwrap();
    let s = c.ids().find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None }).unwrap();
    (ed, s)
}

fn fields(ed: &Editor, s: Id) -> Vec<SymbolField> {
    ed.project().schematic.fields.iter().filter(|f| f.symbol == s).cloned().collect()
}

#[test]
fn placing_a_symbol_copies_its_reference_and_value() {
    let (mut ed, s) = placed();
    let f = fields(&ed, s);
    assert_eq!(f.len(), 2);
    assert!(f.iter().any(|f| f.text.text == "${REF}") && f.iter().any(|f| f.text.text == "${VALUE}"));
    assert!(ed.project().validate().is_empty(), "{:?}", ed.project().validate());
    // Deleting one is refused; deleting the symbol takes them along.
    assert!(ed.execute(Command::Delete { ids: vec![ObjectId::SymbolField(f[0].id)] }).is_err());
    ed.execute(Command::Delete { ids: vec![ObjectId::Symbol(s)] }).unwrap();
    assert!(ed.project().schematic.fields.is_empty());
    ed.undo().unwrap();
    assert_eq!(fields(&ed, s).len(), 2);
}

#[test]
fn fields_move_with_their_symbol_and_on_their_own() {
    let (mut ed, s) = placed();
    let before = fields(&ed, s);
    // With the symbol: unchanged in symbol coordinates.
    ed.execute(Command::Move { ids: vec![ObjectId::Symbol(s)], delta: Point::mm(5.0, 0.0), keep_connected: true })
        .unwrap();
    assert_eq!(fields(&ed, s), before);
    // On their own, in the symbol's frame (here turned by 90°).
    ed.execute(Command::Rotate {
        ids: vec![ObjectId::Symbol(s)],
        center: Point::mm(15.0, 10.0),
        angle: Angle::DEG90,
        keep_connected: false,
    })
    .unwrap();
    let f = &fields(&ed, s)[0];
    ed.execute(Command::Move {
        ids: vec![ObjectId::SymbolField(f.id)],
        delta: Point::mm(1.0, 0.0),
        keep_connected: true,
    })
    .unwrap();
    let moved = ed.project().schematic.fields.get(f.id).unwrap();
    // World +x is symbol −y after a quarter turn.
    assert_eq!(moved.text.pos - f.text.pos, Point::mm(0.0, -1.0));
    // A field and its symbol selected together move once.
    let both = vec![ObjectId::Symbol(s), ObjectId::SymbolField(f.id)];
    let at = ed.project().schematic.fields.get(f.id).unwrap().text.pos;
    ed.execute(Command::Move { ids: both, delta: Point::mm(2.0, 2.0), keep_connected: false }).unwrap();
    assert_eq!(ed.project().schematic.fields.get(f.id).unwrap().text.pos, at);
}

#[test]
fn copied_symbols_keep_their_field_positions() {
    let (mut ed, s) = placed();
    let f = fields(&ed, s)[0].clone();
    ed.execute(Command::Move {
        ids: vec![ObjectId::SymbolField(f.id)],
        delta: Point::mm(3.0, 0.0),
        keep_connected: false,
    })
    .unwrap();
    let moved = ed.project().schematic.fields.get(f.id).unwrap().text.pos;
    let (clip, skipped) =
        clip::copy(ed.project(), &[ObjectId::Symbol(s), ObjectId::SymbolField(f.id)], Point::ZERO).unwrap();
    assert_eq!(skipped, 0, "a selected field goes with its symbol");
    ed.execute(Command::Paste { clip, sheet: None, at: Point::mm(0.0, 20.0) }).unwrap();
    let copy = ed.project().schematic.symbols.iter().find(|x| x.id != s).unwrap().id;
    let copied = fields(&ed, copy);
    assert_eq!(copied.len(), 2);
    assert!(copied.iter().any(|c| c.text.text == f.text.text && c.text.pos == moved));
}

/// Where the field `text` of symbol `s` is on the sheet.
fn shown(ed: &Editor, s: Id, text: &str) -> Text {
    let field = fields(ed, s).into_iter().find(|f| f.text.text == text).unwrap();
    field.text.transformed(&ed.project().schematic.symbols.get(s).unwrap().transform()).upright()
}

#[test]
fn fields_of_a_mirrored_symbol_change_sides() {
    let place = |mirror: bool| {
        let (mut ed, _) = placed();
        let part = ed.project().library.parts.iter().next().unwrap().clone();
        let mut def = ed.project().library.symbols.get(part.units[0].symbol).unwrap().clone();
        // A template beside the body, as a transistor's.
        for mut t in def.texts.clone().iter().filter(|t| t.text.text == "${REF}").cloned() {
            t.text = t.text.aligned(HAlign::Left, VAlign::Center);
            t.text.pos = Point::mm(3.0, 1.0);
            def.texts.replace(t);
        }
        ed.execute(Command::Update { objects: vec![Object::LibSymbol(def)] }).unwrap();
        let place = Command::PlacePart {
            part: PART_RESISTOR,
            variant: None,
            sheet: None,
            pos: Point::ZERO,
            rotation: Angle::ZERO,
            mirror,
            refdes: Some("R9".into()),
            value: None,
        };
        let changes = ed.execute(place).unwrap();
        let s = changes.ids().find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None }).unwrap();
        (ed, s)
    };
    let at = |t: &Text| (t.pos, t.rotation, t.halign);
    let (right, left) =
        ((Point::mm(3.0, 1.0), Angle::ZERO, HAlign::Left), (Point::mm(-3.0, 1.0), Angle::ZERO, HAlign::Right));
    // Placed mirrored.
    let (ed, s) = place(true);
    assert_eq!(at(&shown(&ed, s, "${REF}")), left);
    // Mirrored later, by command and by its property, and back.
    let (mut ed, s) = place(false);
    assert_eq!(at(&shown(&ed, s, "${REF}")), right);
    let mirror = Command::Mirror { ids: vec![ObjectId::Symbol(s)], axis_x: 0, keep_connected: false };
    ed.execute(mirror).unwrap();
    assert_eq!(at(&shown(&ed, s, "${REF}")), left);
    let mut symbol = ed.project().schematic.symbols.get(s).unwrap().clone();
    symbol.mirror = false;
    ed.execute(Command::Update { objects: vec![Object::Symbol(symbol)] }).unwrap();
    assert_eq!(at(&shown(&ed, s, "${REF}")), right);
    ed.undo().unwrap();
    assert_eq!(at(&shown(&ed, s, "${REF}")), left);
}

#[test]
fn texts_are_placed_as_they_are_on_the_sheet() {
    for (rotation, mirror) in [(0.0, false), (90.0, false), (180.0, true), (270.0, true)] {
        let (mut ed, s) = placed();
        let mut symbol = ed.project().schematic.symbols.get(s).unwrap().clone();
        (symbol.rotation, symbol.mirror) = (Angle::deg(rotation), mirror);
        ed.execute(Command::Update { objects: vec![Object::Symbol(symbol)] }).unwrap();
        let value = shown(&ed, s, "${VALUE}");
        let place = SymbolTextPlace {
            offset: Some(Point::mm(4.0, 2.0)),
            rotation: Some(Angle::DEG90),
            halign: Some(HAlign::Right),
            valign: Some(VAlign::Top),
            size: Some(2_000_000),
            hidden: None,
        };
        let command = Command::SetSymbolTexts { symbol: s, reference: Some(place), value: None };
        ed.execute(command).unwrap();
        let t = shown(&ed, s, "${REF}");
        assert_eq!(
            (t.pos, t.rotation, t.size),
            (Point::mm(14.0, 12.0), Angle::DEG90, 2_000_000),
            "{rotation} {mirror}"
        );
        assert_eq!((t.halign, t.valign), (HAlign::Right, VAlign::Top));
        assert_eq!(shown(&ed, s, "${VALUE}"), value, "the other stays");
    }
    let (mut ed, s) = placed();
    assert!(ed.execute(Command::SetSymbolTexts { symbol: s, reference: None, value: None }).is_err());
}

/// The texts of the only placed footprint.
fn board_fields(ed: &Editor) -> Vec<FootprintField> {
    ed.project().board.fields.iter().cloned().collect()
}

/// The library's texts of the component's footprint, as (text, position, size).
fn library_texts(ed: &Editor) -> Vec<(String, Point, Coord)> {
    let p = ed.project();
    let fp = p.board.footprints.iter().next().unwrap();
    let def = editor_core::query::footprint_of_instance(p, fp).unwrap();
    def.texts.iter().filter(|t| t.is_field()).map(|t| (t.text.text.clone(), t.text.pos, t.text.size)).collect()
}

fn placed_texts(ed: &Editor) -> Vec<(String, Point, Coord)> {
    board_fields(ed).into_iter().map(|f| (f.text.text, f.text.pos, f.text.size)).collect()
}

fn choose(ed: &mut Editor, name: &str) {
    let p = ed.project();
    let c = p.schematic.components.iter().next().unwrap().id;
    let variants = &p.library.parts.get(PART_RESISTOR).unwrap().variants;
    let variant = variants.iter().find(|v| v.name == name).unwrap().id;
    ed.execute(Command::SetComponent { id: c, refdes: None, value: None, variant: Some(variant) }).unwrap();
}

/// Move the text `f` by a millimetre and hide it.
fn move_and_hide(ed: &mut Editor, f: &FootprintField) -> FootprintField {
    let mut f = f.clone();
    f.text.pos = f.text.pos + Point::mm(1.0, 1.0);
    f.hidden = true;
    ed.execute(Command::Update { objects: vec![Object::FootprintField(f.clone())] }).unwrap();
    f
}

#[test]
fn another_footprint_brings_its_text_positions() {
    let (mut ed, _) = placed();
    choose(&mut ed, "0402");
    let first = board_fields(&ed)[0].clone();
    let moved = move_and_hide(&mut ed, &first);
    let before = board_fields(&ed);

    // The value alone, or the same footprint again: the texts stay.
    let c = ed.project().schematic.components.iter().next().unwrap().id;
    ed.execute(Command::SetComponent { id: c, refdes: None, value: Some("1k".into()), variant: None }).unwrap();
    choose(&mut ed, "0402");
    assert_eq!(board_fields(&ed), before);

    choose(&mut ed, "2512");
    assert_eq!(placed_texts(&ed), library_texts(&ed));
    let after = ed.project().board.fields.get(moved.id).expect("the same text");
    assert!(after.hidden, "stays hidden");
    assert_ne!(after.text.pos, first.text.pos, "the footprints differ in size");
    ed.undo().unwrap();
    assert_eq!(board_fields(&ed), before, "one undo step");
    ed.redo().unwrap();
    assert_eq!(placed_texts(&ed), library_texts(&ed));
}

#[test]
fn texts_come_and_go_with_the_footprint() {
    let (mut ed, _) = placed();
    choose(&mut ed, "0402");
    // The 2512 without its value text, and with the reference on both layers.
    let p = ed.project();
    let v = p.library.parts.get(PART_RESISTOR).unwrap().variants.iter().find(|v| v.name == "2512").unwrap();
    let mut def = p.library.footprints.get(v.footprint.unwrap()).unwrap().clone();
    let reference = def.texts.iter().find(|t| t.text.text == "${REF}").unwrap().clone();
    let ids: Vec<Id> = def.texts.iter().map(|t| t.id).collect();
    for id in ids {
        def.texts.remove(id);
    }
    for layer in [FootprintLayer::Fabrication, FootprintLayer::Silkscreen] {
        def.texts.insert(FootprintText { id: Id::new(), layer, ..reference.clone() });
    }
    ed.execute(Command::Update { objects: vec![Object::LibFootprint(def)] }).unwrap();
    let silk = board_fields(&ed).into_iter().find(|f| f.layer == FootprintLayer::Silkscreen).unwrap().id;
    choose(&mut ed, "2512");
    let fields = board_fields(&ed);
    assert_eq!(fields.len(), 2);
    assert!(fields.iter().all(|f| f.text.text == "${REF}"));
    assert_eq!(ed.project().board.fields.get(silk).map(|f| f.layer), Some(FootprintLayer::Silkscreen), "keeps its own");
    choose(&mut ed, "0402");
    let sorted = |mut v: Vec<(String, Point, Coord)>| {
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    assert_eq!(sorted(placed_texts(&ed)), sorted(library_texts(&ed)));
    assert!(ed.project().validate().is_empty());
}

#[test]
fn library_edits_leave_the_texts_unless_the_footprint_is_another() {
    let (mut ed, _) = placed();
    choose(&mut ed, "0402");
    let first = board_fields(&ed)[0].clone();
    move_and_hide(&mut ed, &first);
    let before = board_fields(&ed);
    let mut part = ed.project().library.parts.get(PART_RESISTOR).unwrap().clone();
    part.description = "changed".into();
    ed.execute(Command::Update { objects: vec![Object::LibPart(part.clone())] }).unwrap();
    assert_eq!(board_fields(&ed), before);
    // The variant gets another footprint in the part form.
    let other = part.variants.iter().position(|v| v.name == "2512").unwrap();
    let used = part.variants.iter().position(|v| v.name == "0402").unwrap();
    let (a, b) = (part.variants[used].clone(), part.variants[other].clone());
    (part.variants[used].footprint, part.variants[used].connections) = (b.footprint, b.connections);
    (part.variants[other].footprint, part.variants[other].connections) = (a.footprint, a.connections);
    ed.execute(Command::Update { objects: vec![Object::LibPart(part)] }).unwrap();
    assert_ne!(board_fields(&ed), before);
    assert_eq!(placed_texts(&ed), library_texts(&ed));
}
