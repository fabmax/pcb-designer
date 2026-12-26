//! Geometry primitives: points, angles, transforms, shapes and text.

use std::ops::{Add, Neg, Sub};

use serde::{Deserialize, Serialize};

use crate::units::{Coord, mm};

/// A point (or vector) in nanometers. World Y points up. Serialized as `[x, y]`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(from = "[Coord; 2]", into = "[Coord; 2]")]
pub struct Point {
    pub x: Coord,
    pub y: Coord,
}

impl From<[Coord; 2]> for Point {
    fn from([x, y]: [Coord; 2]) -> Self {
        Point { x, y }
    }
}

impl From<Point> for [Coord; 2] {
    fn from(p: Point) -> Self {
        [p.x, p.y]
    }
}

impl Point {
    pub const ZERO: Point = Point { x: 0, y: 0 };

    pub const fn new(x: Coord, y: Coord) -> Self {
        Point { x, y }
    }

    /// Point from millimeters.
    pub fn mm(x: f64, y: f64) -> Self {
        Point { x: mm(x), y: mm(y) }
    }

    pub fn to_mm(self) -> [f64; 2] {
        [crate::units::to_mm(self.x), crate::units::to_mm(self.y)]
    }

    pub fn length(self) -> f64 {
        (self.x as f64).hypot(self.y as f64)
    }

    /// Rotate around the origin. Multiples of 90° are exact.
    pub fn rotated(self, a: Angle) -> Point {
        match a.quarter_turns() {
            Some(0) => self,
            Some(1) => Point::new(-self.y, self.x),
            Some(2) => Point::new(-self.x, -self.y),
            Some(3) => Point::new(self.y, -self.x),
            _ => {
                let (s, c) = a.radians().sin_cos();
                let (x, y) = (self.x as f64, self.y as f64);
                Point::new((x * c - y * s).round() as Coord, (x * s + y * c).round() as Coord)
            }
        }
    }
}

impl Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        Point::new(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        Point::new(self.x - o.x, self.y - o.y)
    }
}

impl Neg for Point {
    type Output = Point;
    fn neg(self) -> Point {
        Point::new(-self.x, -self.y)
    }
}

/// Width/height in nanometers. Serialized as `[w, h]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(from = "[Coord; 2]", into = "[Coord; 2]")]
pub struct Size {
    pub w: Coord,
    pub h: Coord,
}

impl From<[Coord; 2]> for Size {
    fn from([w, h]: [Coord; 2]) -> Self {
        Size { w, h }
    }
}

impl From<Size> for [Coord; 2] {
    fn from(s: Size) -> Self {
        [s.w, s.h]
    }
}

impl Size {
    /// A square (a round drill).
    pub const fn square(d: Coord) -> Self {
        Size { w: d, h: d }
    }

    pub const fn new(w: Coord, h: Coord) -> Self {
        Size { w, h }
    }

    pub fn mm(w: f64, h: f64) -> Self {
        Size { w: mm(w), h: mm(h) }
    }
}

/// Angle in degrees, counterclockwise, normalized to `[0, 360)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct Angle(f64);

impl Angle {
    pub const ZERO: Angle = Angle(0.0);
    pub const DEG90: Angle = Angle(90.0);
    pub const DEG180: Angle = Angle(180.0);
    pub const DEG270: Angle = Angle(270.0);

    pub fn deg(v: f64) -> Self {
        let mut a = v % 360.0;
        if a < 0.0 {
            a += 360.0;
        }
        // Avoid 360.0 from rounding and -0.0.
        if a >= 360.0 || a == 0.0 {
            a = 0.0;
        }
        Angle(a)
    }

    pub fn degrees(self) -> f64 {
        self.0
    }

    pub fn radians(self) -> f64 {
        self.0.to_radians()
    }

    /// `Some(n)` if the angle is exactly `n * 90°`.
    pub fn quarter_turns(self) -> Option<u8> {
        let q = self.0 / 90.0;
        (q.fract() == 0.0).then_some(q as u8 % 4)
    }

    pub fn rotated_by(self, o: Angle) -> Angle {
        Angle::deg(self.0 + o.0)
    }

    /// Angle mirrored across the Y axis (x → -x).
    pub fn mirrored(self) -> Angle {
        Angle::deg(180.0 - self.0)
    }
}

/// Mirror (across the Y axis), then rotate, then translate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Transform {
    pub offset: Point,
    pub rotation: Angle,
    pub mirror: bool,
}

impl Transform {
    pub const IDENTITY: Transform = Transform { offset: Point::ZERO, rotation: Angle::ZERO, mirror: false };

    pub fn new(offset: Point, rotation: Angle, mirror: bool) -> Self {
        Self { offset, rotation, mirror }
    }

    pub fn point(&self, p: Point) -> Point {
        let p = if self.mirror { Point::new(-p.x, p.y) } else { p };
        p.rotated(self.rotation) + self.offset
    }

    /// Transform a vector (no translation).
    pub fn vector(&self, v: Point) -> Point {
        let v = if self.mirror { Point::new(-v.x, v.y) } else { v };
        v.rotated(self.rotation)
    }

    pub fn angle(&self, a: Angle) -> Angle {
        let a = if self.mirror { a.mirrored() } else { a };
        a.rotated_by(self.rotation)
    }

    /// The point that [`Transform::point`] maps to `q`.
    pub fn inverse_point(&self, q: Point) -> Point {
        let p = (q - self.offset).rotated(Angle::deg(-self.rotation.degrees()));
        if self.mirror { Point::new(-p.x, p.y) } else { p }
    }

    /// The angle that [`Transform::angle`] maps to `a`.
    pub fn inverse_angle(&self, a: Angle) -> Angle {
        let a = Angle::deg(a.degrees() - self.rotation.degrees());
        if self.mirror { a.mirrored() } else { a }
    }

    /// Sweep direction flips under mirroring.
    pub fn sweep(&self, sweep: f64) -> f64 {
        if self.mirror { -sweep } else { sweep }
    }
}

/// Axis aligned rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Rect {
    pub fn from_points(a: Point, b: Point) -> Self {
        Rect { min: Point::new(a.x.min(b.x), a.y.min(b.y)), max: Point::new(a.x.max(b.x), a.y.max(b.y)) }
    }

    pub fn around(p: Point, r: Coord) -> Self {
        Rect { min: Point::new(p.x - r, p.y - r), max: Point::new(p.x + r, p.y + r) }
    }

    pub fn union(self, o: Rect) -> Rect {
        Rect {
            min: Point::new(self.min.x.min(o.min.x), self.min.y.min(o.min.y)),
            max: Point::new(self.max.x.max(o.max.x), self.max.y.max(o.max.y)),
        }
    }

    /// Grown by `d` on every side.
    pub fn grow(self, d: Coord) -> Rect {
        Rect { min: Point::new(self.min.x - d, self.min.y - d), max: Point::new(self.max.x + d, self.max.y + d) }
    }

    /// Do the rectangles overlap (touching counts)?
    pub fn intersects(&self, o: &Rect) -> bool {
        self.min.x <= o.max.x && o.min.x <= self.max.x && self.min.y <= o.max.y && o.min.y <= self.max.y
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }

    pub fn width(&self) -> Coord {
        self.max.x - self.min.x
    }

    pub fn height(&self) -> Coord {
        self.max.y - self.min.y
    }

    pub fn center(&self) -> Point {
        Point::new((self.min.x + self.max.x) / 2, (self.min.y + self.max.y) / 2)
    }

    /// Union of all rectangles, `None` for an empty iterator.
    pub fn union_all(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
        rects.into_iter().reduce(Rect::union)
    }
}

/// Stroked or filled geometric shape. `width` is the stroke width (0 = hairline/filled).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Shape {
    Line {
        a: Point,
        b: Point,
        width: Coord,
        /// Dashed (else solid).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<Dash>,
    },
    /// Arc from `start` sweeping `sweep` degrees (positive = counterclockwise).
    Arc {
        center: Point,
        radius: Coord,
        start: Angle,
        sweep: f64,
        width: Coord,
        /// Dashed (else solid).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<Dash>,
    },
    Circle {
        center: Point,
        radius: Coord,
        width: Coord,
        #[serde(default)]
        fill: bool,
        /// Dashed outline (else solid; a filled shape is drawn solid).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<Dash>,
    },
    Rect {
        a: Point,
        b: Point,
        width: Coord,
        #[serde(default)]
        fill: bool,
        /// Dashed outline (else solid; a filled shape is drawn solid).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<Dash>,
        /// Corner radius (0: square corners); at most half the shorter edge, see
        /// [`corner_radius`].
        #[serde(default, skip_serializing_if = "is_zero")]
        radius: Coord,
    },
    Polygon {
        points: Vec<Point>,
        width: Coord,
        #[serde(default)]
        fill: bool,
        /// Dashed outline (else solid; a filled shape is drawn solid).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dash: Option<Dash>,
    },
}

impl Shape {
    pub fn line(a: Point, b: Point, width: Coord) -> Shape {
        Shape::Line { a, b, width, dash: None }
    }

    pub fn rect(a: Point, b: Point, width: Coord) -> Shape {
        Shape::Rect { a, b, width, fill: false, dash: None, radius: 0 }
    }

    pub fn transformed(&self, t: &Transform) -> Shape {
        match self {
            Shape::Line { a, b, width, dash } => {
                Shape::Line { a: t.point(*a), b: t.point(*b), width: *width, dash: *dash }
            }
            Shape::Arc { center, radius, start, sweep, width, dash } => Shape::Arc {
                center: t.point(*center),
                radius: *radius,
                start: t.angle(*start),
                sweep: t.sweep(*sweep),
                width: *width,
                dash: *dash,
            },
            Shape::Circle { center, radius, width, fill, dash } => {
                Shape::Circle { center: t.point(*center), radius: *radius, width: *width, fill: *fill, dash: *dash }
            }
            Shape::Rect { a, b, width, fill, dash, radius } => {
                if t.rotation.quarter_turns().is_some() {
                    let (a, b) = (t.point(*a), t.point(*b));
                    Shape::Rect { a, b, width: *width, fill: *fill, dash: *dash, radius: *radius }
                } else {
                    // Turned: a polygon (rounded corners as short segments).
                    let points = rounded_rect_points(*a, *b, *radius).into_iter().map(|p| t.point(p)).collect();
                    Shape::Polygon { points, width: *width, fill: *fill, dash: *dash }
                }
            }
            Shape::Polygon { points, width, fill, dash } => Shape::Polygon {
                points: points.iter().map(|p| t.point(*p)).collect(),
                width: *width,
                fill: *fill,
                dash: *dash,
            },
        }
    }

    /// The dash pattern, `None`: solid.
    pub fn dash(&self) -> Option<Dash> {
        match self {
            Shape::Line { dash, .. }
            | Shape::Arc { dash, .. }
            | Shape::Circle { dash, .. }
            | Shape::Rect { dash, .. }
            | Shape::Polygon { dash, .. } => *dash,
        }
    }

    /// The dash pattern's slot (all kinds have one).
    pub fn dash_mut(&mut self) -> &mut Option<Dash> {
        match self {
            Shape::Line { dash, .. }
            | Shape::Arc { dash, .. }
            | Shape::Circle { dash, .. }
            | Shape::Rect { dash, .. }
            | Shape::Polygon { dash, .. } => dash,
        }
    }

    /// A rectangle with rounded corners as a polygon (its corners cut into segments, see
    /// [`rounded_rect_points`]); `None` for anything else.
    pub fn rounded_as_polygon(&self) -> Option<Shape> {
        match *self {
            Shape::Rect { a, b, width, fill, dash, radius } if corner_radius(a, b, radius) > 0 => {
                Some(Shape::Polygon { points: rounded_rect_points(a, b, radius), width, fill, dash })
            }
            _ => None,
        }
    }

    /// The stroke width.
    pub fn stroke_width(&self) -> Coord {
        match self {
            Shape::Line { width, .. }
            | Shape::Arc { width, .. }
            | Shape::Circle { width, .. }
            | Shape::Rect { width, .. }
            | Shape::Polygon { width, .. } => *width,
        }
    }

    /// Filled (rectangles, circles and polygons can be).
    pub fn filled(&self) -> bool {
        matches!(
            self,
            Shape::Circle { fill: true, .. } | Shape::Rect { fill: true, .. } | Shape::Polygon { fill: true, .. }
        )
    }

    /// The pieces of a dashed outline (see [`Dash::along`]), `None` when the shape is
    /// drawn whole: solid, or filled.
    pub fn dashes(&self) -> Option<Vec<Stroke>> {
        let d = self.dash()?;
        if self.filled() {
            return None;
        }
        let lines = |pts: &[Point]| -> Vec<Stroke> {
            (0..pts.len()).map(|i| Stroke::Line(pts[i], pts[(i + 1) % pts.len()])).collect()
        };
        Some(match self {
            Shape::Line { a, b, width, .. } => d.along(&[Stroke::Line(*a, *b)], false, *width),
            &Shape::Arc { center, radius, start, sweep, width, .. } => {
                d.along(&[Stroke::Arc { center, radius, start, sweep }], false, width)
            }
            &Shape::Circle { center, radius, width, .. } => {
                d.along(&[Stroke::Arc { center, radius, start: Angle::ZERO, sweep: 360.0 }], true, width)
            }
            &Shape::Rect { a, b, width, radius, .. } => d.along(&rounded_rect_strokes(a, b, radius), true, width),
            Shape::Polygon { points, width, .. } => d.along(&lines(points), true, *width),
        })
    }

    /// Bounding box including stroke width.
    pub fn bounds(&self) -> Rect {
        match self {
            Shape::Line { a, b, width, .. } => grow(Rect::from_points(*a, *b), width / 2),
            Shape::Arc { center, radius, width, .. } => Rect::around(*center, radius + width / 2),
            Shape::Circle { center, radius, width, .. } => Rect::around(*center, radius + width / 2),
            Shape::Rect { a, b, width, .. } => grow(Rect::from_points(*a, *b), width / 2),
            Shape::Polygon { points, width, .. } => grow(
                Rect::union_all(points.iter().map(|p| Rect::from_points(*p, *p)))
                    .unwrap_or(Rect::around(Point::ZERO, 0)),
                width / 2,
            ),
        }
    }
}

/// The dash pattern of a dashed line: dashes `dash` long with `gap` between them, both
/// as seen (a dash's round ends included), starting with a dash at the line's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Dash {
    pub dash: Coord,
    pub gap: Coord,
}

impl Default for Dash {
    fn default() -> Self {
        Dash { dash: 1_000_000, gap: 500_000 }
    }
}

impl Dash {
    /// The most pieces a line is cut into; a finer pattern draws the line solid.
    pub const MAX_PIECES: usize = 10_000;

    /// The centre lines of the dashes from `a` to `b` stroked `width` wide (round ends):
    /// each `width` shorter than its dash (a dot when the dash is no longer than the
    /// width), the last one cut at `b`. The whole line when the pattern doesn't fit
    /// (no gap, or too many pieces).
    pub fn pieces(&self, a: Point, b: Point, width: Coord) -> Vec<(Point, Point)> {
        self.along(&[Stroke::Line(a, b)], false, width)
            .into_iter()
            .filter_map(|s| match s {
                Stroke::Line(a, b) => Some((a, b)),
                Stroke::Arc { .. } => None,
            })
            .collect()
    }

    /// The dashes along a path of lines and arcs stroked `width` wide, as for
    /// [`Dash::pieces`]; the pattern runs on round corners. A `closed` path stretches its
    /// gaps a little so that it ends with a whole gap (and is drawn solid when shorter
    /// than one dash and gap).
    pub fn along(&self, path: &[Stroke], closed: bool, width: Coord) -> Vec<Stroke> {
        let lens: Vec<f64> = path.iter().map(Stroke::length).collect();
        let len: f64 = lens.iter().sum();
        let on = (self.dash - width).max(0) as f64;
        let mut period = on + (self.gap + width).max(0) as f64;
        if self.gap <= 0 || period <= 0.0 || len < 1.0 || len / period > Self::MAX_PIECES as f64 {
            return path.to_vec();
        }
        if closed {
            let n = (len / period).floor();
            if n < 1.0 {
                return path.to_vec();
            }
            period = len / n;
        }
        let mut out = Vec::new();
        let mut t = 0.0;
        // No dot for a dash that would start right at the end.
        while t < len - 0.5 {
            let end = (t + on).min(len);
            // The pieces of the path in [t, end].
            let mut start = 0.0;
            for (s, &l) in path.iter().zip(&lens) {
                let (a, b) = (t.max(start), end.min(start + l));
                if b > a || (on == 0.0 && a == t && t >= start && t < start + l) {
                    out.push(s.part((a - start) / l.max(1.0), (b - start) / l.max(1.0)));
                }
                start += l;
                if start > end {
                    break;
                }
            }
            t += period;
        }
        out
    }
}

/// A piece of a stroked outline: a line or an arc (degrees, counterclockwise positive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stroke {
    Line(Point, Point),
    Arc { center: Point, radius: Coord, start: Angle, sweep: f64 },
}

impl Stroke {
    pub fn length(&self) -> f64 {
        match *self {
            Stroke::Line(a, b) => (b - a).length(),
            Stroke::Arc { radius, sweep, .. } => radius as f64 * sweep.to_radians().abs(),
        }
    }

    /// The part from fraction `f0` to `f1` of the way.
    fn part(&self, f0: f64, f1: f64) -> Stroke {
        match *self {
            Stroke::Line(a, b) => {
                let at = |f: f64| {
                    Point::new(
                        a.x + ((b.x - a.x) as f64 * f).round() as Coord,
                        a.y + ((b.y - a.y) as f64 * f).round() as Coord,
                    )
                };
                Stroke::Line(at(f0), at(f1))
            }
            Stroke::Arc { center, radius, start, sweep } => Stroke::Arc {
                center,
                radius,
                start: Angle::deg(start.degrees() + sweep * f0),
                sweep: sweep * (f1 - f0),
            },
        }
    }

    /// The arc's end points.
    pub fn ends(&self) -> (Point, Point) {
        match *self {
            Stroke::Line(a, b) => (a, b),
            Stroke::Arc { center, radius, start, sweep } => {
                let at = |deg: f64| {
                    let r = deg.to_radians();
                    center
                        + Point::new(
                            (radius as f64 * r.cos()).round() as Coord,
                            (radius as f64 * r.sin()).round() as Coord,
                        )
                };
                (at(start.degrees()), at(start.degrees() + sweep))
            }
        }
    }
}

fn is_zero(v: &Coord) -> bool {
    *v == 0
}

/// A rectangle's corner radius as drawn: `radius` capped at half its shorter edge.
pub fn corner_radius(a: Point, b: Point, radius: Coord) -> Coord {
    let r = Rect::from_points(a, b);
    radius.clamp(0, r.width().min(r.height()) / 2)
}

/// The outline of a rectangle from `a` to `b` with rounded corners (see
/// [`corner_radius`]), counterclockwise from its lowest left corner: four lines and, when
/// rounded, an arc at each corner. Lines of length 0 (a capped radius) are left out.
pub fn rounded_rect_strokes(a: Point, b: Point, radius: Coord) -> Vec<Stroke> {
    let rect = Rect::from_points(a, b);
    let r = corner_radius(a, b, radius);
    let (x0, y0, x1, y1) = (rect.min.x, rect.min.y, rect.max.x, rect.max.y);
    let corners = [
        // (centre, start angle) of each corner's arc, after the edge leading to it.
        (Point::new(x1 - r, y0 + r), 270.0),
        (Point::new(x1 - r, y1 - r), 0.0),
        (Point::new(x0 + r, y1 - r), 90.0),
        (Point::new(x0 + r, y0 + r), 180.0),
    ];
    let edges = [
        (Point::new(x0 + r, y0), Point::new(x1 - r, y0)),
        (Point::new(x1, y0 + r), Point::new(x1, y1 - r)),
        (Point::new(x1 - r, y1), Point::new(x0 + r, y1)),
        (Point::new(x0, y1 - r), Point::new(x0, y0 + r)),
    ];
    let mut strokes = Vec::new();
    for ((p, q), (center, start)) in edges.into_iter().zip(corners) {
        if p != q {
            strokes.push(Stroke::Line(p, q));
        }
        if r > 0 {
            strokes.push(Stroke::Arc { center, radius: r, start: Angle::deg(start), sweep: 90.0 });
        }
    }
    strokes
}

/// [`rounded_rect_strokes`] as a closed ring of points, the arcs cut into segments at
/// most 1 µm off the curve.
pub fn rounded_rect_points(a: Point, b: Point, radius: Coord) -> Vec<Point> {
    let mut out = Vec::new();
    for s in rounded_rect_strokes(a, b, radius) {
        match s {
            Stroke::Line(p, _) => out.push(p),
            Stroke::Arc { radius: r, sweep, .. } => {
                let step = 2.0 * (1.0 - 1000.0 / r as f64).max(-1.0).acos().to_degrees();
                let n = ((sweep.abs() / step.max(1.0)).ceil() as usize).clamp(2, 32);
                out.extend((0..n).map(|i| s.part(i as f64 / n as f64, 1.0).ends().0));
            }
        }
    }
    out.dedup();
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    out
}

fn grow(r: Rect, d: Coord) -> Rect {
    Rect { min: Point::new(r.min.x - d, r.min.y - d), max: Point::new(r.max.x + d, r.max.y + d) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl HAlign {
    /// Left for right and right for left.
    pub fn flipped(self) -> HAlign {
        match self {
            HAlign::Left => HAlign::Right,
            HAlign::Center => HAlign::Center,
            HAlign::Right => HAlign::Left,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VAlign {
    #[default]
    Bottom,
    Center,
    Top,
}

/// Stroke-font text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Text {
    pub text: String,
    pub pos: Point,
    /// Cap height.
    pub size: Coord,
    /// Bold weight (board texts, for silkscreen strong enough to fabricate).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default)]
    pub rotation: Angle,
    #[serde(default)]
    pub halign: HAlign,
    #[serde(default)]
    pub valign: VAlign,
}

impl Text {
    pub fn new(text: impl Into<String>, pos: Point, size: Coord) -> Self {
        Text {
            text: text.into(),
            pos,
            size,
            bold: false,
            rotation: Angle::ZERO,
            halign: HAlign::Left,
            valign: VAlign::Bottom,
        }
    }

    pub fn with_bold(mut self, bold: bool) -> Self {
        self.bold = bold;
        self
    }

    pub fn aligned(mut self, h: HAlign, v: VAlign) -> Self {
        self.halign = h;
        self.valign = v;
        self
    }

    pub fn transformed(&self, t: &Transform) -> Text {
        // Text stays readable: it is moved and rotated but never mirrored.
        Text { pos: t.point(self.pos), rotation: self.rotation.rotated_by(t.rotation), ..self.clone() }
    }

    /// The same text for an owner that is mirrored: with [`Self::transformed`], which only
    /// moves and turns it, it covers the mirrored area (its position is mirrored with the
    /// owner).
    pub fn mirrored(self) -> Text {
        let halign = self.halign.flipped();
        Text { rotation: Angle::deg(-self.rotation.degrees()), halign, ..self }
    }

    /// The same text, never upside down or reading downwards: turned by 180° with its
    /// alignment swapped when it would read right-to-left or top-to-bottom, so it covers
    /// the same area (how KiCad draws rotated labels).
    pub fn upright(self) -> Text {
        let d = self.rotation.degrees();
        if d <= 90.0 || d > 270.0 {
            return self;
        }
        let halign = self.halign.flipped();
        let valign = match self.valign {
            VAlign::Bottom => VAlign::Top,
            VAlign::Center => VAlign::Center,
            VAlign::Top => VAlign::Bottom,
        };
        Text { rotation: self.rotation.rotated_by(Angle::DEG180), halign, valign, ..self }
    }
}

/// A reference or value template (exactly `${REF}` or `${VALUE}`), which placed symbols
/// and footprints copy into fields of their own.
pub fn is_field_text(text: &str) -> bool {
    matches!(text, "${REF}" | "${VALUE}")
}

/// `text` with `${REF}` and `${VALUE}` filled in: what a symbol's or footprint's text
/// reads for a component.
pub fn fill_fields(text: &str, refdes: &str, value: &str) -> String {
    if !text.contains("${") {
        return text.to_string();
    }
    text.replace("${REF}", refdes).replace("${VALUE}", value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_are_cut_as_seen() {
        // 1 mm dashes, 0.5 mm gaps, 0.2 mm wide: centre lines 0.8 mm, 0.7 mm apart.
        let d = Dash { dash: 1_000_000, gap: 500_000 };
        let pieces = d.pieces(Point::ZERO, Point::mm(4.0, 0.0), 200_000);
        let xs: Vec<(Coord, Coord)> = pieces.iter().map(|(a, b)| (a.x, b.x)).collect();
        assert_eq!(
            xs,
            [(0, 800_000), (1_500_000, 2_300_000), (3_000_000, 3_800_000)],
            "each piece plus its round ends is a dash"
        );
        // The last one is cut at the end.
        let pieces = d.pieces(Point::ZERO, Point::mm(0.0, 3.4), 200_000);
        assert_eq!(pieces.last(), Some(&(Point::mm(0.0, 3.0), Point::mm(0.0, 3.4))));
        // No longer than the width: dots.
        let dots = Dash { dash: 100_000, gap: 400_000 }.pieces(Point::ZERO, Point::mm(1.0, 0.0), 200_000);
        assert!(dots.iter().all(|(a, b)| a == b) && dots.len() == 2, "{dots:?}");
        // A pattern too fine for the line draws it whole.
        let fine = Dash { dash: 1, gap: 1 }.pieces(Point::ZERO, Point::mm(100.0, 0.0), 0);
        assert_eq!(fine, [(Point::ZERO, Point::mm(100.0, 0.0))]);
        // Transforms keep the dash; solid lines don't write it.
        let line = Shape::Line { a: Point::ZERO, b: Point::mm(1.0, 0.0), width: 1, dash: Some(d) };
        let t = Transform::new(Point::mm(1.0, 1.0), Angle::DEG90, true);
        assert!(matches!(line.transformed(&t), Shape::Line { dash: Some(x), .. } if x == d));
        assert!(!serde_json::to_string(&Shape::line(Point::ZERO, Point::ZERO, 1)).unwrap().contains("dash"));
        let json = serde_json::to_string(&line).unwrap();
        assert!(json.contains(r#""dash":{"dash":1000000,"gap":500000}"#), "{json}");
        assert_eq!(serde_json::from_str::<Shape>(&json).unwrap(), line);
    }

    #[test]
    fn dashed_outlines_go_round_corners_evenly() {
        let d = Dash { dash: 1_000_000, gap: 500_000 };
        let w = 200_000;
        // A 3 × 2 mm rectangle: 10 mm round, 6 periods of 1.5 mm stretched to 10/6 mm.
        let r = Shape::Rect { a: Point::ZERO, b: Point::mm(3.0, 2.0), width: w, fill: false, dash: Some(d), radius: 0 };
        let pieces = r.dashes().unwrap();
        let dashes: Vec<f64> = {
            // Pieces meeting at a corner are one dash.
            let mut out: Vec<f64> = Vec::new();
            let mut last: Option<Point> = None;
            for s in &pieces {
                let (a, b) = s.ends();
                match (last, out.last_mut()) {
                    (Some(l), Some(x)) if l == a => *x += s.length(),
                    _ => out.push(s.length()),
                }
                last = Some(b);
            }
            out
        };
        assert_eq!(dashes.len(), 6, "{pieces:?}");
        assert!(dashes.iter().all(|&l| (l - 800_000.0).abs() < 2.0), "{dashes:?}");
        assert_eq!(pieces[0].ends().0, Point::ZERO);
        // A circle's dashes are arcs; filled or too small shapes are drawn whole.
        let c = Shape::Circle { center: Point::ZERO, radius: mm(2.0), width: w, fill: false, dash: Some(d) };
        let arcs = c.dashes().unwrap();
        assert_eq!(arcs.len(), (2.0 * std::f64::consts::PI * 2.0 / 1.5).floor() as usize);
        assert!(arcs.iter().all(|s| matches!(s, Stroke::Arc { radius, .. } if *radius == mm(2.0))));
        let filled = Shape::Circle { center: Point::ZERO, radius: mm(2.0), width: w, fill: true, dash: Some(d) };
        assert!(filled.dashes().is_none());
        let tiny = Shape::Circle { center: Point::ZERO, radius: mm(0.1), width: w, fill: false, dash: Some(d) };
        assert_eq!(tiny.dashes().unwrap().len(), 1);
        // Arcs dash like lines, from their start.
        let arc = Shape::Arc {
            center: Point::ZERO,
            radius: mm(1.0),
            start: Angle::ZERO,
            sweep: -90.0,
            width: w,
            dash: Some(d),
        };
        let arcs = arc.dashes().unwrap();
        assert_eq!(arcs[0].ends().0, Point::mm(1.0, 0.0));
        assert!(matches!(arcs[0], Stroke::Arc { sweep, .. } if (sweep + 0.8f64.to_degrees()).abs() < 1e-6));
        // Transforms keep the dash, also a rectangle turning into a polygon.
        let t = Transform::new(Point::ZERO, Angle::deg(30.0), false);
        assert_eq!(r.transformed(&t).dash(), Some(d));
    }

    #[test]
    fn rounded_rectangles() {
        let (a, b) = (Point::ZERO, Point::mm(4.0, 2.0));
        // Capped at half the shorter edge: the short sides are all arc.
        assert_eq!(corner_radius(a, b, mm(5.0)), mm(1.0));
        assert_eq!(corner_radius(b, a, -1), 0);
        let strokes = rounded_rect_strokes(a, b, mm(1.0));
        assert_eq!(strokes.iter().filter(|s| matches!(s, Stroke::Arc { .. })).count(), 4);
        assert_eq!(strokes.iter().filter(|s| matches!(s, Stroke::Line(..))).count(), 2, "{strokes:?}");
        // A closed path: each piece starts where the one before ends.
        for i in 0..strokes.len() {
            let (end, start) = (strokes[i].ends().1, strokes[(i + 1) % strokes.len()].ends().0);
            assert!((end - start).length() < 2.0, "{i}: {end:?} {start:?}");
        }
        let len: f64 = strokes.iter().map(Stroke::length).sum();
        assert!((len - (2.0 * 2e6 + std::f64::consts::PI * 2e6)).abs() < 10.0, "{len}");
        // Square corners: four lines; the points are the corners.
        assert_eq!(rounded_rect_strokes(a, b, 0).len(), 4);
        assert_eq!(rounded_rect_points(a, b, 0), [a, Point::new(b.x, a.y), b, Point::new(a.x, b.y)]);
        // Points stay on the rounded outline, within the rectangle.
        let pts = rounded_rect_points(a, b, mm(0.5));
        assert!(pts.len() > 8 && pts.iter().all(|p| Rect::from_points(a, b).contains(*p)));
        assert!(!pts.contains(&a), "the corner is cut");

        // Saved only when rounded; turning by other than quarter turns makes a polygon.
        let r = Shape::Rect { a, b, width: 1, fill: false, dash: None, radius: mm(0.5) };
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains(r#""radius":500000"#), "{json}");
        assert_eq!(serde_json::from_str::<Shape>(&json).unwrap(), r);
        assert!(!serde_json::to_string(&Shape::rect(a, b, 1)).unwrap().contains("radius"));
        let quarter = Transform::new(Point::ZERO, Angle::DEG90, false);
        assert!(matches!(r.transformed(&quarter), Shape::Rect { radius: 500_000, .. }));
        let turned = r.transformed(&Transform::new(Point::ZERO, Angle::deg(30.0), false));
        assert!(matches!(turned, Shape::Polygon { ref points, .. } if points.len() == pts.len()));
        assert!(matches!(r.rounded_as_polygon(), Some(Shape::Polygon { .. })));
        assert!(Shape::rect(a, b, 1).rounded_as_polygon().is_none());
        // Dashes go round the corners.
        let mut dashed = r.clone();
        *dashed.dash_mut() = Some(Dash::default());
        assert!(dashed.dashes().unwrap().iter().any(|s| matches!(s, Stroke::Arc { .. })));
    }

    #[test]
    fn inverse_transform() {
        for mirror in [false, true] {
            let t = Transform::new(Point::mm(3.0, -2.0), Angle::deg(30.0), mirror);
            let p = Point::mm(1.5, 0.7);
            let back = t.inverse_point(t.point(p));
            assert!((back.x - p.x).abs() <= 1 && (back.y - p.y).abs() <= 1, "{back:?}");
            let a = Angle::deg(75.0);
            let b = t.inverse_angle(t.angle(a)).degrees().rem_euclid(360.0);
            assert!((b - 75.0).abs() < 1e-9, "{b}");
        }
    }

    #[test]
    fn point_serializes_as_array() {
        assert_eq!(serde_json::to_string(&Point::new(1, -2)).unwrap(), "[1,-2]");
        assert_eq!(serde_json::from_str::<Point>("[3,4]").unwrap(), Point::new(3, 4));
    }

    #[test]
    fn upright_text_turns_around() {
        let t = Text::new("A", Point::ZERO, 1).aligned(HAlign::Left, VAlign::Bottom);
        assert_eq!(t.clone().upright(), t);
        let turned = Text { rotation: Angle::DEG180, ..t.clone() }.upright();
        assert_eq!((turned.rotation, turned.halign, turned.valign), (Angle::ZERO, HAlign::Right, VAlign::Top));
        let down = Text { rotation: Angle::DEG270, ..t }.upright();
        assert_eq!(down.rotation, Angle::DEG90);
    }

    #[test]
    fn angle_normalization() {
        assert_eq!(Angle::deg(-90.0), Angle::DEG270);
        assert_eq!(Angle::deg(720.0), Angle::ZERO);
        assert_eq!(Angle::deg(450.0).quarter_turns(), Some(1));
        assert_eq!(Angle::deg(45.0).quarter_turns(), None);
    }

    #[test]
    fn quarter_rotations_are_exact() {
        let p = Point::new(1_234_567, 89);
        assert_eq!(p.rotated(Angle::DEG90), Point::new(-89, 1_234_567));
        let mut q = p;
        for _ in 0..4 {
            q = q.rotated(Angle::DEG90);
        }
        assert_eq!(q, p);
    }

    #[test]
    fn transform_mirror_then_rotate_then_translate() {
        let t = Transform::new(Point::new(100, 0), Angle::DEG90, true);
        // (10, 0) → mirror (-10, 0) → rotate 90° (0, -10) → translate (100, -10)
        assert_eq!(t.point(Point::new(10, 0)), Point::new(100, -10));
        // Angle 0° → mirrored 180° → +90° = 270°
        assert_eq!(t.angle(Angle::ZERO), Angle::DEG270);
    }
}
