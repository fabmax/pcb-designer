//! Editing several selected objects at once (the Properties panel): the properties all of
//! them have, their shared value (or none when they differ), and one command setting it
//! on all of them. The same for elements of a library symbol or footprint
//! ([`shared_elems`], [`set_elems`]): pins, pads, drawings and texts.
//!
//! Positions are left out on purpose: one position for several objects would stack them.
//! Reference and value texts whose symbol or footprint is selected too ride along with
//! it and don't count.
//!
//! Selected symbols and footprints also share what their components have: value,
//! footprint variant and "do not populate" ([`parts`], [`set_parts`]).

use editor_core::Command;
use model::*;

use crate::item::{Content, Elem};

/// A property several kinds of objects can share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    /// Tracks and drawings (their line width).
    Width,
    /// Tracks and zones: a copper layer.
    CopperLayer,
    /// Board drawings (not the outline) and board texts: any layer but the outline.
    Layer,
    /// Rectangles, circles and polygons.
    Filled,
    /// Rectangles.
    CornerRadius,
    /// Drawings not filled.
    Dashed,
    /// Dashed drawings: the dash and gap lengths.
    DashLength,
    GapLength,
    /// Tracks, vias and footprints.
    Locked,
    ViaDiameter,
    ViaDrill,
    /// Schematic and board texts, reference and value texts.
    TextSize,
    TextBold,
    /// Reference and value texts.
    Visible,
    /// Symbols and footprints.
    Rotation,
    /// Symbols.
    Mirrored,
    // Library elements (`shared_elems`).
    /// Footprint drawings and texts.
    FootprintLayer,
    /// Footprint drawings and texts, SMD pads: on the footprint's other side.
    Back,
    PinType,
    PinLength,
    ShowPinName,
    ShowPadName,
    PadShape,
    /// Rounded rectangle pads.
    CornerRatio,
    PadWidth,
    PadHeight,
    PadType,
    /// Pads with a hole.
    DrillWidth,
    DrillHeight,
}

impl Prop {
    /// In the order the panel shows them.
    pub const ALL: [Prop; 29] = [
        Prop::CopperLayer,
        Prop::Layer,
        Prop::FootprintLayer,
        Prop::PinType,
        Prop::PinLength,
        Prop::ShowPinName,
        Prop::ShowPadName,
        Prop::PadShape,
        Prop::CornerRatio,
        Prop::PadWidth,
        Prop::PadHeight,
        Prop::PadType,
        Prop::DrillWidth,
        Prop::DrillHeight,
        Prop::Back,
        Prop::Width,
        Prop::Filled,
        Prop::CornerRadius,
        Prop::Dashed,
        Prop::DashLength,
        Prop::GapLength,
        Prop::ViaDiameter,
        Prop::ViaDrill,
        Prop::TextSize,
        Prop::TextBold,
        Prop::Visible,
        Prop::Rotation,
        Prop::Mirrored,
        Prop::Locked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Prop::Width => "Width",
            Prop::CopperLayer | Prop::Layer => "Layer",
            Prop::Filled => "Filled",
            Prop::CornerRadius => "Corner radius",
            Prop::Dashed => "Dashed",
            Prop::DashLength => "Dash",
            Prop::GapLength => "Gap",
            Prop::Locked => "Locked",
            Prop::ViaDiameter => "Via diameter",
            Prop::ViaDrill => "Via drill",
            Prop::TextSize => "Text size",
            Prop::TextBold => "Bold",
            Prop::Visible => "Visible",
            Prop::Rotation => "Rotation",
            Prop::Mirrored => "Mirrored",
            Prop::FootprintLayer => "Layer",
            Prop::Back => "Back side",
            Prop::PinType => "Type",
            Prop::PinLength => "Length",
            Prop::ShowPinName => "Show pin name",
            Prop::ShowPadName => "Show pad name",
            Prop::PadShape => "Shape",
            Prop::CornerRatio => "Corner ratio",
            Prop::PadWidth => "Width",
            Prop::PadHeight => "Height",
            Prop::PadType => "Type",
            Prop::DrillWidth => "Drill width",
            Prop::DrillHeight => "Drill height",
        }
    }
}

/// A property's value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Length(Coord),
    Layer(LayerId),
    Flag(bool),
    Angle(Angle),
    /// A fraction (a rounded rectangle's corner ratio).
    Ratio(f64),
    FootprintLayer(FootprintLayer),
    PinKind(PinKind),
    PadShape(PadShapeKind),
    PadType(PadType),
}

/// A pad's shape without its parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadShapeKind {
    Circle,
    Rect,
    RoundRect,
    Oval,
    /// Custom outline: shown, but not chosen.
    Polygon,
}

impl PadShapeKind {
    pub fn of(shape: &PadShape) -> PadShapeKind {
        match shape {
            PadShape::Circle => PadShapeKind::Circle,
            PadShape::Rect => PadShapeKind::Rect,
            PadShape::RoundRect { .. } => PadShapeKind::RoundRect,
            PadShape::Oval => PadShapeKind::Oval,
            PadShape::Polygon { .. } => PadShapeKind::Polygon,
        }
    }
}

/// A pad's kind without its drill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadType {
    Smd,
    ThroughHole,
    NonPlatedHole,
}

impl PadType {
    pub fn of(kind: &PadKind) -> PadType {
        match kind {
            PadKind::Smd => PadType::Smd,
            PadKind::ThroughHole { .. } => PadType::ThroughHole,
            PadKind::NonPlatedHole { .. } => PadType::NonPlatedHole,
        }
    }
}

/// The property `prop` of `object`, if it has it.
fn get(object: &Object, prop: Prop) -> Option<Value> {
    use Object as O;
    Some(match (prop, object) {
        (Prop::Width, O::Track(t)) => Value::Length(t.width),
        (Prop::Width | Prop::Filled | Prop::CornerRadius | Prop::Dashed | Prop::DashLength | Prop::GapLength, _) => {
            shape_get(shape_of(object)?, prop)?
        }
        (Prop::Layer, O::BoardGraphic(g)) if g.layer != LayerId::OUTLINE => Value::Layer(g.layer),
        (Prop::Layer, O::BoardText(t)) => Value::Layer(t.layer),
        (Prop::Layer, O::BoardImage(i)) => Value::Layer(i.layer),
        (Prop::CopperLayer, O::Track(t)) => Value::Layer(t.layer),
        (Prop::CopperLayer, O::Zone(z)) => Value::Layer(z.layer),
        (Prop::Locked, O::Track(t)) => Value::Flag(t.locked),
        (Prop::Locked, O::Via(v)) => Value::Flag(v.locked),
        (Prop::Locked, O::Footprint(f)) => Value::Flag(f.locked),
        (Prop::ViaDiameter, O::Via(v)) => Value::Length(v.diameter),
        (Prop::ViaDrill, O::Via(v)) => Value::Length(v.drill),
        (Prop::TextSize | Prop::TextBold, _) => {
            let text = text_of(object)?;
            if prop == Prop::TextSize { Value::Length(text.size) } else { Value::Flag(text.bold) }
        }
        (Prop::Visible, O::SymbolField(f)) => Value::Flag(!f.hidden),
        (Prop::Visible, O::FootprintField(f)) => Value::Flag(!f.hidden),
        (Prop::Rotation, O::Symbol(s)) => Value::Angle(s.rotation),
        (Prop::Rotation, O::Footprint(f)) => Value::Angle(f.rotation),
        (Prop::Mirrored, O::Symbol(s)) => Value::Flag(s.mirror),
        (Prop::Rotation, O::BoardImage(i)) => Value::Angle(i.at.rotation),
        (Prop::Rotation, O::SchImage(i)) => Value::Angle(i.at.rotation),
        (Prop::Mirrored, O::BoardImage(i)) => Value::Flag(i.at.mirror),
        (Prop::Mirrored, O::SchImage(i)) => Value::Flag(i.at.mirror),
        _ => return None,
    })
}

/// `object` with `prop` set to `value` (unchanged when it hasn't the property or the
/// value is of another kind). Via sizes keep the drill 0.05 mm inside the diameter.
fn set(object: &mut Object, prop: Prop, value: Value) {
    use Object as O;
    const RING: Coord = 50_000;
    match (prop, object, value) {
        (Prop::Width, O::Track(t), Value::Length(w)) => t.width = w,
        (
            Prop::Width | Prop::Filled | Prop::CornerRadius | Prop::Dashed | Prop::DashLength | Prop::GapLength,
            object,
            value,
        ) => {
            if let Some(shape) = shape_of_mut(object) {
                shape_set(shape, prop, value);
            }
        }
        (Prop::Layer, O::BoardGraphic(g), Value::Layer(l)) if g.layer != LayerId::OUTLINE && l != LayerId::OUTLINE => {
            g.layer = l
        }
        (Prop::Layer, O::BoardText(t), Value::Layer(l)) if l != LayerId::OUTLINE => t.layer = l,
        (Prop::Layer, O::BoardImage(i), Value::Layer(l)) if l != LayerId::OUTLINE => i.layer = l,
        (Prop::CopperLayer, O::Track(t), Value::Layer(l)) => t.layer = l,
        (Prop::CopperLayer, O::Zone(z), Value::Layer(l)) => z.layer = l,
        (Prop::Locked, O::Track(t), Value::Flag(b)) => t.locked = b,
        (Prop::Locked, O::Via(v), Value::Flag(b)) => v.locked = b,
        (Prop::Locked, O::Footprint(f), Value::Flag(b)) => f.locked = b,
        (Prop::ViaDiameter, O::Via(v), Value::Length(d)) => v.diameter = d.max(v.drill + RING),
        (Prop::ViaDrill, O::Via(v), Value::Length(d)) => v.drill = d.min(v.diameter - RING),
        (Prop::TextSize | Prop::TextBold, object, value) => {
            let Some(text) = text_of_mut(object) else { return };
            match (prop, value) {
                (Prop::TextSize, Value::Length(s)) => text.size = s,
                (Prop::TextBold, Value::Flag(b)) => text.bold = b,
                _ => {}
            }
        }
        (Prop::Visible, O::SymbolField(f), Value::Flag(b)) => f.hidden = !b,
        (Prop::Visible, O::FootprintField(f), Value::Flag(b)) => f.hidden = !b,
        (Prop::Rotation, O::Symbol(s), Value::Angle(a)) => s.rotation = a,
        (Prop::Rotation, O::Footprint(f), Value::Angle(a)) => f.rotation = a,
        (Prop::Mirrored, O::Symbol(s), Value::Flag(b)) => s.mirror = b,
        (Prop::Rotation, O::BoardImage(i), Value::Angle(a)) => i.at.rotation = a,
        (Prop::Rotation, O::SchImage(i), Value::Angle(a)) => i.at.rotation = a,
        (Prop::Mirrored, O::BoardImage(i), Value::Flag(b)) => i.at.mirror = b,
        (Prop::Mirrored, O::SchImage(i), Value::Flag(b)) => i.at.mirror = b,
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------
// Library elements: pins, pads, drawings and texts of a symbol or footprint

/// A library element, as far as properties go.
enum ElemRef<'a> {
    Pin(&'a Pin),
    Pad(&'a Pad),
    /// A drawing, with its footprint layer and side (none in a symbol).
    Shape(&'a Shape, Option<(FootprintLayer, bool)>),
    Text(&'a Text, Option<(FootprintLayer, bool)>),
}

fn elem_ref(content: &Content, e: Elem) -> Option<ElemRef<'_>> {
    Some(match (content, e) {
        (Content::Symbol(s), Elem::Pin(id)) => ElemRef::Pin(s.pins.get(id)?),
        (Content::Symbol(s), Elem::Graphic(i)) => ElemRef::Shape(&s.graphics.get(i)?.shape, None),
        (Content::Symbol(s), Elem::Text(i)) => ElemRef::Text(&s.texts.get(i)?.text, None),
        (Content::Footprint(f), Elem::Pad(id)) => ElemRef::Pad(f.pads.get(id)?),
        (Content::Footprint(f), Elem::Graphic(i)) => {
            let g = f.graphics.get(i)?;
            ElemRef::Shape(&g.shape, Some((g.layer, g.back)))
        }
        (Content::Footprint(f), Elem::Text(i)) => {
            let t = f.texts.get(i)?;
            ElemRef::Text(&t.text, Some((t.layer, t.back)))
        }
        _ => return None,
    })
}

/// The property `prop` of a library element, if it has it.
fn elem_get(e: &ElemRef, prop: Prop) -> Option<Value> {
    Some(match (prop, e) {
        (Prop::PinType, ElemRef::Pin(p)) => Value::PinKind(p.kind),
        (Prop::PinLength, ElemRef::Pin(p)) => Value::Length(p.length),
        (Prop::ShowPinName, ElemRef::Pin(p)) => Value::Flag(p.show_name),
        (Prop::ShowPadName, ElemRef::Pin(p)) => Value::Flag(p.show_pad),
        (Prop::PadShape, ElemRef::Pad(p)) => Value::PadShape(PadShapeKind::of(&p.shape)),
        (Prop::CornerRatio, ElemRef::Pad(p)) => match p.shape {
            PadShape::RoundRect { ratio } => Value::Ratio(ratio),
            _ => return None,
        },
        (Prop::PadWidth, ElemRef::Pad(p)) => Value::Length(p.size.w),
        (Prop::PadHeight, ElemRef::Pad(p)) => Value::Length(p.size.h),
        (Prop::PadType, ElemRef::Pad(p)) => Value::PadType(PadType::of(&p.kind)),
        (Prop::DrillWidth | Prop::DrillHeight, ElemRef::Pad(p)) => match p.kind {
            PadKind::ThroughHole { drill } | PadKind::NonPlatedHole { drill } => {
                Value::Length(if prop == Prop::DrillWidth { drill.w } else { drill.h })
            }
            PadKind::Smd => return None,
        },
        (Prop::Back, ElemRef::Pad(p)) if p.kind == PadKind::Smd => Value::Flag(p.back),
        (Prop::Rotation, ElemRef::Pad(p)) => Value::Angle(p.rotation),
        (Prop::FootprintLayer, ElemRef::Shape(_, Some((l, _))) | ElemRef::Text(_, Some((l, _)))) => {
            Value::FootprintLayer(*l)
        }
        (Prop::Back, ElemRef::Shape(_, Some((_, b))) | ElemRef::Text(_, Some((_, b)))) => Value::Flag(*b),
        (
            Prop::Width | Prop::Filled | Prop::CornerRadius | Prop::Dashed | Prop::DashLength | Prop::GapLength,
            ElemRef::Shape(s, _),
        ) => shape_get(s, prop)?,
        (Prop::TextSize, ElemRef::Text(t, _)) => Value::Length(t.size),
        _ => return None,
    })
}

/// Set `prop` of element `e` in `content` to `value` (nothing if it hasn't the property).
fn elem_set(content: &mut Content, e: Elem, prop: Prop, value: Value) {
    match (content, e) {
        (Content::Symbol(s), Elem::Pin(id)) => {
            let Some(p) = s.pins.get_mut(id) else { return };
            match (prop, value) {
                (Prop::PinType, Value::PinKind(k)) => p.kind = k,
                (Prop::PinLength, Value::Length(l)) => p.length = l.max(0),
                (Prop::ShowPinName, Value::Flag(b)) => p.show_name = b,
                (Prop::ShowPadName, Value::Flag(b)) => p.show_pad = b,
                _ => {}
            }
        }
        (Content::Footprint(f), Elem::Pad(id)) => {
            if let Some(p) = f.pads.get_mut(id) {
                pad_set(p, prop, value);
            }
        }
        (Content::Symbol(s), Elem::Graphic(i)) => {
            if let Some(g) = s.graphics.get_mut(i) {
                shape_set(&mut g.shape, prop, value);
            }
        }
        (Content::Footprint(f), Elem::Graphic(i)) => {
            let Some(g) = f.graphics.get_mut(i) else { return };
            match (prop, value) {
                (Prop::FootprintLayer, Value::FootprintLayer(l)) => g.layer = l,
                (Prop::Back, Value::Flag(b)) => g.back = b,
                _ => shape_set(&mut g.shape, prop, value),
            }
        }
        (Content::Symbol(s), Elem::Text(i)) => {
            if let (Some(t), Prop::TextSize, Value::Length(l)) = (s.texts.get_mut(i), prop, value) {
                t.text.size = l;
            }
        }
        (Content::Footprint(f), Elem::Text(i)) => {
            let Some(t) = f.texts.get_mut(i) else { return };
            match (prop, value) {
                (Prop::FootprintLayer, Value::FootprintLayer(l)) => t.layer = l,
                (Prop::Back, Value::Flag(b)) => t.back = b,
                (Prop::TextSize, Value::Length(l)) => t.text.size = l,
                _ => {}
            }
        }
        _ => {}
    }
}

/// A pad's property, as the single pad's form sets it: a new rounded rectangle gets a
/// corner ratio of 0.25, a circle stays round, a new hole gets the usual drill.
fn pad_set(p: &mut Pad, prop: Prop, value: Value) {
    let drill = |p: &Pad| match p.kind {
        PadKind::ThroughHole { drill } | PadKind::NonPlatedHole { drill } => drill,
        PadKind::Smd => Size::square(mm(1.0).min(p.size.w.min(p.size.h) * 6 / 10)),
    };
    match (prop, value) {
        (Prop::PadShape, Value::PadShape(k)) if k != PadShapeKind::of(&p.shape) => {
            p.shape = match k {
                PadShapeKind::Circle => PadShape::Circle,
                PadShapeKind::Rect => PadShape::Rect,
                PadShapeKind::RoundRect => PadShape::RoundRect { ratio: 0.25 },
                PadShapeKind::Oval => PadShape::Oval,
                PadShapeKind::Polygon => return,
            }
        }
        (Prop::CornerRatio, Value::Ratio(r)) => {
            if let PadShape::RoundRect { ratio } = &mut p.shape {
                *ratio = r.clamp(0.0, 0.5);
            }
        }
        (Prop::PadWidth, Value::Length(w)) => {
            p.size.w = w.max(1);
            if p.shape == PadShape::Circle {
                p.size.h = p.size.w;
            }
        }
        (Prop::PadHeight, Value::Length(h)) => {
            p.size.h = h.max(1);
            if p.shape == PadShape::Circle {
                p.size.w = p.size.h;
            }
        }
        (Prop::PadType, Value::PadType(t)) if t != PadType::of(&p.kind) => {
            let d = drill(p);
            p.kind = match t {
                PadType::Smd => PadKind::Smd,
                PadType::ThroughHole => PadKind::ThroughHole { drill: d },
                PadType::NonPlatedHole => PadKind::NonPlatedHole { drill: d },
            };
        }
        (Prop::DrillWidth | Prop::DrillHeight, Value::Length(l)) => {
            if let PadKind::ThroughHole { drill } | PadKind::NonPlatedHole { drill } = &mut p.kind {
                if prop == Prop::DrillWidth { drill.w = l.max(1) } else { drill.h = l.max(1) }
            }
        }
        (Prop::Back, Value::Flag(b)) if p.kind == PadKind::Smd => p.back = b,
        (Prop::Rotation, Value::Angle(a)) => p.rotation = a,
        _ => {}
    }
}

/// The properties every element `elems` of `content` has (positions and names left out).
pub fn shared_elems(content: &Content, elems: &[Elem]) -> Vec<Shared> {
    let refs: Vec<ElemRef> = elems.iter().filter_map(|&e| elem_ref(content, e)).collect();
    if refs.is_empty() {
        return Vec::new();
    }
    Prop::ALL
        .into_iter()
        .filter_map(|prop| {
            let values: Vec<Value> = refs.iter().map(|r| elem_get(r, prop)).collect::<Option<_>>()?;
            let same = values.windows(2).all(|w| w[0] == w[1]);
            Some(Shared { prop, value: same.then_some(values[0]), first: values[0] })
        })
        .collect()
}

/// Set `prop` to `value` on the elements `elems` of `content` that have it. Returns
/// whether something changed.
pub fn set_elems(content: &mut Content, elems: &[Elem], prop: Prop, value: Value) -> bool {
    let before = content.clone();
    for &e in elems {
        if elem_ref(content, e).is_some_and(|r| elem_get(&r, prop).is_some()) {
            elem_set(content, e, prop, value);
        }
    }
    *content != before
}

/// Lists the kinds without a text or shape of their own (the selection edits those).
macro_rules! no_text_or_shape {
    () => {
        Object::Sheet(_)
            | Object::Component(_)
            | Object::Symbol(_)
            | Object::Wire(_)
            | Object::BusWire(_)
            | Object::BusEntry(_)
            | Object::Junction(_)
            | Object::NoConnect(_)
            | Object::PowerFlag(_)
            | Object::Label(_)
            | Object::SchImage(_)
            | Object::Footprint(_)
            | Object::Track(_)
            | Object::Via(_)
            | Object::Zone(_)
            | Object::Keepout(_)
            | Object::BoardImage(_)
            | Object::LibSymbol(_)
            | Object::LibFootprint(_)
            | Object::LibPart(_)
            | Object::Image(_)
    };
}

/// A text's text (free texts, reference and value texts; a label's name isn't one).
fn text_of(object: &Object) -> Option<&Text> {
    match object {
        Object::SchText(t) => Some(&t.text),
        Object::BoardText(t) => Some(&t.text),
        Object::SymbolField(f) => Some(&f.text),
        Object::FootprintField(f) => Some(&f.text),
        no_text_or_shape!() | Object::SchGraphic(_) | Object::BoardGraphic(_) => None,
    }
}

fn text_of_mut(object: &mut Object) -> Option<&mut Text> {
    match object {
        Object::SchText(t) => Some(&mut t.text),
        Object::BoardText(t) => Some(&mut t.text),
        Object::SymbolField(f) => Some(&mut f.text),
        Object::FootprintField(f) => Some(&mut f.text),
        no_text_or_shape!() | Object::SchGraphic(_) | Object::BoardGraphic(_) => None,
    }
}

/// A drawing's shape (schematic and board drawings).
fn shape_of(object: &Object) -> Option<&Shape> {
    match object {
        Object::SchGraphic(g) => Some(&g.shape),
        Object::BoardGraphic(g) => Some(&g.shape),
        no_text_or_shape!()
        | Object::SchText(_)
        | Object::BoardText(_)
        | Object::SymbolField(_)
        | Object::FootprintField(_) => None,
    }
}

fn shape_of_mut(object: &mut Object) -> Option<&mut Shape> {
    match object {
        Object::SchGraphic(g) => Some(&mut g.shape),
        Object::BoardGraphic(g) => Some(&mut g.shape),
        no_text_or_shape!()
        | Object::SchText(_)
        | Object::BoardText(_)
        | Object::SymbolField(_)
        | Object::FootprintField(_) => None,
    }
}

/// A shape's property: filled only for those that can be, the line style only for
/// unfilled ones (a filled shape is drawn solid), dash lengths only for dashed ones.
fn shape_get(shape: &Shape, prop: Prop) -> Option<Value> {
    let can_fill = matches!(shape, Shape::Circle { .. } | Shape::Rect { .. } | Shape::Polygon { .. });
    let dash = shape.dash().filter(|_| !shape.filled());
    Some(match prop {
        Prop::Width => Value::Length(shape.stroke_width()),
        Prop::Filled if can_fill => Value::Flag(shape.filled()),
        Prop::CornerRadius => match shape {
            Shape::Rect { radius, .. } => Value::Length(*radius),
            _ => return None,
        },
        Prop::Dashed if !shape.filled() => Value::Flag(dash.is_some()),
        Prop::DashLength => Value::Length(dash?.dash),
        Prop::GapLength => Value::Length(dash?.gap),
        _ => return None,
    })
}

fn shape_set(shape: &mut Shape, prop: Prop, value: Value) {
    let filled = shape.filled();
    match (prop, value, shape) {
        (Prop::Width, Value::Length(w), s) => match s {
            Shape::Line { width, .. }
            | Shape::Arc { width, .. }
            | Shape::Circle { width, .. }
            | Shape::Rect { width, .. }
            | Shape::Polygon { width, .. } => *width = w,
        },
        (
            Prop::Filled,
            Value::Flag(b),
            Shape::Circle { fill, .. } | Shape::Rect { fill, .. } | Shape::Polygon { fill, .. },
        ) => *fill = b,
        (Prop::CornerRadius, Value::Length(r), Shape::Rect { radius, .. }) => *radius = r.max(0),
        (Prop::Dashed, Value::Flag(b), s) if !filled => {
            let dash = s.dash_mut();
            if b != dash.is_some() {
                *dash = b.then(Dash::default);
            }
        }
        (Prop::DashLength, Value::Length(l), s) if !filled => {
            if let Some(d) = s.dash_mut() {
                d.dash = l;
            }
        }
        (Prop::GapLength, Value::Length(l), s) if !filled => {
            if let Some(d) = s.dash_mut() {
                d.gap = l;
            }
        }
        _ => {}
    }
}

/// A track is among the selected objects (a width has the design rules' minimum).
pub fn any_track(ids: &[ObjectId]) -> bool {
    ids.iter().any(|id| matches!(id, ObjectId::Track(_)))
}

/// The selected objects that count: without reference and value texts whose symbol or
/// footprint is selected too.
fn objects(project: &Project, ids: &[ObjectId]) -> Vec<Object> {
    let owner_selected = |id: &ObjectId| match id {
        ObjectId::SymbolField(f) => {
            project.schematic.fields.get(*f).is_some_and(|f| ids.contains(&ObjectId::Symbol(f.symbol)))
        }
        ObjectId::FootprintField(f) => {
            project.board.fields.get(*f).is_some_and(|f| ids.contains(&ObjectId::Footprint(f.footprint)))
        }
        _ => false,
    };
    ids.iter().filter(|id| !owner_selected(id)).filter_map(|&id| project.get(id)).collect()
}

/// A property all the selected objects have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shared {
    pub prop: Prop,
    /// Their value when all agree (`None`: they differ).
    pub value: Option<Value>,
    /// The first object's value (where an edit of differing values starts).
    pub first: Value,
}

/// The properties every selected object has.
pub fn shared(project: &Project, ids: &[ObjectId]) -> Vec<Shared> {
    let objects = objects(project, ids);
    if objects.is_empty() {
        return Vec::new();
    }
    Prop::ALL
        .into_iter()
        .filter_map(|prop| {
            let values: Vec<Value> = objects.iter().map(|o| get(o, prop)).collect::<Option<_>>()?;
            let same = values.windows(2).all(|w| w[0] == w[1]);
            Some(Shared { prop, value: same.then_some(values[0]), first: values[0] })
        })
        .collect()
}

/// Whether a selected footprint is locked (its rotation can't change).
pub fn any_locked_footprint(project: &Project, ids: &[ObjectId]) -> bool {
    ids.iter()
        .any(|id| matches!(id, ObjectId::Footprint(f) if project.board.footprints.get(*f).is_some_and(|f| f.locked)))
}

/// Set `prop` to `value` on every selected object that has it, as one command (`None`
/// when nothing would change).
pub fn set_all(project: &Project, ids: &[ObjectId], prop: Prop, value: Value) -> Option<Command> {
    let objects: Vec<Object> = objects(project, ids)
        .into_iter()
        .filter_map(|mut o| {
            get(&o, prop)?;
            let before = o.clone();
            set(&mut o, prop, value);
            (o != before).then_some(o)
        })
        .collect();
    (!objects.is_empty()).then_some(Command::Update { objects })
}

// ---------------------------------------------------------------------------------------
// Parts: what selected symbols and footprints have from their component

/// What the components of the selected symbols and footprints share.
#[derive(Clone, Debug, PartialEq)]
pub struct Parts {
    /// The components, each once.
    pub components: Vec<Id>,
    /// Only symbols and footprints are selected (their own texts aside).
    pub only_parts: bool,
    /// Their value when all agree (`None`: they differ).
    pub value: Option<String>,
    /// Names of the footprint variants all their parts have, in the first part's order.
    /// With a footprint selected only variants with a footprint: the others would delete it.
    pub footprints: Vec<String>,
    /// The variant's name when all agree.
    pub footprint: Option<String>,
    /// "Do not populate" when all agree; outer `None`: only board parts, which have none.
    pub dnp: Option<Option<bool>>,
}

/// A new value for the components of several selected parts ([`set_parts`]).
#[derive(Clone, Debug, PartialEq)]
pub enum PartValue {
    Value(String),
    /// The footprint variant of this name.
    Footprint(String),
    Dnp(bool),
}

/// The components of the selected symbols and footprints, each once, with their part.
fn components<'a>(project: &'a Project, ids: &[ObjectId]) -> Vec<(&'a Component, &'a Part)> {
    let mut seen = std::collections::HashSet::new();
    ids.iter()
        .filter_map(|id| match id {
            ObjectId::Symbol(s) => project.schematic.symbols.get(*s).map(|s| s.component),
            ObjectId::Footprint(f) => project.board.footprints.get(*f).map(|f| f.component),
            _ => None,
        })
        .filter(|c| seen.insert(*c))
        .filter_map(|c| {
            let c = project.schematic.components.get(c)?;
            Some((c, project.library.parts.get(c.part)?))
        })
        .collect()
}

/// The value all of `values` have.
fn agreed<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

/// What the selected parts share (`None`: no symbol or footprint is selected).
pub fn parts(project: &Project, ids: &[ObjectId]) -> Option<Parts> {
    let comps = components(project, ids);
    let (_, first) = comps.first()?;
    let on_board = ids.iter().any(|id| matches!(id, ObjectId::Footprint(_)));
    let offered =
        |part: &Part, name: &str| part.variants.iter().any(|v| v.name == name && (!on_board || v.footprint.is_some()));
    let footprints = first
        .variants
        .iter()
        .map(|v| &v.name)
        .filter(|name| comps.iter().all(|(_, part)| offered(part, name)))
        .cloned()
        .collect();
    let populated: Vec<bool> = comps.iter().filter(|(_, part)| !part.is_board_part()).map(|(c, _)| c.dnp).collect();
    Some(Parts {
        components: comps.iter().map(|(c, _)| c.id).collect(),
        only_parts: objects(project, ids).iter().all(|o| matches!(o, Object::Symbol(_) | Object::Footprint(_))),
        value: agreed(comps.iter().map(|(c, _)| &c.value)).cloned(),
        footprints,
        footprint: agreed(comps.iter().map(|(c, part)| part.variant(c.variant).map(|v| &v.name))).flatten().cloned(),
        dnp: (!populated.is_empty()).then(|| agreed(populated.into_iter())),
    })
}

/// Set `value` on the components of all selected symbols and footprints, as one command
/// (`None` when nothing would change). Parts without a footprint variant of that name
/// keep theirs, board parts are always populated.
pub fn set_parts(project: &Project, ids: &[ObjectId], value: &PartValue) -> Option<Command> {
    let objects: Vec<Object> = components(project, ids)
        .into_iter()
        .filter_map(|(old, part)| {
            let mut c = old.clone();
            match value {
                PartValue::Value(v) => c.value = v.clone(),
                // One that already has the name keeps its variant.
                PartValue::Footprint(name) if part.variant(c.variant).is_none_or(|v| v.name != *name) => {
                    c.variant = part.variants.iter().find(|v| v.name == *name)?.id;
                }
                PartValue::Dnp(dnp) if !part.is_board_part() => c.dnp = *dnp,
                PartValue::Footprint(_) | PartValue::Dnp(_) => {}
            }
            (c != *old).then_some(Object::Component(c))
        })
        .collect();
    (!objects.is_empty()).then_some(Command::Update { objects })
}
