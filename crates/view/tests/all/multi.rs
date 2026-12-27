//! Editing the properties several elements of a symbol or footprint share.

use model::*;
use view::item::{Content, Elem};
use view::multi::{PadShapeKind, PadType, Prop, Value, set_elems, shared_elems};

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
