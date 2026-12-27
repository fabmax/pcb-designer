//! The properties of selected pins, pads, drawings and texts of a symbol or footprint,
//! one or several.

use editor_core::{Command, DocCore};
use model::*;
use view::item::{Elem, Item};
use view::props::elem::{form, set};
use view::props::{Editor, Row, Value};

use crate::props::another;

/// A library document with one symbol and one footprint, holding two of every kind of
/// element.
fn library() -> (DocCore, Vec<(Item, [Elem; 2])>) {
    let mut s = Symbol {
        id: Id::new(),
        name: "S".into(),
        category: String::new(),
        pins: Store::default(),
        graphics: Store::default(),
        texts: Store::default(),
        attribution: None,
    };
    let mut f = Footprint {
        id: Id::new(),
        name: "F".into(),
        category: String::new(),
        description: String::new(),
        pads: Store::default(),
        graphics: Store::default(),
        texts: Store::default(),
        attribution: None,
    };
    let drill = Size::square(mm(0.8));
    let round = PadShape::RoundRect { ratio: 0.2 };
    let pads = [(round, PadKind::Smd), (PadShape::Oval, PadKind::ThroughHole { drill })];
    let mut dashed = Shape::rect(Point::ZERO, Point::mm(4.0, 5.0), mm(0.2));
    *dashed.dash_mut() = Some(Dash::default());
    let shapes =
        [dashed, Shape::Circle { center: Point::ZERO, radius: mm(2.0), width: mm(0.1), fill: true, dash: None }];
    let mut pairs = Vec::new();
    let mut twice = |item, make: &mut dyn FnMut(usize) -> Elem| pairs.push((item, [make(0), make(1)]));
    let (sym, fp) = (Item::Symbol(s.id), Item::Footprint(f.id));
    twice(sym, &mut |i| {
        let id = Id::new();
        s.pins.insert(Pin {
            id,
            name: format!("P{i}"),
            pos: Point::mm(0.0, i as f64),
            direction: Angle::ZERO,
            length: mm(2.54),
            kind: PinKind::Input,
            show_name: true,
            show_pad: true,
        });
        Elem::Pin(id)
    });
    for (shape, kind) in pads {
        twice(fp, &mut |i| {
            let id = Id::new();
            f.pads.insert(Pad {
                id,
                name: format!("{i}"),
                pos: Point::mm(0.0, i as f64),
                rotation: Angle::ZERO,
                size: Size::new(mm(1.5), mm(1.6)),
                shape: shape.clone(),
                kind: kind.clone(),
                back: false,
                mask: true,
                paste: true,
                mask_margin: None,
                paste_margin: None,
            });
            Elem::Pad(id)
        });
    }
    for shape in shapes {
        twice(sym, &mut |_| {
            let g = SymbolGraphic::new(shape.clone());
            let id = g.id;
            s.graphics.insert(g);
            Elem::Graphic(id)
        });
        twice(fp, &mut |_| {
            let g = FootprintGraphic::new(FootprintLayer::Silkscreen, shape.clone());
            let id = g.id;
            f.graphics.insert(g);
            Elem::Graphic(id)
        });
    }
    let text = Text::new("a", Point::ZERO, mm(1.0));
    twice(sym, &mut |_| {
        let t = SymbolText::new(text.clone());
        let id = t.id;
        s.texts.insert(t);
        Elem::Text(id)
    });
    twice(fp, &mut |_| {
        let t = FootprintText::new(FootprintLayer::Silkscreen, text.clone());
        let id = t.id;
        f.texts.insert(t);
        Elem::Text(id)
    });
    let mut project = Project::new("lib");
    project.library.symbols.insert(s);
    project.library.footprints.insert(f);
    (DocCore::new(project), pairs)
}

fn labels(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|r| &*r.label).collect()
}

fn find(doc: &DocCore, item: Item, elems: &[Elem], label: &str) -> Option<Row> {
    form(doc, item, elems).into_iter().find(|r| r.label == label)
}

fn value(doc: &DocCore, item: Item, elems: &[Elem], label: &str) -> Option<Value> {
    find(doc, item, elems, label).unwrap_or_else(|| panic!("no {label} row")).value
}

fn change(doc: &mut DocCore, item: Item, elems: &[Elem], label: &str, value: Value) -> usize {
    let row = find(doc, item, elems, label).unwrap_or_else(|| panic!("no {label} row"));
    let commands: Vec<Command> = set(doc, item, elems, &row, &value).unwrap();
    let n = commands.len();
    if n > 0 {
        doc.execute_commands(commands).unwrap();
    }
    n
}

fn choice(s: &str) -> Value {
    Value::Choice(s.into())
}

/// Every property of every kind of element can be set on several at once, in one undo
/// step. The exceptions are listed here: a new property that isn't shared has to be added
/// to them on purpose.
#[test]
fn every_property_is_shared_and_set_on_all() {
    let (mut doc, pairs) = library();
    let mut tried = 0;
    for (item, elems) in pairs {
        let single = form(&doc, item, &elems[..1]);
        let several = form(&doc, item, &elems);
        for row in single.iter().filter(|r| r.editor != Editor::Info) {
            let label = &*row.label;
            let only_single = row.editor == Editor::Point || label == "Name";
            let shared = several.iter().find(|r| r.label == label);
            assert_eq!(shared.is_none(), only_single, "{:?}: {label}", elems[0]);
            let Some(shared) = shared else { continue };
            let new = another(shared);
            assert_eq!(change(&mut doc, item, &elems, label, new.clone()), 1, "{:?}: {label}", elems[0]);
            for e in elems {
                assert_eq!(value(&doc, item, &[e], label), Some(new.clone()), "{e:?}: {label}");
            }
            doc.undo();
            assert_eq!(form(&doc, item, &elems), several, "{:?}: {label} is one undo step", elems[0]);
            tried += 1;
        }
    }
    assert!(tried > 45, "{tried}");
}

/// The built-in item `name` in a document of its own.
fn builtin(symbol: bool, name: &str) -> (DocCore, Item) {
    let mut project = Project::new("lib");
    project.library = model::builtin::builtin_library();
    let item = if symbol {
        Item::Symbol(project.library.symbols.iter().find(|s| s.name == name).unwrap().id)
    } else {
        Item::Footprint(project.library.footprints.iter().find(|f| f.name == name).unwrap().id)
    };
    (DocCore::new(project), item)
}

fn footprint(doc: &DocCore, item: Item) -> &Footprint {
    let Item::Footprint(id) = item else { panic!() };
    doc.project().library.footprints.get(id).unwrap()
}

#[test]
fn pins_share_all_but_name_and_position() {
    let (mut doc, item) = builtin(true, "D flip-flop");
    let Item::Symbol(id) = item else { panic!() };
    let pins: Vec<Elem> = doc.project().library.symbols.get(id).unwrap().pins.iter().map(|p| Elem::Pin(p.id)).collect();
    let rows = form(&doc, item, &pins);
    assert_eq!(labels(&rows), ["Type", "Length", "Body side", "Show pin name", "Show pad name"]);
    assert_eq!(value(&doc, item, &pins, "Type"), None, "inputs and outputs: mixed");
    assert_eq!(change(&mut doc, item, &pins, "Type", choice("Passive")), 1);
    assert_eq!(value(&doc, item, &pins, "Type"), Some(choice("Passive")));
    assert_eq!(change(&mut doc, item, &pins, "Type", choice("Passive")), 0, "nothing changes");
}

#[test]
fn a_pin_keeps_a_name_of_its_own() {
    let (mut doc, pairs) = library();
    let (item, [a, b]) = pairs[0];
    let name = |doc: &DocCore, e| value(doc, item, &[e], "Name");
    let text = |s: &str| Value::Text(s.into());
    change(&mut doc, item, &[a], "Name", text(" P1 "));
    assert_ne!(name(&doc, a), name(&doc, b), "a taken name gets a number");
    assert_eq!(change(&mut doc, item, &[b], "Name", text("P1")), 0, "its own name isn't taken");
    assert_eq!(change(&mut doc, item, &[b], "Name", text("  ")), 0, "not empty");
}

#[test]
fn pads_share_all_but_name_and_position() {
    let (mut doc, item) = builtin(false, "DIP-8_W7.62mm");
    let before = footprint(&doc, item).clone();
    let pads: Vec<Elem> = before.pads.iter().map(|p| Elem::Pad(p.id)).collect();
    let want = ["Shape", "Size", "Type", "Drill", "Solder mask", "Mask margin", "Rotation"];
    assert_eq!(labels(&form(&doc, item, &pads)), want, "no back side or paste for through-hole pads");

    // Made circles, then rounded rectangles: they share a corner ratio.
    change(&mut doc, item, &pads, "Shape", choice("Circle"));
    assert!(find(&doc, item, &pads, "Corner ratio").is_none());
    change(&mut doc, item, &pads, "Shape", choice("Rounded rectangle"));
    assert_eq!(value(&doc, item, &pads, "Corner ratio"), Some(Value::Number(0.25)));
    change(&mut doc, item, &pads[..1], "Corner ratio", Value::Number(0.1));
    change(&mut doc, item, &pads, "Shape", choice("Rounded rectangle"));
    assert_eq!(value(&doc, item, &pads[..1], "Corner ratio"), Some(Value::Number(0.1)), "keeps its corners");

    // Made SMD: no drill, but a back side and paste. A new hole leaves a ring.
    change(&mut doc, item, &pads, "Type", choice("SMD"));
    let rows = form(&doc, item, &pads);
    assert!(["Back side", "Solder paste"].iter().all(|l| labels(&rows).contains(l)));
    assert!(!labels(&rows).contains(&"Drill"));
    change(&mut doc, item, &pads, "Type", choice("Through hole"));
    assert!(footprint(&doc, item).pads.iter().all(|p| p.kind.drill().unwrap().w < p.size.w.min(p.size.h)));

    // A margin of their own, only while the mask opens; and back to the rule.
    change(&mut doc, item, &pads, "Mask margin", Value::Rule(Some(mm(0.2))));
    assert!(footprint(&doc, item).pads.iter().all(|p| p.mask_margin == Some(mm(0.2))));
    change(&mut doc, item, &pads, "Mask margin", Value::Rule(None));
    change(&mut doc, item, &pads, "Solder mask", Value::Flag(false));
    assert!(find(&doc, item, &pads, "Mask margin").is_none());

    for (a, b) in before.pads.iter().zip(footprint(&doc, item).pads.iter()) {
        assert_eq!((&a.name, a.pos), (&b.name, b.pos));
    }
}

#[test]
fn width_and_height_are_mixed_and_set_by_themselves() {
    let (mut doc, pairs) = library();
    let (item, pads) = pairs[1];
    let size = |w: Option<f64>, h: Option<f64>| Value::Size { w: w.map(mm), h: h.map(mm) };
    change(&mut doc, item, &pads[..1], "Size", size(Some(3.0), None));
    assert_eq!(value(&doc, item, &pads, "Size"), Some(size(None, Some(1.6))), "one height, two widths");
    change(&mut doc, item, &pads, "Size", size(None, Some(2.0)));
    assert_eq!(value(&doc, item, &pads[..1], "Size"), Some(size(Some(3.0), Some(2.0))));
    assert_eq!(value(&doc, item, &pads[1..], "Size"), Some(size(Some(1.5), Some(2.0))), "keeps its width");

    // A circle stays round, whichever is set.
    change(&mut doc, item, &pads, "Shape", choice("Circle"));
    change(&mut doc, item, &pads, "Size", size(None, Some(2.5)));
    assert_eq!(value(&doc, item, &pads, "Size"), Some(size(Some(2.5), Some(2.5))));
}

#[test]
fn different_elements_share_what_both_have() {
    let (mut doc, item) = builtin(false, "DIP-8_W7.62mm");
    let f = footprint(&doc, item);
    let (g, t) = (f.graphics.iter().next().unwrap().id, f.texts.iter().next().unwrap().id);
    let elems = [Elem::Graphic(g), Elem::Text(t)];
    assert_eq!(labels(&form(&doc, item, &elems)), ["Layer", "Back side"]);
    change(&mut doc, item, &elems, "Layer", choice("Fabrication"));
    let f = footprint(&doc, item);
    assert_eq!(f.graphics.get(g).unwrap().layer, FootprintLayer::Fabrication);
    assert_eq!(f.texts.get(t).unwrap().layer, FootprintLayer::Fabrication);
}
