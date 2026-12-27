//! Editing several elements of a library symbol or footprint at once: the properties all
//! of them have, their shared value (or none when they differ), and setting it on all of
//! them ([`shared_elems`], [`set_elems`]): pins, pads, drawings and texts. Objects on the
//! schematic and the board: [`crate::props`].
//!
//! Positions are left out on purpose: one position for several elements would stack them.

use model::*;

use crate::item::{Content, Elem};

/// A property several kinds of elements can share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    /// Drawings: their line width.
    Width,
    /// Rectangles, circles and polygons.
    Filled,
    /// Rectangles.
    CornerRadius,
    /// Drawings not filled.
    Dashed,
    /// Dashed drawings: the dash and gap lengths.
    DashLength,
    GapLength,
    TextSize,
    /// Pads.
    Rotation,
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
    pub const ALL: [Prop; 21] = [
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
        Prop::TextSize,
        Prop::Rotation,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Prop::Width => "Width",
            Prop::Filled => "Filled",
            Prop::CornerRadius => "Corner radius",
            Prop::Dashed => "Dashed",
            Prop::DashLength => "Dash",
            Prop::GapLength => "Gap",
            Prop::TextSize => "Text size",
            Prop::Rotation => "Rotation",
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

/// A property all the selected elements have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shared {
    pub prop: Prop,
    /// Their value when all agree (`None`: they differ).
    pub value: Option<Value>,
    /// The first element's value (where an edit of differing values starts).
    pub first: Value,
}
