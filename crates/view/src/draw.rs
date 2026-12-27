//! Painter: converts model shapes and text into render instances and tracks bounds.

use model::{Coord, HAlign, Point, Rect, Shape, Stroke, Text, VAlign};
use render::font::{self, HAlign as FH, VAlign as FV};
use render::{Color, Instance, LayerId};

pub(crate) fn mmf(p: Point) -> [f32; 2] {
    [(p.x as f64 * 1e-6) as f32, (p.y as f64 * 1e-6) as f32]
}

fn len(c: Coord) -> f32 {
    (c as f64 * 1e-6) as f32
}

#[derive(Default)]
pub(crate) struct Painter {
    /// What it draws in (the dark theme by default: set it, `Painter::new`).
    pub style: crate::style::Style,
    pub out: Vec<(LayerId, Instance)>,
    /// Bounds used for hit testing (text is excluded unless added explicitly).
    pub bounds: Option<Rect>,
    /// Texts drawn for hit testing (an object's own text: a label's name, a field), with
    /// variables substituted: what in-place editing edits.
    pub texts: Vec<DrawnText>,
    /// Leave out the first of those texts (it is being edited in place), though it
    /// still counts for `texts` and the bounds.
    pub hide_text: bool,
}

impl Painter {
    /// A painter drawing in `style`.
    pub fn new(style: &crate::style::Style) -> Painter {
        Painter { style: style.clone(), ..Painter::default() }
    }

    pub fn clear(&mut self) {
        self.out.clear();
        self.bounds = None;
        self.texts.clear();
        self.hide_text = false;
    }

    pub fn grow(&mut self, r: Rect) {
        self.bounds = Some(match self.bounds {
            Some(b) => b.union(r),
            None => r,
        });
    }

    pub fn push(&mut self, layer: LayerId, inst: Instance) {
        self.out.push((layer, inst));
    }

    pub fn line(&mut self, layer: LayerId, a: Point, b: Point, width: Coord, color: Color) {
        self.push(layer, Instance::line(mmf(a), mmf(b), len(width), color));
        self.grow(Shape::line(a, b, width).bounds());
    }

    pub fn circle(&mut self, layer: LayerId, c: Point, r: Coord, color: Color) {
        self.push(layer, Instance::circle(mmf(c), len(r), color));
        self.grow(Rect::around(c, r));
    }

    pub fn shape(&mut self, layer: LayerId, shape: &Shape, color: Color, fill_layer: Option<(LayerId, Color)>) {
        if let Some(pieces) = shape.dashes() {
            let width = shape.stroke_width();
            for s in pieces {
                self.push(layer, stroke(s, width, color));
            }
            self.grow(shape.bounds());
            return;
        }
        match shape {
            Shape::Line { a, b, width, .. } => self.push(layer, Instance::line(mmf(*a), mmf(*b), len(*width), color)),
            Shape::Arc { center, radius, start, sweep, width, .. } => self.push(
                layer,
                stroke(Stroke::Arc { center: *center, radius: *radius, start: *start, sweep: *sweep }, *width, color),
            ),
            Shape::Circle { center, radius, width, fill, .. } => {
                if *fill {
                    let (l, c) = fill_layer.unwrap_or((layer, color));
                    self.push(l, Instance::circle(mmf(*center), len(radius + width / 2), c));
                }
                if !*fill || fill_layer.is_some() {
                    self.push(layer, Instance::circle_outline(mmf(*center), len(*radius), len(*width), color));
                }
            }
            Shape::Rect { a, b, width, fill, radius, .. } => {
                let r = Rect::from_points(*a, *b);
                let corner = model::corner_radius(*a, *b, *radius);
                if *fill {
                    let (l, c) = fill_layer.unwrap_or((layer, color));
                    let size = [len(r.width() + width), len(r.height() + width)];
                    let round = if corner > 0 { len(corner + width / 2) } else { 0.0 };
                    self.push(l, Instance::rect(mmf(r.center()), size, round, 0.0, c));
                }
                if !*fill || fill_layer.is_some() {
                    for s in model::rounded_rect_strokes(*a, *b, *radius) {
                        self.push(layer, stroke(s, *width, color));
                    }
                }
            }
            Shape::Polygon { points, width, fill, .. } => {
                if *fill {
                    let (l, c) = fill_layer.unwrap_or((layer, color));
                    let pts: Vec<[f32; 2]> = points.iter().map(|&q| mmf(q)).collect();
                    for inst in render::tess::fill_polygon(&pts, c) {
                        self.push(l, inst);
                    }
                }
                for i in 0..points.len() {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    self.push(layer, Instance::line(mmf(a), mmf(b), len(*width), color));
                }
            }
        }
        self.grow(shape.bounds());
    }

    /// Filled polygon without outline.
    pub fn fill(&mut self, layer: LayerId, points: impl IntoIterator<Item = Point>, color: Color) {
        let pts: Vec<[f32; 2]> = points.into_iter().map(mmf).collect();
        for inst in render::tess::fill_polygon(&pts, color) {
            self.push(layer, inst);
        }
    }

    /// An image (SVG) in one colour, its ink converted by `editor_core::art`. One that
    /// can't be drawn (a broken or missing file, nothing to draw) shows its box crossed
    /// out. The bounds are the box.
    pub fn image(&mut self, layer: LayerId, svg: &str, at: &model::Placement, color: Color) {
        let art = editor_core::art::convert(svg, at.invert);
        let corners = at.corners();
        match art.as_ref() {
            Ok(art) if !art.shapes.is_empty() => {
                for shape in art.place(at) {
                    let contours: Vec<Vec<[f32; 2]>> =
                        shape.iter().map(|c| c.iter().map(|&p| mmf(p)).collect()).collect();
                    for inst in render::tess::fill_region(&contours, color) {
                        self.push(layer, inst);
                    }
                }
            }
            _ => {
                let faint = color.with_alpha(0x90);
                let w = (at.size.w.min(at.size.h) / 50).clamp(20_000, 200_000);
                for i in 0..4 {
                    self.push(layer, Instance::line(mmf(corners[i]), mmf(corners[(i + 1) % 4]), len(w), faint));
                }
                self.push(layer, Instance::line(mmf(corners[0]), mmf(corners[2]), len(w), faint));
                self.push(layer, Instance::line(mmf(corners[1]), mmf(corners[3]), len(w), faint));
            }
        }
        for c in corners {
            self.grow(Rect { min: c, max: c });
        }
    }

    /// Draw text. `subst` replaces `${REF}`-style variables.
    pub fn text(&mut self, layer: LayerId, t: &Text, color: Color, subst: &dyn Fn(&str) -> String, hit: bool) {
        self.text_on(layer, t, color, subst, hit, false);
    }

    /// Draw text on board layer `board`: mirrored about its anchor on the bottom (it reads
    /// from below, as the Gerber files have it).
    pub fn board_text(
        &mut self,
        layer: LayerId,
        board: model::board::LayerId,
        t: &Text,
        color: Color,
        subst: &dyn Fn(&str) -> String,
        hit: bool,
    ) {
        self.text_on(layer, t, color, subst, hit, board.is_bottom());
    }

    /// Draw text (no variables, no hit area), mirrored about its anchor when `mirror`.
    pub fn text_mirrored(&mut self, layer: LayerId, t: &Text, color: Color, mirror: bool) {
        self.text_on(layer, t, color, &|s| s.to_string(), false, mirror);
    }

    fn text_on(
        &mut self,
        layer: LayerId,
        t: &Text,
        color: Color,
        subst: &dyn Fn(&str) -> String,
        hit: bool,
        mirror: bool,
    ) {
        let s = subst(&t.text);
        if s.is_empty() {
            return;
        }
        let h = match t.halign {
            HAlign::Left => FH::Left,
            HAlign::Center => FH::Center,
            HAlign::Right => FH::Right,
        };
        let v = match t.valign {
            VAlign::Bottom => FV::Bottom,
            VAlign::Center => FV::Center,
            VAlign::Top => FV::Top,
        };
        let p = font::Placement {
            origin: mmf(t.pos),
            height: len(t.size),
            rotation: t.rotation.radians() as f32,
            halign: h,
            valign: v,
            bold: t.bold,
            mirror,
        };
        let shown = !(hit && self.hide_text && self.texts.is_empty());
        // What the glyphs cover: the hit area. Without the room the font leaves for
        // descenders and between letters, which would cover the part beside a small label.
        let mut ink = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        font::text_triangles(&s, &p, |([a, b, c], edges)| {
            for [x, y] in [a, b, c] {
                ink = [ink[0].min(x), ink[1].min(y), ink[2].max(x), ink[3].max(y)];
            }
            if shown {
                self.push(layer, Instance::triangle(a, b, c, edges, color));
            }
        });
        if hit {
            self.texts.push(DrawnText { text: Text { text: s.clone(), ..t.clone() }, color, mirror });
        }
        if hit && ink[0] <= ink[2] {
            let point = |x: f32, y: f32| Point::mm(x as f64, y as f64);
            self.grow(Rect::from_points(point(ink[0], ink[1]), point(ink[2], ink[3])));
        } else if hit {
            // Only blanks: the box of advances, descender to cap top, rotated.
            let [mut x0, y0, mut x1, y1] = font::text_box(&s, p.height, h, v);
            if mirror {
                (x0, x1) = (-x1, -x0);
            }
            let (sin, cos) = p.rotation.sin_cos();
            let corner = |x: f32, y: f32| {
                Point::mm((p.origin[0] + x * cos - y * sin) as f64, (p.origin[1] + x * sin + y * cos) as f64)
            };
            let c = [corner(x0, y0), corner(x1, y0), corner(x1, y1), corner(x0, y1)];
            self.grow(Rect::from_points(c[0], c[2]).union(Rect::from_points(c[1], c[3])));
        }
    }
}

/// A text as a [`Painter`] drew it, for editing it in place.
#[derive(Clone, Debug)]
pub struct DrawnText {
    pub text: Text,
    pub color: Color,
    /// Mirrored about its anchor (on a bottom layer).
    pub mirror: bool,
}

pub(crate) use model::fill_fields as substitute;

/// A line or arc piece of an outline.
fn stroke(s: Stroke, width: Coord, color: Color) -> Instance {
    match s {
        Stroke::Line(a, b) => Instance::line(mmf(a), mmf(b), len(width), color),
        Stroke::Arc { center, radius, start, sweep } => Instance::arc(
            mmf(center),
            len(radius),
            start.radians() as f32,
            sweep.to_radians() as f32,
            len(width),
            color,
        ),
    }
}
