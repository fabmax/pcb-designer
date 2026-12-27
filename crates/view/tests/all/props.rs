//! The properties of selected objects (the Properties panel), one or several.

use editor_core::Command;
use model::*;
use view::Document;
use view::demo::{Example, demo_project};
use view::props::{Editor, Row, Section, Value, form, set};

fn rows(doc: &mut Document, ids: &[ObjectId]) -> Vec<Row> {
    form(doc.parts().0, ids)
}

fn find(doc: &mut Document, ids: &[ObjectId], label: &str) -> Option<Row> {
    rows(doc, ids).into_iter().find(|r| r.label == label)
}

/// The shared value of the row `label` (`None`: mixed).
fn value(doc: &mut Document, ids: &[ObjectId], label: &str) -> Option<Value> {
    find(doc, ids, label).unwrap_or_else(|| panic!("no {label} row")).value
}

fn labels(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|r| &*r.label).collect()
}

/// Set the row `label`; returns how many commands that took.
fn change(doc: &mut Document, ids: &[ObjectId], label: &str, value: Value) -> usize {
    let row = find(doc, ids, label).unwrap_or_else(|| panic!("no {label} row"));
    let commands = set(doc.parts().0, ids, &row, &value).unwrap();
    let n = commands.len();
    doc.parts().0.execute_commands(commands).unwrap();
    n
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn choice(s: &str) -> Value {
    Value::Choice(s.into())
}

fn amp() -> Document {
    Document::new(Example::Amp.project())
}

fn component<'a>(doc: &'a Document, refdes: &str) -> &'a Component {
    doc.project().schematic.component_by_refdes(refdes).unwrap()
}

fn symbols(doc: &Document, refs: &[&str]) -> Vec<ObjectId> {
    let sch = &doc.project().schematic;
    refs.iter().map(|r| ObjectId::Symbol(sch.symbols_of(component(doc, r).id).next().unwrap().id)).collect()
}

fn footprints(doc: &Document, refs: &[&str]) -> Vec<ObjectId> {
    let b = &doc.project().board;
    refs.iter()
        .map(|r| component(doc, r).id)
        .map(|c| ObjectId::Footprint(b.footprints.iter().find(|f| f.component == c).unwrap().id))
        .collect()
}

fn arc(center: Point, start: f64, sweep: f64) -> Shape {
    Shape::Arc { center, radius: mm(2.0), start: Angle::deg(start), sweep, width: mm(0.2), dash: None }
}

/// A project with two of every kind of object that can be selected, four copper layers.
fn everything() -> (Document, Vec<[ObjectId; 2]>) {
    let mut doc = amp();
    doc.execute(Command::SetCopperLayers { count: 4 }).unwrap();
    let sheet = doc.project().schematic.sheets.iter().find(|s| s.is_root()).unwrap().id;
    let at = |i: usize| Point::mm(200.0 + 20.0 * i as f64, 200.0);
    let new = Id::new;
    let mut objects = Vec::new();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><path d="M0 0h10v5h-10z"/></svg>"#;
    let image = ImageFile { id: new(), name: "logo.svg".into(), svg: svg.into() };
    let picture = image.id;
    objects.push(Object::Image(image));
    for i in 0..2 {
        let p = at(i);
        let rect = Shape::rect(p, p + Point::mm(5.0, 5.0), mm(0.2));
        let mut dashed = Shape::rect(p, p + Point::mm(4.0, 5.0), mm(0.2));
        *dashed.dash_mut() = Some(Dash::default());
        let placement = Placement {
            pos: p,
            size: Size::new(mm(10.0), mm(5.0)),
            rotation: Angle::ZERO,
            mirror: false,
            invert: false,
        };
        let label = |name: &str, kind, y| NetLabel {
            id: new(),
            sheet,
            name: name.into(),
            kind,
            pos: p + Point::mm(0.0, y),
            rotation: Angle::ZERO,
            shape: LabelShape::Input,
            style: None,
        };
        objects.extend([
            Object::BusEntry(BusEntry { id: new(), sheet, pos: p + Point::mm(0.0, 40.0), dir: EntryDir::UpRight }),
            Object::NoConnect(NoConnect { id: new(), sheet, pos: p + Point::mm(0.0, 50.0) }),
            Object::PowerFlag(PowerFlag { id: new(), sheet, pos: p + Point::mm(0.0, 60.0), rotation: Angle::ZERO }),
            Object::Label(label("SIG", LabelKind::Global, 70.0)),
            Object::Label(label("+5V", LabelKind::Power, 80.0)),
            Object::SchText(SchText { id: new(), sheet, text: Text::new("a", p, mm(2.0)) }),
            Object::BoardText(BoardText { id: new(), layer: LayerId::TOP_SILK, text: Text::new("a", p, mm(2.0)) }),
            Object::SchGraphic(SchGraphic { id: new(), sheet, shape: rect.clone() }),
            Object::BoardGraphic(BoardGraphic { id: new(), layer: LayerId::TOP_SILK, shape: dashed }),
            Object::BoardGraphic(BoardGraphic { id: new(), layer: LayerId::TOP_SILK, shape: arc(p, 30.0, 90.0) }),
            Object::SchImage(SchImage { id: new(), sheet, image: picture, at: placement }),
            Object::BoardImage(BoardImage { id: new(), layer: LayerId::TOP_SILK, image: picture, at: placement }),
            Object::Keepout(Keepout::new(
                vec![LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER],
                vec![p, p + Point::mm(3.0, 0.0), p + Point::mm(0.0, 3.0)],
            )),
        ]);
    }
    for name in ["Sub 1", "Sub 2"] {
        let sub = Sheet {
            id: new(),
            name: name.into(),
            parent: Some(sheet),
            pos: at(0),
            size: Sheet::SIZE,
            page: Page::default(),
            title_block: None,
        };
        doc.execute(Command::Insert { objects: vec![Object::Sheet(sub)] }).unwrap();
    }
    let kinds: Vec<ObjectId> = objects[1..].iter().map(Object::id).collect();
    doc.execute(Command::Insert { objects }).unwrap();
    let n = kinds.len() / 2;
    let mut pairs: Vec<[ObjectId; 2]> = (0..n).map(|i| [kinds[i], kinds[i + n]]).collect();
    for i in 0..2 {
        doc.execute(Command::AddVia { pos: at(i), diameter: None, drill: None, span: None }).unwrap();
    }
    let p = doc.project();
    fn two(ids: impl Iterator<Item = ObjectId>) -> [ObjectId; 2] {
        let v: Vec<ObjectId> = ids.take(2).collect();
        [v[0], v[1]]
    }
    let (s, b) = (&p.schematic, &p.board);
    pairs.push(two(b.vias.ids().map(ObjectId::Via)));
    pairs.push(two(b.tracks.ids().map(ObjectId::Track)));
    pairs.push(two(s.wires.ids().map(ObjectId::Wire)));
    pairs.push(two(s.fields.ids().map(ObjectId::SymbolField)));
    pairs.push(two(b.fields.ids().map(ObjectId::FootprintField)));
    pairs.push(two(s.sheets.iter().filter(|s| !s.is_root()).map(|s| s.id).map(ObjectId::Sheet)));
    let zone = b.zones.iter().next().unwrap().clone();
    let islands = IslandRemoval::BelowArea(1_000_000_000_000);
    let zones = [Zone { id: new(), islands, ..zone.clone() }, Zone { id: new(), islands, ..zone }];
    pairs.push([ObjectId::Zone(zones[0].id), ObjectId::Zone(zones[1].id)]);
    pairs.push(symbols(&doc, &["R1", "R2"]).try_into().unwrap());
    pairs.push(footprints(&doc, &["R1", "R2"]).try_into().unwrap());
    doc.execute(Command::Insert { objects: zones.map(Object::Zone).to_vec() }).unwrap();
    (doc, pairs)
}

/// A value for `row` that isn't its present one.
pub fn another(row: &Row) -> Value {
    match (&row.editor, &row.first) {
        (Editor::Text { .. }, _) => text("NEW"),
        (Editor::Length { .. }, Value::Length(l)) => Value::Length(l + mm(5.08)),
        (Editor::Number { max, .. }, Value::Number(v)) => Value::Number((v + 2.0).min(*max)),
        (Editor::Flag { .. }, Value::Flag(b)) => Value::Flag(!b),
        (Editor::Angle | Editor::Turns(_), Value::Angle(a)) => Value::Angle(Angle::deg(a.degrees() + 90.0)),
        (Editor::Rule { rule, .. }, _) => Value::Rule(Some(rule + mm(0.5))),
        (Editor::Si { .. }, Value::Si(v)) => Value::Si(Some(v.unwrap_or(0.0) + 0.5)),
        (Editor::Size { .. }, Value::Size { w, h }) => {
            Value::Size { w: w.map(|w| w + mm(0.5)), h: h.map(|h| h + mm(0.5)) }
        }
        (Editor::EntryDir, _) => Value::Dir(EntryDir::DownLeft),
        (Editor::Choice { options, .. }, Value::Choice(now)) => {
            // From the middle: the outer copper layers may be a via's other end.
            let others: Vec<_> = options.iter().filter(|o| o.key != *now).collect();
            choice(&others[others.len() / 2].key)
        }
        (e, v) => panic!("{}: {e:?} with {v:?}", row.label),
    }
}

/// Every property of every kind of object can be set on several of them at once, in one
/// undo step. The exceptions are listed here: a new property that isn't shared has to be
/// added to them on purpose.
#[test]
fn every_property_is_shared_and_set_on_all() {
    let (mut doc, pairs) = everything();
    let mut tried = 0;
    for ids in pairs {
        let kind = ids[0].kind();
        let single = rows(&mut doc, &ids[..1]);
        let editable = single.iter().filter(|r| r.editor != Editor::Info);
        let several = rows(&mut doc, &ids);
        for row in editable {
            let only_single = matches!(
                (&row.editor, &*row.label, kind),
                (Editor::Point, _, _)
                    | (_, "Reference", ObjectKind::Symbol | ObjectKind::Footprint)
                    | (_, "Name", ObjectKind::Sheet)
            );
            let same = |r: &&Row| {
                let text = |r: &Row| if let Editor::Flag { text } = &r.editor { text.clone() } else { String::new() };
                r.section == row.section && r.label == row.label && text(r) == text(row)
            };
            let shared = several.iter().find(same);
            assert_eq!(shared.is_none(), only_single, "{kind:?}: {:?}", row.label);
            let Some(shared) = shared else { continue };

            let new = another(shared);
            let commands = set(doc.parts().0, &ids, shared, &new).unwrap();
            assert!(!commands.is_empty(), "{kind:?}: {:?} changes nothing: {shared:?}", row.label);
            doc.parts().0.execute_commands(commands).unwrap_or_else(|e| panic!("{kind:?}: {:?}: {e}", row.label));
            for id in ids {
                let after = rows(&mut doc, &[id]);
                // Via layers sort themselves, drills stay inside their ring.
                let exact = !matches!(&*row.label, "From layer" | "To layer" | "Drill");
                if exact {
                    let after = after.iter().find(same).unwrap_or_else(|| panic!("{kind:?}: {:?} is gone", row.label));
                    assert_eq!(after.value.as_ref(), Some(&new), "{kind:?}: {:?}", row.label);
                }
            }
            doc.undo();
            assert_eq!(rows(&mut doc, &ids), several, "{kind:?}: {:?} is one undo step", row.label);
            tried += 1;
        }
    }
    assert!(tried > 70, "{tried}");
}

#[test]
fn resistors_take_a_value_and_footprint_together() {
    let mut doc = amp();
    let refs = ["R1", "R2", "R3"];
    let ids = symbols(&doc, &refs);
    let shown = rows(&mut doc, &ids);
    let want = ["Value", "Footprint", "Do not populate", "Rotation", "Mirrored", "Reference text", "Value text"];
    let main: Vec<&str> = shown.iter().filter(|r| r.section == Section::Main).map(|r| &*r.label).collect();
    assert_eq!(main, want, "in the order of a single part, without reference and position");
    assert_eq!(value(&mut doc, &ids, "Value"), None, "mixed");

    assert_eq!(change(&mut doc, &ids, "Value", text("10k")), 1);
    assert!(refs.iter().all(|r| component(&doc, r).value == "10k"));
    assert_eq!(change(&mut doc, &ids, "Value", text("10k")), 0, "nothing changes");
    doc.undo();
    assert_eq!(value(&mut doc, &ids, "Value"), None, "one undo step");

    // The same from the footprints; the board follows.
    let on_board = footprints(&doc, &refs);
    change(&mut doc, &on_board, "Footprint", choice("1206"));
    assert_eq!(value(&mut doc, &ids, "Footprint"), Some(choice("1206")));
    for r in refs {
        let c = component(&doc, r).id;
        assert_eq!(doc.project().board.footprints.iter().filter(|f| f.component == c).count(), 1);
    }
    change(&mut doc, &ids[..1], "Do not populate", Value::Flag(true));
    assert_eq!(value(&mut doc, &ids, "Do not populate"), None, "mixed");

    // Hide the values: the texts of all of them.
    change(&mut doc, &ids, "Value text", Value::Flag(false));
    let hidden = doc.project().schematic.fields.iter().filter(|f| f.hidden).count();
    assert_eq!(hidden, 3);
}

#[test]
fn different_parts_share_the_footprints_of_the_same_name() {
    let mut doc = amp();
    let ids = symbols(&doc, &["R1", "C1"]);
    let Editor::Choice { options, .. } = find(&mut doc, &ids, "Footprint").unwrap().editor else { panic!() };
    assert_eq!(options.iter().map(|o| &*o.key).collect::<Vec<_>>(), ["0603", "0402", "0805", "1206"]);
    change(&mut doc, &ids, "Footprint", choice("0402"));
    assert_eq!(value(&mut doc, &ids, "Footprint"), Some(choice("0402")));
    // Nothing in common.
    let other = symbols(&doc, &["R1", "Q1"]);
    assert!(find(&mut doc, &other, "Footprint").is_none());
}

#[test]
fn parts_among_wires_keep_their_properties() {
    let mut doc = amp();
    let mut ids = symbols(&doc, &["R1", "R2"]);
    ids.push(ObjectId::Wire(doc.project().schematic.wires.iter().next().unwrap().id));
    let shown = rows(&mut doc, &ids);
    assert!(!shown.is_empty() && shown.iter().all(|r| r.of_parts));
    change(&mut doc, &ids, "Value", text("1k"));
    assert!(["R1", "R2"].iter().all(|r| component(&doc, r).value == "1k"));
    // One part among wires: no reference or position either.
    let one = rows(&mut doc, &ids[1..]);
    assert_eq!(labels(&one), labels(&shown));
    assert!(rows(&mut doc, &ids[2..]).iter().all(|r| r.editor == Editor::Info), "a wire has nothing to edit");
}

#[test]
fn footprints_change_sides_in_place() {
    let mut doc = amp();
    let ids = footprints(&doc, &["R1", "R2"]);
    let place = |doc: &Document| -> Vec<(Point, Side)> {
        let b = &doc.project().board;
        ids.iter()
            .map(|id| if let ObjectId::Footprint(f) = id { b.footprints.get(*f).unwrap() } else { panic!() })
            .map(|f| (f.pos, f.side))
            .collect()
    };
    let before = place(&doc);
    // One of them already on the other side: it stays.
    change(&mut doc, &ids[..1], "Side", choice("Bottom"));
    assert_eq!(value(&mut doc, &ids, "Side"), None, "mixed");
    change(&mut doc, &ids, "Side", choice("Bottom"));
    let after = place(&doc);
    assert!(after.iter().zip(&before).all(|(a, b)| a.0 == b.0 && a.1 == Side::Bottom));
    doc.undo();
    assert_eq!(value(&mut doc, &ids, "Side"), None, "one undo step");
}

#[test]
fn tracks_and_footprints_share_locked_only() {
    let mut doc = Document::new(demo_project());
    let b = &doc.project().board;
    let fp = b.footprints.iter().next().unwrap().id;
    let mut ids = vec![ObjectId::Track(b.tracks.iter().next().unwrap().id), ObjectId::Footprint(fp)];
    // Its reference text rides along with the footprint: it doesn't count.
    ids.push(ObjectId::FootprintField(b.fields.iter().find(|f| f.footprint == fp).unwrap().id));
    let shown = rows(&mut doc, &ids);
    let shared: Vec<&str> = shown.iter().filter(|r| !r.of_parts).map(|r| &*r.label).collect();
    assert_eq!(shared, ["Locked"]);
    change(&mut doc, &ids, "Locked", Value::Flag(true));
    assert_eq!(value(&mut doc, &ids, "Locked"), Some(Value::Flag(true)));
    assert!(find(&mut doc, &ids[1..], "Rotation").unwrap().disabled.is_some());
}

#[test]
fn widths_and_layers_keep_to_what_all_can_have() {
    let mut doc = Document::new(demo_project());
    let id = Id::new();
    let shape = Shape::line(Point::ZERO, Point::mm(3.0, 0.0), mm(0.2));
    let line = Object::BoardGraphic(BoardGraphic { id, layer: LayerId::TOP_SILK, shape });
    let edge = Id::new();
    let outline = Shape::rect(Point::ZERO, Point::mm(3.0, 9.0), mm(0.2));
    let outline = Object::BoardGraphic(BoardGraphic { id: edge, layer: LayerId::OUTLINE, shape: outline });
    doc.execute(Command::Insert { objects: vec![line, outline] }).unwrap();
    let track = ObjectId::Track(doc.project().board.tracks.iter().next().unwrap().id);
    let ids = [ObjectId::BoardGraphic(id), track];
    // The rules' minimum with a track, and only copper layers.
    let min = doc.project().board.rules.min_track_width;
    assert_eq!(find(&mut doc, &ids, "Width").unwrap().editor, Editor::Length { min });
    let Editor::Choice { options, .. } = find(&mut doc, &ids, "Layer").unwrap().editor else { panic!() };
    assert_eq!(options.len(), 2);
    // The board outline keeps its layer, but has a width.
    let with_outline = [ids[0], ObjectId::BoardGraphic(edge)];
    assert!(find(&mut doc, &with_outline, "Layer").is_none());
    assert!(find(&mut doc, &with_outline, "Width").is_some());
}

#[test]
fn drawings_share_fill_and_line_style() {
    let mut doc = Document::new(Project::new("T"));
    let (a, b, c) = (Id::new(), Id::new(), Id::new());
    let at = Point::mm(5.0, 0.0);
    let circle = Shape::Circle { center: at, radius: mm(1.0), width: mm(0.1), fill: true, dash: None };
    let shapes = [
        (a, Shape::rect(Point::ZERO, Point::mm(2.0, 1.0), mm(0.1))),
        (b, circle),
        (c, Shape::line(Point::ZERO, at, mm(0.2))),
    ];
    let layer = LayerId::TOP_SILK;
    let objects = shapes.map(|(id, shape)| Object::BoardGraphic(BoardGraphic { id, layer, shape })).to_vec();
    doc.execute(Command::Insert { objects }).unwrap();
    let two = [ObjectId::BoardGraphic(a), ObjectId::BoardGraphic(b)];
    assert_eq!(value(&mut doc, &two, "Filled"), None, "mixed");
    assert!(find(&mut doc, &two, "Style").is_none(), "a filled one is solid");
    assert!(find(&mut doc, &two, "Corner radius").is_none());
    change(&mut doc, &two, "Filled", Value::Flag(false));
    assert!(find(&mut doc, &two, "Dash").is_none());
    change(&mut doc, &two, "Style", choice("Dashed"));
    change(&mut doc, &two, "Gap", Value::Length(mm(0.3)));
    assert_eq!(value(&mut doc, &two, "Gap"), Some(Value::Length(mm(0.3))));
    // A line can't fill, but has a width.
    let with_line = [two[0], ObjectId::BoardGraphic(c)];
    assert!(find(&mut doc, &with_line, "Filled").is_none());
    assert_eq!(value(&mut doc, &with_line, "Width"), None);
}

/// A board with these drawings, the first on the outline layer.
fn drawings(shapes: Vec<Shape>) -> (Document, Vec<ObjectId>) {
    let mut doc = Document::new(Project::new("T"));
    let old = doc.project().board.graphics.ids().map(ObjectId::BoardGraphic).collect::<Vec<_>>();
    doc.execute(Command::Delete { ids: old }).unwrap();
    let mut layer = LayerId::OUTLINE;
    let objects: Vec<Object> = shapes
        .into_iter()
        .map(|shape| {
            let layer = std::mem::replace(&mut layer, LayerId::TOP_SILK);
            Object::BoardGraphic(BoardGraphic { id: Id::new(), layer, shape })
        })
        .collect();
    let ids = objects.iter().map(Object::id).collect();
    doc.execute(Command::Insert { objects }).unwrap();
    (doc, ids)
}

fn shape(doc: &Document, id: ObjectId) -> Shape {
    let Some(Object::BoardGraphic(g)) = doc.project().get(id) else { panic!() };
    g.shape
}

#[test]
fn rectangles_have_a_size() {
    // The second one drawn from its upper right corner.
    let outline = Shape::rect(Point::mm(10.0, 20.0), Point::mm(60.3, 50.7), mm(0.1));
    let silk = Shape::rect(Point::mm(5.0, 4.0), Point::mm(1.0, 1.0), mm(0.1));
    let (mut doc, ids) = drawings(vec![outline, silk]);
    let size = |w: Option<f64>, h: Option<f64>| Value::Size { w: w.map(mm), h: h.map(mm) };
    assert_eq!(value(&mut doc, &ids[..1], "Size"), Some(size(Some(50.3), Some(30.7))));
    change(&mut doc, &ids[..1], "Size", size(Some(50.0), None));
    change(&mut doc, &ids, "Size", size(None, Some(30.0)));
    // The lower left corners stay.
    assert_eq!(shape(&doc, ids[0]), Shape::rect(Point::mm(10.0, 20.0), Point::mm(60.0, 50.0), mm(0.1)));
    assert_eq!(shape(&doc, ids[1]), Shape::rect(Point::mm(5.0, 31.0), Point::mm(1.0, 1.0), mm(0.1)));
    // Never flat.
    change(&mut doc, &ids, "Size", size(Some(0.0), None));
    assert_eq!(value(&mut doc, &ids, "Size"), Some(size(Some(0.01), Some(30.0))));
}

#[test]
fn arcs_have_a_radius_and_angles() {
    // The same arc drawn both ways round.
    let p = Point::mm(5.0, 5.0);
    let (mut doc, ids) = drawings(vec![arc(p, 30.0, 90.0), arc(p, 120.0, -90.0)]);
    assert_eq!(value(&mut doc, &ids, "Start angle"), Some(Value::Angle(Angle::deg(30.0))));
    assert_eq!(value(&mut doc, &ids, "Arc angle"), Some(Value::Number(90.0)));
    change(&mut doc, &ids, "Arc angle", Value::Number(180.0));
    change(&mut doc, &ids, "Radius", Value::Length(mm(3.0)));
    for &id in &ids {
        let Shape::Arc { center, radius, start, sweep, .. } = shape(&doc, id) else { panic!() };
        assert_eq!((center, radius, start.degrees(), sweep), (p, mm(3.0), 30.0, 180.0));
    }
    doc.undo();
    doc.undo();
    change(&mut doc, &ids, "Start angle", Value::Angle(Angle::deg(45.0)));
    assert_eq!(value(&mut doc, &ids, "Arc angle"), Some(Value::Number(90.0)), "its length stays");
    change(&mut doc, &ids, "Arc angle", Value::Number(0.0));
    assert_eq!(value(&mut doc, &ids, "Arc angle"), Some(Value::Number(0.5)), "never nothing");
}

#[test]
fn via_sizes_keep_a_ring() {
    let mut doc = Document::new(Project::new("T"));
    for x in [0.0, 5.0] {
        let (diameter, drill) = (Some(mm(0.6)), Some(mm(0.3)));
        doc.execute(Command::AddVia { pos: Point::mm(x, 0.0), diameter, drill, span: None }).unwrap();
    }
    let ids: Vec<ObjectId> = doc.project().board.vias.iter().map(|v| ObjectId::Via(v.id)).collect();
    change(&mut doc, &ids, "Drill", Value::Length(mm(1.0)));
    assert!(doc.project().board.vias.iter().all(|v| v.drill == mm(0.55)));
    change(&mut doc, &ids, "Diameter", Value::Length(mm(0.2)));
    assert!(doc.project().board.vias.iter().all(|v| v.diameter == mm(0.6)));
    // No inner layers: through vias, no layers to choose.
    assert!(find(&mut doc, &ids, "From layer").is_none());
}

/// Two copies of the built-in part `name`.
fn two_of(name: &str) -> (Document, Vec<ObjectId>) {
    let mut doc = Document::new(Project::new("T"));
    let lib = model::builtin::builtin_library();
    let part = lib.parts.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no part {name}")).id;
    doc.execute(Command::import_parts(&lib, &[part]).unwrap()).unwrap();
    let part = doc.project().library.parts.iter().find(|p| p.name == name).unwrap().id;
    for x in [0.0, 50.0] {
        let (pos, rotation) = (Point::mm(x, 0.0), Angle::ZERO);
        let none = (None, None, None, None);
        let (variant, sheet, refdes, value) = none;
        doc.execute(Command::PlacePart { part, variant, sheet, pos, rotation, mirror: false, refdes, value }).unwrap();
    }
    let ids = doc.project().schematic.symbols.ids().map(ObjectId::Symbol).collect();
    (doc, ids)
}

fn sims(doc: &Document) -> Vec<ComponentSim> {
    doc.project().schematic.components.iter().map(|c| c.sim.clone()).collect()
}

#[test]
fn sources_share_their_waveform() {
    let (mut doc, ids) = two_of("VSource");
    // One is a sine: only what both have is shared.
    change(&mut doc, &ids[..1], "Waveform", choice("Sine"));
    assert_eq!(value(&mut doc, &ids, "Waveform"), None, "mixed");
    assert!(find(&mut doc, &ids, "Frequency").is_none());
    change(&mut doc, &ids, "Waveform", choice("Sine"));
    change(&mut doc, &ids, "Frequency", Value::Si(Some(50.0)));
    for s in sims(&doc) {
        let Some(Source { waveform: Waveform::Sine { frequency, .. }, .. }) = s.source else { panic!() };
        assert_eq!(frequency, 50.0);
    }
    // The rest of the waveform kinds: every row sets both.
    for kind in ["DC", "Sine", "Pulse", "Exponential", "Piecewise linear"] {
        if value(&mut doc, &ids, "Waveform") != Some(choice(kind)) {
            change(&mut doc, &ids, "Waveform", choice(kind));
        }
        change(&mut doc, &ids, "AC magnitude", Value::Si(Some(1.0)));
        for row in rows(&mut doc, &ids).into_iter().filter(|r| r.section == Section::Simulation) {
            if matches!(&*row.label, "Waveform" | "Points") {
                continue;
            }
            let new = another(&row);
            let commands = set(doc.parts().0, &ids, &row, &new).unwrap();
            assert_eq!(commands.len(), 1, "{kind}: {}", row.label);
            doc.parts().0.execute_commands(commands).unwrap();
            assert!(rows(&mut doc, &ids).iter().any(|r| r.label == row.label && r.value.as_ref() == Some(&new)));
            doc.undo();
        }
    }
    // Points that don't parse are refused.
    let row = find(&mut doc, &ids, "Points").unwrap();
    assert!(set(doc.parts().0, &ids, &row, &text("1m 5, 0 0")).is_err());
    change(&mut doc, &ids, "Points", text("0 0, 1m 5"));
    let points = vec![(0.0, 0.0), (1e-3, 5.0)];
    let want = Waveform::Pwl { points, repeat: false };
    assert!(sims(&doc).iter().all(|s| s.source.as_ref().unwrap().waveform == want));
}

#[test]
fn model_parameters_are_shared_overrides() {
    let mut doc = amp();
    let ids = symbols(&doc, &["D1", "D2"]);
    let row = rows(&mut doc, &ids).into_iter().find(|r| r.section == Section::SimParameters).unwrap();
    let Editor::Text { hint, .. } = &row.editor else { panic!("{row:?}") };
    assert!(!hint.is_empty(), "the part's value");
    let name = row.label.to_string();
    change(&mut doc, &ids, &name, text("1.5"));
    assert_eq!(sims(&doc).iter().filter(|s| s.params.get(&name).is_some_and(|v| v == "1.5")).count(), 2);
    change(&mut doc, &ids, &name, text(" "));
    assert!(sims(&doc).iter().all(|s| !s.params.contains_key(&name)), "empty: no override");
    // Another one, added to both.
    change(&mut doc, &ids, "Override another parameter", text("XYZ"));
    assert_eq!(value(&mut doc, &ids, "XYZ"), Some(text("0")));
    // A transistor has none of them in common but can be excluded with the diodes.
    let other = symbols(&doc, &["D1", "Q1"]);
    assert!(find(&mut doc, &other, "XYZ").is_none());
    change(&mut doc, &other, "Exclude", Value::Flag(true));
    assert_eq!(sims(&doc).iter().filter(|s| s.exclude).count(), 2);
}

#[test]
fn switches_share_state_and_toggle_time() {
    let name = model::builtin::builtin_library()
        .parts
        .iter()
        .find(|p| p.sim.as_ref().is_some_and(|m| m.can_toggle()))
        .unwrap()
        .name
        .clone();
    let (mut doc, ids) = two_of(&name);
    change(&mut doc, &ids, "Toggles at", Value::Si(Some(0.01)));
    let row = find(&mut doc, &ids, "Initial state").unwrap();
    let before = sims(&doc);
    change(&mut doc, &ids, "Initial state", another(&row));
    assert!(sims(&doc).iter().zip(&before).all(|(a, b)| a != b));
    change(&mut doc, &ids, "Initial state", row.first);
    change(&mut doc, &ids, "Toggles at", Value::Si(None));
    assert!(sims(&doc).iter().all(ComponentSim::is_default), "the part's defaults are no override");
}
