//! Drawing shapes with clicks, shared by the symbol, footprint, schematic and board
//! editors: line chains, rectangles, circles, arcs and polygons, with the shape being
//! drawn as a ghost under the pointer.

use editor_core::DocCore;
use model::*;

use crate::step_back::take_back;
use crate::tools::LineStyle;

/// What a drawing tool draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Draw {
    /// Click points; the last one again ends the chain.
    Line,
    /// Two corners.
    Rect,
    /// Centre, then a point on the circle.
    Circle,
    /// Centre, start, end.
    Arc,
    /// Click corners; the first or last again closes it.
    Polygon,
}

impl Draw {
    pub const ALL: [Draw; 5] = [Draw::Line, Draw::Rect, Draw::Circle, Draw::Arc, Draw::Polygon];

    pub fn label(self) -> &'static str {
        match self {
            Draw::Line => "Line",
            Draw::Rect => "Rectangle",
            Draw::Circle => "Circle",
            Draw::Arc => "Arc",
            Draw::Polygon => "Polygon",
        }
    }

    /// Usage, for the status bar.
    pub fn hint(self) -> &'static str {
        match self {
            Draw::Line => "Click points · click the last point again or Esc to finish · Backspace one back",
            Draw::Rect => "Click two corners",
            Draw::Circle => "Click center, then a point on the circle",
            Draw::Arc => {
                "Click the centre, the start, then the end (the arc follows the pointer) · / other way · Esc cancel"
            }
            Draw::Polygon => {
                "Click the corners · click the first or last corner again to close · Backspace one back · Esc cancel"
            }
        }
    }

    /// Rectangles, circles and polygons can be filled.
    pub fn can_fill(self) -> bool {
        matches!(self, Draw::Rect | Draw::Circle | Draw::Polygon)
    }
}

/// How new shapes look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub width: Coord,
    /// Solid or dashed (outlines of unfilled shapes).
    pub line: LineStyle,
    /// Rectangles, circles and polygons.
    pub fill: bool,
    /// Rectangles' corner radius.
    pub radius: Coord,
}

impl Style {
    /// The line style on `shape` (a filled shape stays solid).
    fn apply(&self, mut shape: Shape) -> Shape {
        *shape.dash_mut() = if shape.filled() { None } else { self.line.dash() };
        shape
    }
}

/// The shape being drawn: the points clicked so far and the pointer.
#[derive(Clone, Debug, Default)]
pub struct Drawing {
    /// Line chains: the last point; rectangle corner, circle centre, arc centre and start,
    /// polygon corners.
    points: Vec<Point>,
    /// The lines of the chain so far: where each started and its undo step.
    lines: Vec<(Point, Option<u64>)>,
    cursor: Option<Point>,
    /// The arc's sweep so far (degrees, counterclockwise positive), following the pointer
    /// around the centre.
    sweep: f64,
}

impl Drawing {
    /// A shape is half-done (between clicks).
    pub fn in_progress(&self) -> bool {
        !self.points.is_empty()
    }

    /// Drop the shape being drawn.
    pub fn clear(&mut self) {
        self.points.clear();
        self.lines.clear();
    }

    /// The shape the last click finished was added as undo step `undo` (for
    /// [`Self::step_back`] through a line chain).
    pub fn added(&mut self, undo: Option<u64>) {
        if let Some(line) = self.lines.last_mut() {
            line.1 = undo;
        }
    }

    /// Backspace: take back the last point, of a line chain with its line. False when
    /// nothing is being drawn.
    pub fn step_back(&mut self, doc: &mut DocCore) -> Result<bool, String> {
        if let Some(&(start, undo)) = self.lines.last() {
            take_back(doc, undo)?;
            self.lines.pop();
            self.points = vec![start];
            return Ok(true);
        }
        Ok(self.points.pop().is_some())
    }

    /// Track the (snapped) pointer; an arc follows its turn around the centre.
    pub fn hover(&mut self, draw: Draw, p: Option<Point>) {
        if draw == Draw::Arc
            && let ([c, start], Some(p)) = (self.points.as_slice(), p)
        {
            let last = self.cursor.unwrap_or(*start);
            if p != *c && last != *c {
                let delta = angle_of(*c, p) - angle_of(*c, last);
                let delta = (delta + 540.0).rem_euclid(360.0) - 180.0;
                self.sweep = (self.sweep + delta).clamp(-360.0, 360.0);
            }
        }
        self.cursor = p;
    }

    /// `/`: the arc being drawn goes the other way round.
    pub fn flip_arc(&mut self, draw: Draw) {
        if draw == Draw::Arc && self.points.len() == 2 && self.sweep != 0.0 {
            self.sweep -= 360.0 * self.sweep.signum();
        }
    }

    /// A click at the snapped point `p`: the shape it finishes, if any. A line chain goes
    /// on from the new end (clicking the last point again ends it: `in_progress` is false
    /// afterwards).
    pub fn click(&mut self, draw: Draw, p: Point, style: &Style) -> Result<Option<Shape>, String> {
        Ok(self.click_shape(draw, p, style)?.map(|s| style.apply(s)))
    }

    fn click_shape(&mut self, draw: Draw, p: Point, style: &Style) -> Result<Option<Shape>, String> {
        self.cursor = Some(p);
        let width = style.width;
        Ok(match draw {
            Draw::Line => match self.points.last() {
                Some(&prev) if prev == p => {
                    self.clear();
                    None
                }
                Some(&prev) => {
                    self.points = vec![p];
                    self.lines.push((prev, None));
                    Some(style.line.line(prev, p, width))
                }
                None => {
                    self.points.push(p);
                    None
                }
            },
            Draw::Arc => match self.points.len() {
                0 => {
                    self.points.push(p);
                    None
                }
                1 => {
                    if p == self.points[0] {
                        return Err("the start must differ from the centre".into());
                    }
                    self.points.push(p);
                    self.sweep = 0.0;
                    None
                }
                _ => {
                    let arc = self.arc(width).expect("centre and start");
                    if self.sweep.abs() < 0.5 {
                        return Err("move the pointer around the centre to draw the arc".into());
                    }
                    self.points.clear();
                    Some(arc)
                }
            },
            Draw::Polygon => {
                let closes = self.points.first() == Some(&p) || self.points.last() == Some(&p);
                if !closes {
                    self.points.push(p);
                    None
                } else if self.points.len() < 3 {
                    return Err("a polygon needs at least three corners".into());
                } else {
                    let points = std::mem::take(&mut self.points);
                    Some(Shape::Polygon { points, width, fill: style.fill, dash: None })
                }
            }
            Draw::Rect | Draw::Circle => match self.points.first() {
                Some(&first) => {
                    self.points.clear();
                    let shape = two_point(draw, first, p, style);
                    let b = shape.bounds();
                    // A click on the first point again draws nothing.
                    (first != p && (b.width() > 0 || b.height() > 0)).then_some(shape)
                }
                None => {
                    self.points.push(p);
                    None
                }
            },
        })
    }

    /// The shape as it would be with the pointer at `p` (`None` before the first click).
    pub fn ghost(&self, draw: Draw, p: Point, style: &Style) -> Option<Shape> {
        self.ghost_shape(draw, p, style).map(|s| style.apply(s))
    }

    fn ghost_shape(&self, draw: Draw, p: Point, style: &Style) -> Option<Shape> {
        let width = style.width;
        match draw {
            Draw::Line | Draw::Rect | Draw::Circle => {
                let &a = self.points.last()?;
                Some(two_point(draw, a, p, style))
            }
            Draw::Arc => match self.points.as_slice() {
                [] => None,
                [c] => Some(Shape::line(*c, p, width)),
                _ => self.arc(width),
            },
            Draw::Polygon => {
                if self.points.is_empty() {
                    return None;
                }
                let mut points = self.points.clone();
                points.push(p);
                Some(if points.len() == 2 {
                    Shape::line(points[0], points[1], width)
                } else {
                    Shape::Polygon { points, width, fill: false, dash: None }
                })
            }
        }
    }

    /// The arc from the clicked centre and start to the pointer.
    fn arc(&self, width: Coord) -> Option<Shape> {
        let [c, start] = self.points.as_slice() else { return None };
        let radius = (*start - *c).length().round() as Coord;
        Some(Shape::Arc {
            center: *c,
            radius,
            start: Angle::deg(angle_of(*c, *start)),
            sweep: self.sweep,
            width,
            dash: None,
        })
    }
}

/// A line, rectangle or circle from `a` to `b`.
fn two_point(draw: Draw, a: Point, b: Point, style: &Style) -> Shape {
    let (width, fill) = (style.width, style.fill);
    match draw {
        Draw::Circle => Shape::Circle { center: a, radius: (b - a).length().round() as Coord, width, fill, dash: None },
        Draw::Line => style.line.line(a, b, width),
        _ => Shape::Rect { a, b, width, fill, dash: None, radius: style.radius },
    }
}

/// Direction of `p` seen from `c`, degrees counterclockwise from +X.
fn angle_of(c: Point, p: Point) -> f64 {
    ((p.y - c.y) as f64).atan2((p.x - c.x) as f64).to_degrees()
}
