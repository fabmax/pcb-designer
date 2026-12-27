//! The properties of the elements of a library symbol or footprint: pins, pads, drawings
//! and texts, as rows like those of a project's objects.

use super::*;
use crate::item::Item;

/// Pin types by name, in the order menus show them.
pub const PIN_KINDS: [(PinKind, &str); 9] = [
    (PinKind::Passive, "Passive"),
    (PinKind::Input, "Input"),
    (PinKind::Output, "Output"),
    (PinKind::Bidirectional, "Bidirectional"),
    (PinKind::TriState, "Tri-state"),
    (PinKind::PowerIn, "Power in"),
    (PinKind::PowerOut, "Power out"),
    (PinKind::OpenCollector, "Open collector"),
    (PinKind::NotConnected, "Not connected"),
];

/// A footprint's layers by name.
pub const LAYERS: [(FootprintLayer, &str); 6] = [
    (FootprintLayer::Silkscreen, "Silkscreen"),
    (FootprintLayer::Fabrication, "Fabrication"),
    (FootprintLayer::Courtyard, "Courtyard"),
    (FootprintLayer::Copper, "Copper"),
    (FootprintLayer::SolderMask, "Solder mask"),
    (FootprintLayer::SolderPaste, "Solder paste"),
];

/// Where the symbol's body is, seen from a pin's connection point.
pub const PIN_SIDES: [&str; 4] = ["Right", "Up", "Left", "Down"];

/// The shapes a pad can be given; a new rounded rectangle has this corner ratio.
pub const PAD_SHAPES: [(PadShape, &str); 4] = [
    (PadShape::Circle, "Circle"),
    (PadShape::Rect, "Rectangle"),
    (PadShape::RoundRect { ratio: 0.25 }, "Rounded rectangle"),
    (PadShape::Oval, "Oval"),
];

/// Smallest pad and drill.
const MIN_PAD: Coord = 10_000;
/// Mask and paste openings can be smaller than the pad.
const MIN_MARGIN: Coord = -10_000_000;

/// The types a pad of this `kind` and `size` can be given: a hole keeps its drill, a new
/// one gets one that leaves a ring.
pub fn pad_kinds(kind: &PadKind, size: Size) -> [(PadKind, &'static str); 3] {
    let drill = kind.drill().unwrap_or_else(|| Size::square(mm(1.0).min(size.w.min(size.h) * 6 / 10)));
    [
        (PadKind::Smd, "SMD"),
        (PadKind::ThroughHole { drill }, "Through hole"),
        (PadKind::NonPlatedHole { drill }, "Hole (non-plated)"),
    ]
}

fn shape_key(s: &PadShape) -> &'static str {
    match s {
        PadShape::Circle => "Circle",
        PadShape::Rect => "Rectangle",
        PadShape::RoundRect { .. } => "Rounded rectangle",
        PadShape::Oval => "Oval",
        // Shown, but not one of the choices.
        PadShape::Polygon { .. } => "Custom outline",
    }
}

fn options<T: Clone>(list: &[(T, &str)]) -> Vec<(String, String, T)> {
    list.iter().map(|(t, name)| (name.to_string(), name.to_string(), t.clone())).collect()
}

fn key_of<T: PartialEq>(list: &[(T, &str)], value: &T) -> String {
    list.iter().find(|(t, _)| t == value).map_or(String::new(), |(_, name)| name.to_string())
}

/// The properties to show for the elements `elems` of `item`, a symbol or footprint in
/// the library of `doc`; see [`super::form`].
pub fn form(doc: &DocCore, item: Item, elems: &[Elem]) -> Vec<Row> {
    let scope = Scope::new(doc, &[]);
    shared(elems, |e| scope.elem_rows(item, e))
}

/// Set the property `row` of all of `elems` to `value`; see [`super::set`].
pub fn set(doc: &DocCore, item: Item, elems: &[Elem], row: &Row, value: &Value) -> Result<Vec<Command>, String> {
    let scope = Scope::new(doc, &[]);
    Edits::collect(doc, elems.iter().map(|&e| scope.elem_rows(item, e)), row, value)
}

/// A setter changing the element `$id` in the list `$list` of the symbol or footprint
/// `$owner`.
macro_rules! on_elem {
    ($kind:ident $owner:expr, $list:ident $id:expr, |$o:ident, $v:ident $(: $t:ty)?| $body:expr) => {{
        let (owner, id) = (ObjectId::$kind($owner), $id);
        move |e: &mut Edits, $v $(: $t)?| {
            if let Some(Object::$kind(owner)) = e.get(owner)
                && let Some($o) = owner.$list.get_mut(id)
            {
                $body;
            }
        }
    }};
}

impl Scope<'_> {
    fn elem_rows(&self, item: Item, e: Elem) -> Vec<Own> {
        let mut r = Rows { scope: self, section: Section::Main, out: Vec::new() };
        r.elem(item, e);
        r.out
    }
}

impl Rows<'_> {
    fn elem(&mut self, item: Item, e: Elem) -> Option<()> {
        let lib = &self.scope.project.library;
        match item {
            Item::Symbol(owner) => {
                let s = lib.symbols.get(owner)?;
                match e {
                    Elem::Pin(id) => self.pin(owner, s.pins.get(id)?),
                    Elem::Graphic(id) => {
                        let edit = on_elem!(LibSymbol owner, graphics id, |g, f: &dyn Fn(&mut Shape)| f(&mut g.shape));
                        self.drawing(&s.graphics.get(id)?.shape, edit);
                    }
                    Elem::Text(id) => {
                        let edit = on_elem!(LibSymbol owner, texts id, |t, f: &dyn Fn(&mut Text)| f(&mut t.text));
                        self.lib_text(&s.texts.get(id)?.text, edit);
                    }
                    Elem::Pad(_) => {}
                }
            }
            Item::Footprint(owner) => {
                let f = lib.footprints.get(owner)?;
                match e {
                    Elem::Pad(id) => self.pad(owner, f.pads.get(id)?),
                    Elem::Graphic(id) => {
                        let g = f.graphics.get(id)?;
                        self.footprint_layer(g.layer, on_elem!(LibFootprint owner, graphics id, |g, v| g.layer = v));
                        self.flag("Back side", g.back, on_elem!(LibFootprint owner, graphics id, |g, v| g.back = v));
                        let edit =
                            on_elem!(LibFootprint owner, graphics id, |g, f: &dyn Fn(&mut Shape)| f(&mut g.shape));
                        self.drawing(&g.shape, edit);
                    }
                    Elem::Text(id) => {
                        let t = f.texts.get(id)?;
                        self.footprint_layer(t.layer, on_elem!(LibFootprint owner, texts id, |t, v| t.layer = v));
                        self.flag("Back side", t.back, on_elem!(LibFootprint owner, texts id, |t, v| t.back = v));
                        let edit = on_elem!(LibFootprint owner, texts id, |t, f: &dyn Fn(&mut Text)| f(&mut t.text));
                        self.lib_text(&t.text, edit);
                    }
                    Elem::Pin(_) => {}
                }
            }
        }
        Some(())
    }

    fn pin(&mut self, owner: Id, p: &Pin) {
        let id = p.id;
        // Names are unique within the symbol: a taken one gets a number.
        let rename = move |e: &mut Edits, v: String| {
            let v = v.trim();
            if let Some(Object::LibSymbol(s)) = e.get(ObjectId::LibSymbol(owner))
                && !v.is_empty()
                && s.pins.get(id).is_some_and(|p| p.name != v)
            {
                let name = s.unique_pin_name(v);
                if let Some(p) = s.pins.get_mut(id) {
                    p.name = name;
                }
            }
        };
        self.text("Name", &p.name, rename).single();
        let set = on_elem!(LibSymbol owner, pins id, |p, v| p.kind = v);
        self.choice("Type", key_of(&PIN_KINDS, &p.kind), options(&PIN_KINDS), set);
        self.point("Position", p.pos, on_elem!(LibSymbol owner, pins id, |p, v| p.pos = v));
        self.length("Length", p.length, 0, on_elem!(LibSymbol owner, pins id, |p, v| p.length = v));
        let set = on_elem!(LibSymbol owner, pins id, |p, v| p.direction = v);
        self.angle(p.direction, Editor::Turns(PIN_SIDES), set).row.label = "Body side".into();
        self.flag("Show pin name", p.show_name, on_elem!(LibSymbol owner, pins id, |p, v| p.show_name = v));
        self.flag("Show pad name", p.show_pad, on_elem!(LibSymbol owner, pins id, |p, v| p.show_pad = v));
    }

    fn pad(&mut self, owner: Id, p: &Pad) {
        let id = p.id;
        let rules = &self.scope.project.board.rules;
        // Identifies the pad (though several may have the same name, e.g. thermal vias).
        self.text("Name", &p.name, on_elem!(LibFootprint owner, pads id, |p, v| p.name = v)).single();
        self.point("Position", p.pos, on_elem!(LibFootprint owner, pads id, |p, v| p.pos = v));

        let set = on_elem!(LibFootprint owner, pads id, |p, v: PadShape| {
            // A rounded rectangle among others keeps its corners.
            if shape_key(&v) != shape_key(&p.shape) {
                p.shape = v;
            }
        });
        self.choice("Shape", shape_key(&p.shape).into(), options(&PAD_SHAPES), set);
        if let PadShape::RoundRect { ratio } = p.shape {
            let editor = Editor::Number { max: 0.5, decimals: 3, speed: 0.01, suffix: "" };
            let set = on_elem!(LibFootprint owner, pads id, |p, v: f64| {
                if let PadShape::RoundRect { ratio } = &mut p.shape {
                    *ratio = v.clamp(0.0, 0.5);
                }
            });
            self.number("Corner ratio", ratio, editor, set);
        }
        let set = on_elem!(LibFootprint owner, pads id, |p, v: (Option<Coord>, Option<Coord>)| {
            let v = if p.shape == PadShape::Circle { (v.0.or(v.1), v.0.or(v.1)) } else { v };
            resize(&mut p.size, v);
        });
        self.size("Size", p.size, MIN_PAD, set);

        let kinds = pad_kinds(&p.kind, p.size);
        let set = on_elem!(LibFootprint owner, pads id, |p, v| p.kind = v);
        self.choice("Type", key_of(&kinds, &p.kind), options(&kinds), set);
        if let Some(drill) = p.kind.drill() {
            let set = on_elem!(LibFootprint owner, pads id, |p, v| {
                if let PadKind::ThroughHole { drill } | PadKind::NonPlatedHole { drill } = &mut p.kind {
                    resize(drill, v);
                }
            });
            self.size("Drill", drill, MIN_PAD, set).tip("Equal width and height: a round hole; else a slot");
        }
        let smd = p.kind == PadKind::Smd;
        if smd {
            self.flag("Back side", p.back, on_elem!(LibFootprint owner, pads id, |p, v| p.back = v))
                .tip("On the footprint's other side (card edge fingers)");
        }

        const RULE_TIP: &str = "The board's design rule; placed on a board, that board's rule applies";
        self.flag("Solder mask", p.mask, on_elem!(LibFootprint owner, pads id, |p, v| p.mask = v))
            .tip("The solder mask opens over the pad");
        if p.mask {
            let set = on_elem!(LibFootprint owner, pads id, |p, v| p.mask_margin = v);
            self.rule("Mask margin", p.mask_margin, rules.mask_expansion, MIN_MARGIN, set).tip(RULE_TIP);
        }
        if smd {
            self.flag("Solder paste", p.paste, on_elem!(LibFootprint owner, pads id, |p, v| p.paste = v))
                .tip("Off for test points and fiducials");
            if p.paste {
                let set = on_elem!(LibFootprint owner, pads id, |p, v| p.paste_margin = v);
                self.rule("Paste margin", p.paste_margin, rules.paste_margin, MIN_MARGIN, set).tip(RULE_TIP);
            }
        }
        self.angle(p.rotation, Editor::Angle, on_elem!(LibFootprint owner, pads id, |p, v| p.rotation = v));
    }

    fn footprint_layer(&mut self, layer: FootprintLayer, set: impl Fn(&mut Edits, FootprintLayer) + 'static) {
        self.choice("Layer", key_of(&LAYERS, &layer), options(&LAYERS), set);
    }

    /// A shape with its geometry, which is only its own.
    fn drawing(&mut self, shape: &Shape, edit: impl Fn(&mut Edits, &dyn Fn(&mut Shape)) + Clone + 'static) {
        match shape {
            Shape::Line { a, b, .. } | Shape::Rect { a, b, .. } => {
                let set = edit.clone();
                self.point("Start", *a, move |e, v| {
                    set(e, &|s| {
                        if let Shape::Line { a, .. } | Shape::Rect { a, .. } = s {
                            *a = v;
                        }
                    })
                });
                let set = edit.clone();
                self.point("End", *b, move |e, v| {
                    set(e, &|s| {
                        if let Shape::Line { b, .. } | Shape::Rect { b, .. } = s {
                            *b = v;
                        }
                    })
                });
            }
            Shape::Circle { center, radius, .. } | Shape::Arc { center, radius, .. } => {
                let set = edit.clone();
                self.point("Center", *center, move |e, v| {
                    set(e, &|s| {
                        if let Shape::Circle { center, .. } | Shape::Arc { center, .. } = s {
                            *center = v;
                        }
                    })
                });
                let set = edit.clone();
                self.length("Radius", *radius, 0, move |e, v| {
                    set(e, &|s| {
                        if let Shape::Circle { radius, .. } | Shape::Arc { radius, .. } = s {
                            *radius = v;
                        }
                    })
                });
            }
            Shape::Polygon { points, .. } => self.info("Points", Value::Text(points.len().to_string())),
        }
        self.shape(shape, edit);
    }

    fn lib_text(&mut self, t: &Text, edit: impl Fn(&mut Edits, &dyn Fn(&mut Text)) + Clone + 'static) {
        let set = edit.clone();
        self.text("Text", &t.text, move |e, v| set(e, &|t| t.text = v.clone()));
        let set = edit.clone();
        self.length("Size", t.size, MIN_TEXT, move |e, v| set(e, &|t| t.size = v));
        let set = edit.clone();
        self.flag("Bold", t.bold, move |e, v| set(e, &|t| t.bold = v));
        let set = edit.clone();
        self.point("Position", t.pos, move |e, v| set(e, &|t| t.pos = v));
        let set = edit.clone();
        self.angle(t.rotation, Editor::Turns(DEGREES), move |e, v| set(e, &|t| t.rotation = v));
        let aligns = [(HAlign::Left, "Left"), (HAlign::Center, "Center"), (HAlign::Right, "Right")];
        self.choice("Alignment", key_of(&aligns, &t.halign), options(&aligns), move |e, v| edit(e, &|t| t.halign = v));
    }
}

fn resize(size: &mut Size, (w, h): (Option<Coord>, Option<Coord>)) {
    size.w = w.unwrap_or(size.w);
    size.h = h.unwrap_or(size.h);
}
