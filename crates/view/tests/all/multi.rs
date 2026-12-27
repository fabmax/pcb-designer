//! Editing the properties several selected objects share (Properties panel).

use model::*;
use view::Document;
use view::demo::demo_project;
use view::multi::{PartValue, Prop, Value, any_locked_footprint, parts, set_all, set_parts, shared};

fn value(doc: &Document, ids: &[ObjectId], prop: Prop) -> Option<Option<Value>> {
    shared(doc.project(), ids).into_iter().find(|s| s.prop == prop).map(|s| s.value)
}

#[test]
fn tracks_share_their_width_and_take_a_new_one_in_one_step() {
    let mut doc = Document::new(demo_project());
    let tracks: Vec<Id> = doc.project().board.tracks.iter().map(|t| t.id).take(3).collect();
    assert!(tracks.len() >= 2);
    let ids: Vec<ObjectId> = tracks.iter().map(|&t| ObjectId::Track(t)).collect();
    // One wider: the width differs, the rest is shared.
    let mut t = doc.project().board.tracks.get(tracks[0]).unwrap().clone();
    t.width += mm(0.1);
    doc.execute(editor_core::Command::Update { objects: vec![Object::Track(t)] }).unwrap();
    assert_eq!(value(&doc, &ids, Prop::Width), Some(None), "differs");
    assert_eq!(value(&doc, &ids, Prop::Locked), Some(Some(Value::Flag(false))));
    assert!(value(&doc, &ids, Prop::CopperLayer).is_some());
    assert_eq!(value(&doc, &ids, Prop::ViaDiameter), None, "tracks have no via size");

    let cmd = set_all(doc.project(), &ids, Prop::Width, Value::Length(mm(0.6))).unwrap();
    doc.execute(cmd).unwrap();
    assert!(tracks.iter().all(|&t| doc.project().board.tracks.get(t).unwrap().width == mm(0.6)));
    assert_eq!(value(&doc, &ids, Prop::Width), Some(Some(Value::Length(mm(0.6)))));
    // Nothing to change: no command.
    assert!(set_all(doc.project(), &ids, Prop::Width, Value::Length(mm(0.6))).is_none());
    doc.undo();
    assert_eq!(value(&doc, &ids, Prop::Width), Some(None), "one undo step");
}

#[test]
fn tracks_vias_and_parts_share_locked_but_no_position() {
    let mut doc = Document::new(demo_project());
    let b = &doc.project().board;
    let fp = b.footprints.iter().next().unwrap().id;
    let mut ids = vec![ObjectId::Track(b.tracks.iter().next().unwrap().id), ObjectId::Footprint(fp)];
    // Its reference text rides along with the footprint: it doesn't count.
    let field = b.fields.iter().find(|f| f.footprint == fp).unwrap().id;
    ids.push(ObjectId::FootprintField(field));
    let props: Vec<Prop> = shared(doc.project(), &ids).into_iter().map(|s| s.prop).collect();
    assert_eq!(props, [Prop::Locked]);

    doc.execute(set_all(doc.project(), &ids, Prop::Locked, Value::Flag(true)).unwrap()).unwrap();
    assert_eq!(value(&doc, &ids, Prop::Locked), Some(Some(Value::Flag(true))));
    assert!(any_locked_footprint(doc.project(), &ids));
}

#[test]
fn texts_of_several_parts_share_size_and_visibility() {
    let mut doc = Document::new(demo_project());
    let ids: Vec<ObjectId> = doc.project().board.fields.iter().map(|f| ObjectId::FootprintField(f.id)).collect();
    assert!(ids.len() > 2);
    let props: Vec<Prop> = shared(doc.project(), &ids).into_iter().map(|s| s.prop).collect();
    assert_eq!(props, [Prop::TextSize, Prop::TextBold, Prop::Visible]);
    doc.execute(set_all(doc.project(), &ids, Prop::Visible, Value::Flag(false)).unwrap()).unwrap();
    assert!(doc.project().board.fields.iter().all(|f| f.hidden));
}

#[test]
fn via_sizes_keep_a_ring() {
    let mut doc = Document::new(Project::new("T"));
    for x in [0.0, 5.0] {
        let cmd = editor_core::Command::AddVia {
            pos: Point::mm(x, 0.0),
            diameter: Some(mm(0.6)),
            drill: Some(mm(0.3)),
            span: None,
        };
        doc.execute(cmd).unwrap();
    }
    let ids: Vec<ObjectId> = doc.project().board.vias.iter().map(|v| ObjectId::Via(v.id)).collect();
    doc.execute(set_all(doc.project(), &ids, Prop::ViaDrill, Value::Length(mm(1.0))).unwrap()).unwrap();
    assert!(doc.project().board.vias.iter().all(|v| v.drill == mm(0.55)));
}

/// Drawings share width, layer and line style; filled only when all can fill, dash
/// lengths only when all are dashed. The board outline keeps its layer.
#[test]
fn drawings_share_width_layer_fill_and_line_style() {
    let mut doc = Document::new(Project::new("T"));
    let silk = LayerId::TOP_SILK;
    let graphic = |layer, shape| BoardGraphic { id: Id::new(), layer, shape };
    let rect = graphic(
        silk,
        Shape::Rect { a: Point::ZERO, b: Point::mm(2.0, 1.0), width: mm(0.15), fill: false, dash: None, radius: 0 },
    );
    let circle = graphic(
        silk,
        Shape::Circle { center: Point::mm(5.0, 0.0), radius: mm(1.0), width: mm(0.15), fill: true, dash: None },
    );
    let line = graphic(silk, Shape::line(Point::ZERO, Point::mm(3.0, 0.0), mm(0.2)));
    let outline = graphic(LayerId::OUTLINE, Shape::rect(Point::ZERO, Point::mm(10.0, 10.0), mm(0.1)));
    let objects = [&rect, &circle, &line, &outline].map(|g| Object::BoardGraphic(g.clone())).to_vec();
    doc.execute(editor_core::Command::Insert { objects }).unwrap();
    let id = |g: &BoardGraphic| ObjectId::BoardGraphic(g.id);

    let shapes = [id(&rect), id(&circle)];
    assert_eq!(value(&doc, &shapes, Prop::Width), Some(Some(Value::Length(mm(0.15)))));
    assert_eq!(value(&doc, &shapes, Prop::Filled), Some(None), "mixed");
    assert_eq!(value(&doc, &shapes, Prop::Layer), Some(Some(Value::Layer(silk))));
    assert_eq!(value(&doc, &shapes, Prop::Dashed), None, "a filled one is solid");
    // Unfilled, both can be dashed; then their dash lengths show.
    doc.execute(set_all(doc.project(), &shapes, Prop::Filled, Value::Flag(false)).unwrap()).unwrap();
    assert_eq!(value(&doc, &shapes, Prop::Dashed), Some(Some(Value::Flag(false))));
    assert_eq!(value(&doc, &shapes, Prop::DashLength), None);
    doc.execute(set_all(doc.project(), &shapes, Prop::Dashed, Value::Flag(true)).unwrap()).unwrap();
    doc.execute(set_all(doc.project(), &shapes, Prop::GapLength, Value::Length(mm(0.3))).unwrap()).unwrap();
    let gap = |g: &BoardGraphic| doc.project().board.graphics.get(g.id).unwrap().shape.dash().unwrap().gap;
    assert_eq!((gap(&rect), gap(&circle)), (mm(0.3), mm(0.3)));
    assert_eq!(value(&doc, &shapes, Prop::DashLength), Some(Some(Value::Length(Dash::default().dash))));

    // Rectangles have a corner radius; with a circle there's none to share.
    assert_eq!(value(&doc, &shapes, Prop::CornerRadius), None);
    let rects = [id(&rect)];
    doc.execute(set_all(doc.project(), &rects, Prop::CornerRadius, Value::Length(mm(0.4))).unwrap()).unwrap();
    assert_eq!(value(&doc, &rects, Prop::CornerRadius), Some(Some(Value::Length(mm(0.4)))));

    // A line can't fill: no Filled row with it, but the rest.
    let with_line = [id(&rect), id(&line)];
    assert_eq!(value(&doc, &with_line, Prop::Filled), None);
    assert_eq!(value(&doc, &with_line, Prop::Width), Some(None));
    doc.execute(set_all(doc.project(), &with_line, Prop::Layer, Value::Layer(LayerId::BOTTOM_SILK)).unwrap()).unwrap();
    assert_eq!(value(&doc, &with_line, Prop::Layer), Some(Some(Value::Layer(LayerId::BOTTOM_SILK))));
    // With the outline selected there's no Layer row.
    assert_eq!(value(&doc, &[id(&rect), id(&outline)], Prop::Layer), None);
    // The outline has a width like the rest.
    assert!(value(&doc, &[id(&rect), id(&outline)], Prop::Width).is_some());
}

// ---- Parts: value, footprint variant, do not populate

fn amp() -> Document {
    Document::new(view::demo::Example::Amp.project())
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

#[test]
fn resistors_take_a_value_and_footprint_together() {
    let mut doc = amp();
    let refs = ["R1", "R2", "R3"];
    let ids = symbols(&doc, &refs);
    let p = parts(doc.project(), &ids).unwrap();
    assert!(p.only_parts);
    assert_eq!(p.components.len(), 3);
    assert_eq!(p.value, None, "mixed");
    assert_eq!(p.dnp, Some(Some(false)));
    assert!(p.footprints.iter().any(|n| n == "1206"));

    doc.execute(set_parts(doc.project(), &ids, &PartValue::Value("10k".into())).unwrap()).unwrap();
    assert!(refs.iter().all(|r| component(&doc, r).value == "10k"));
    assert_eq!(parts(doc.project(), &ids).unwrap().value.as_deref(), Some("10k"));
    assert!(set_parts(doc.project(), &ids, &PartValue::Value("10k".into())).is_none(), "nothing changes");
    doc.undo();
    assert_eq!(parts(doc.project(), &ids).unwrap().value, None, "one undo step");

    // The same from the footprints; the board follows.
    let on_board = footprints(&doc, &refs);
    doc.execute(set_parts(doc.project(), &on_board, &PartValue::Footprint("1206".into())).unwrap()).unwrap();
    assert_eq!(parts(doc.project(), &ids).unwrap().footprint.as_deref(), Some("1206"));
    for r in refs {
        let c = component(&doc, r);
        let part = doc.project().library.parts.get(c.part).unwrap();
        assert_eq!(part.variant(c.variant).unwrap().name, "1206");
        assert_eq!(doc.project().board.footprints.iter().filter(|f| f.component == c.id).count(), 1);
    }
    doc.execute(set_parts(doc.project(), &ids[..1], &PartValue::Dnp(true)).unwrap()).unwrap();
    assert_eq!(parts(doc.project(), &ids).unwrap().dnp, Some(None), "mixed");
}

#[test]
fn different_parts_share_the_footprints_of_the_same_name() {
    let mut doc = amp();
    let ids = symbols(&doc, &["R1", "C1"]);
    let p = parts(doc.project(), &ids).unwrap();
    assert_eq!(p.footprints, ["0603", "0402", "0805", "1206"]);
    doc.execute(set_parts(doc.project(), &ids, &PartValue::Footprint("0402".into())).unwrap()).unwrap();
    assert_eq!(parts(doc.project(), &ids).unwrap().footprint.as_deref(), Some("0402"));
    // Nothing in common.
    assert!(parts(doc.project(), &symbols(&doc, &["R1", "Q1"])).unwrap().footprints.is_empty());

    // With a wire selected too the parts still have theirs, but not everything selected.
    let mut mixed = ids;
    mixed.push(ObjectId::Wire(doc.project().schematic.wires.iter().next().unwrap().id));
    let p = parts(doc.project(), &mixed).unwrap();
    assert!(!p.only_parts && p.components.len() == 2);
    assert!(parts(doc.project(), &mixed[2..]).is_none(), "a wire alone has no part");
}

// ---- Library elements (symbol and footprint editors)

use view::item::{Content, Elem};
use view::multi::{PadShapeKind, PadType, set_elems, shared_elems};

fn elem_value(c: &Content, elems: &[Elem], prop: Prop) -> Option<Option<Value>> {
    shared_elems(c, elems).into_iter().find(|s| s.prop == prop).map(|s| s.value)
}

fn builtin_content(symbol: bool, name: &str) -> Content {
    let lib = model::builtin::builtin_library();
    if symbol {
        Content::Symbol(lib.symbols.iter().find(|s| s.name == name).unwrap().clone())
    } else {
        Content::Footprint(lib.footprints.iter().find(|f| f.name == name).unwrap().clone())
    }
}

#[test]
fn pins_share_type_length_and_shown_names() {
    let mut c = builtin_content(true, "D flip-flop");
    let Content::Symbol(s) = &c else { panic!() };
    let pins: Vec<Elem> = s.pins.iter().map(|p| Elem::Pin(p.id)).collect();
    let props: Vec<Prop> = shared_elems(&c, &pins).iter().map(|s| s.prop).collect();
    assert_eq!(props, [Prop::PinType, Prop::PinLength, Prop::ShowPinName, Prop::ShowPadName]);
    assert_eq!(elem_value(&c, &pins, Prop::PinType), Some(None), "inputs and outputs: mixed");
    assert!(set_elems(&mut c, &pins, Prop::PinType, Value::PinKind(PinKind::Passive)));
    assert!(set_elems(&mut c, &pins, Prop::ShowPadName, Value::Flag(false)));
    assert_eq!(elem_value(&c, &pins, Prop::PinType), Some(Some(Value::PinKind(PinKind::Passive))));
    let Content::Symbol(s) = &c else { panic!() };
    assert!(s.pins.iter().all(|p| !p.show_pad));
    assert!(!set_elems(&mut c, &pins, Prop::ShowPadName, Value::Flag(false)), "nothing changes");
}

#[test]
fn pads_share_all_but_name_and_position() {
    let mut c = builtin_content(false, "DIP-8_W7.62mm");
    let Content::Footprint(f) = &c else { panic!() };
    let pads: Vec<Elem> = f.pads.iter().map(|p| Elem::Pad(p.id)).collect();
    let props: Vec<Prop> = shared_elems(&c, &pads).iter().map(|s| s.prop).collect();
    assert_eq!(
        props,
        [
            Prop::PadShape,
            Prop::PadWidth,
            Prop::PadHeight,
            Prop::PadType,
            Prop::DrillWidth,
            Prop::DrillHeight,
            Prop::Rotation
        ],
        "no back side for through-hole pads"
    );
    // Made circles, then rounded rectangles: they share a corner ratio.
    assert!(set_elems(&mut c, &pads, Prop::PadShape, Value::PadShape(PadShapeKind::Circle)));
    assert_eq!(elem_value(&c, &pads, Prop::CornerRatio), None);
    assert!(set_elems(&mut c, &pads, Prop::PadShape, Value::PadShape(PadShapeKind::RoundRect)));
    assert_eq!(elem_value(&c, &pads, Prop::CornerRatio), Some(Some(Value::Ratio(0.25))));
    assert!(set_elems(&mut c, &pads, Prop::CornerRatio, Value::Ratio(0.1)));
    assert_eq!(elem_value(&c, &pads, Prop::CornerRatio), Some(Some(Value::Ratio(0.1))));
    assert!(set_elems(&mut c, &pads, Prop::DrillWidth, Value::Length(mm(1.1))));
    assert_eq!(elem_value(&c, &pads, Prop::DrillWidth), Some(Some(Value::Length(mm(1.1)))));
    // Made SMD: no drill, a back side.
    assert!(set_elems(&mut c, &pads, Prop::PadType, Value::PadType(PadType::Smd)));
    assert_eq!(elem_value(&c, &pads, Prop::DrillWidth), None);
    assert_eq!(elem_value(&c, &pads, Prop::Back), Some(Some(Value::Flag(false))));
    // Names and positions stay.
    let (Content::Footprint(before), Content::Footprint(after)) = (builtin_content(false, "DIP-8_W7.62mm"), &c) else {
        panic!()
    };
    for (a, b) in before.pads.iter().zip(after.pads.iter()) {
        assert_eq!((&a.name, a.pos), (&b.name, b.pos));
    }
}

#[test]
fn footprint_drawings_share_layer_and_line_style() {
    let mut c = builtin_content(false, "DIP-8_W7.62mm");
    let Content::Footprint(f) = &c else { panic!() };
    let silk: Vec<Elem> =
        f.graphics.iter().filter(|g| g.layer == FootprintLayer::Silkscreen).map(|g| Elem::Graphic(g.id)).collect();
    assert!(silk.len() >= 2);
    assert_eq!(
        elem_value(&c, &silk, Prop::FootprintLayer),
        Some(Some(Value::FootprintLayer(FootprintLayer::Silkscreen)))
    );
    assert!(set_elems(&mut c, &silk, Prop::Width, Value::Length(mm(0.2))));
    assert!(set_elems(&mut c, &silk, Prop::FootprintLayer, Value::FootprintLayer(FootprintLayer::Fabrication)));
    assert_eq!(elem_value(&c, &silk, Prop::Width), Some(Some(Value::Length(mm(0.2)))));
    let Content::Footprint(f) = &c else { panic!() };
    assert!(
        silk.iter()
            .all(|e| matches!(e, Elem::Graphic(i) if f.graphics.get(*i).unwrap().layer == FootprintLayer::Fabrication))
    );
}
