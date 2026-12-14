//! Images (SVG) as monochrome artwork: the areas of ink that the board's layers and the
//! schematic's frame colour draw.
//!
//! The SVG is parsed by `usvg` (which resolves styles, `use`, shapes and transforms into
//! plain paths), then painted in document order into one set of polygons: paint darker
//! than 50 % grey is ink and adds its area, lighter paint is paper and cuts it away
//! (`invert` swaps the two), paint more than half transparent leaves no mark. Strokes
//! count as the areas they cover, clip paths clip, gradients count as the average of
//! their stops. Texts (convert them to paths first), embedded bitmaps, masks and filters
//! are left out with a warning, and so is what lies outside the page.
//!
//! The result is in the SVG's own units, centred on the origin with y up; [`Art::place`]
//! scales it to a placed image's size and position. Conversions are cached by content.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use model::{Coord, Placement, Point};
use usvg::tiny_skia_path::{self as tsp, PathSegment, PathStroker};

/// A closed polygon, in SVG units.
pub type Contour = Vec<[f64; 2]>;
/// An outline followed by its holes.
pub type Shape = Vec<Contour>;

/// An SVG's ink.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Art {
    /// The document's size (its `width` and `height`, else its `viewBox`), in SVG units.
    pub width: f64,
    pub height: f64,
    /// The areas of ink, centred on the origin, y up.
    pub shapes: Vec<Shape>,
    /// What was left out (texts, bitmaps, …).
    pub warnings: Vec<String>,
}

impl Art {
    /// The ink of an image placed at `at`: each shape's outline and holes, in nm.
    pub fn place(&self, at: &Placement) -> Vec<Vec<Vec<Point>>> {
        let (sx, sy) = self.scale(at);
        let t = at.transform();
        let point = |p: &[f64; 2]| t.point(Point::new((p[0] * sx).round() as Coord, (p[1] * sy).round() as Coord));
        self.shapes.iter().map(|s| s.iter().map(|c| c.iter().map(point).collect()).collect()).collect()
    }

    /// nm per SVG unit, across and up.
    fn scale(&self, at: &Placement) -> (f64, f64) {
        let per = |len: Coord, of: f64| if of > 0.0 { len as f64 / of } else { 0.0 };
        (per(at.size.w, self.width), per(at.size.h, self.height))
    }

    /// The size the SVG asks for (`width` and `height`, CSS pixels at 96 per inch), or 20
    /// mm across when that is under 1 mm or over 200 mm.
    pub fn natural_size(&self) -> model::Size {
        let mm = |px: f64| (px * 25.4 / 96.0 * 1e6).round() as Coord;
        let (w, h) = (mm(self.width), mm(self.height));
        if (1_000_000..=200_000_000).contains(&w.max(h)) && w.min(h) > 0 {
            return model::Size { w, h };
        }
        let scale = 20e6 / w.max(h).max(1) as f64;
        model::Size { w: (w as f64 * scale).round().max(1.0) as Coord, h: (h as f64 * scale).round().max(1.0) as Coord }
    }

    /// The image's size at `width` nm across, keeping its aspect ratio.
    pub fn size_at_width(&self, width: Coord) -> model::Size {
        let h = if self.width > 0.0 { width as f64 * self.height / self.width } else { width as f64 };
        model::Size { w: width, h: h.round() as Coord }
    }
}

/// The ink of `svg`, from the cache when it was converted before. An error when it isn't
/// an SVG that can be read.
pub fn convert(svg: &str, invert: bool) -> Arc<Result<Art, String>> {
    type Cache = HashMap<(u64, bool), Arc<Result<Art, String>>>;
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
    let mut h = model::Fnv1a::default();
    h.update(svg.as_bytes());
    let key = (h.finish(), invert);
    if let Some(hit) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&key)) {
        return hit.clone();
    }
    let art = Arc::new(convert_uncached(svg, invert));
    let mut cache = CACHE.lock().unwrap();
    let cache = cache.get_or_insert_with(HashMap::new);
    if cache.len() > 64 {
        cache.clear();
    }
    cache.insert(key, art.clone());
    art
}

/// [`convert`] without the cache.
pub fn convert_uncached(svg: &str, invert: bool) -> Result<Art, String> {
    if svg.trim().is_empty() {
        return Err("the image file is missing or empty".into());
    }
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|e| format!("not a usable SVG: {e}"))?;
    let (width, height) = (tree.size().width() as f64, tree.size().height() as f64);
    let mut painter = Painter { invert, tolerance: width.max(height) * 1e-4, ink: Vec::new(), warnings: Vec::new() };
    if svg.contains("<text") {
        painter.warn("texts are left out: convert them to paths");
    }
    painter.group(tree.root(), tsp::Transform::identity(), 1.0);
    // What lies outside the page isn't shown (as in a browser).
    let page = vec![vec![vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]]]];
    let ink = intersection(&painter.ink, &page);
    let shapes: Vec<Shape> = ink
        .into_iter()
        .map(|s| {
            s.into_iter().map(|c| c.into_iter().map(|[x, y]| [x - width / 2.0, height / 2.0 - y]).collect()).collect()
        })
        .collect();
    let mut warnings = painter.warnings;
    if warnings.is_empty() && is_blank(&shapes) {
        warnings.push(if invert { "nothing light to draw" } else { "nothing dark to draw" }.into());
    }
    Ok(Art { width, height, shapes, warnings })
}

fn is_blank(shapes: &[Shape]) -> bool {
    shapes.iter().all(|s| s.first().is_none_or(|c| c.len() < 3))
}

struct Painter {
    invert: bool,
    /// How far a flattened curve may stray, in SVG units.
    tolerance: f64,
    /// The ink so far, in SVG units (y down).
    ink: Vec<Shape>,
    warnings: Vec<String>,
}

impl Painter {
    fn warn(&mut self, what: &str) {
        if !self.warnings.iter().any(|w| w == what) {
            self.warnings.push(what.into());
        }
    }

    /// Paint `group`'s children, `ts` being the transform of its parent.
    fn group(&mut self, group: &usvg::Group, ts: tsp::Transform, opacity: f32) {
        let ts = ts.pre_concat(group.transform());
        let opacity = opacity * group.opacity().get();
        if group.mask().is_some() {
            self.warn("masks are ignored");
        }
        if !group.filters().is_empty() {
            self.warn("filters are ignored");
        }
        let Some(clip) = group.clip_path() else {
            self.children(group, ts, opacity);
            return;
        };
        // Paint inside the clip only: what's outside stays as it was.
        let area = self.clip_area(clip, ts);
        let outside = difference(&self.ink, &area);
        self.ink = intersection(&self.ink, &area);
        self.children(group, ts, opacity);
        let inside = intersection(&self.ink, &area);
        self.ink = union(&inside, &outside);
    }

    fn children(&mut self, group: &usvg::Group, ts: tsp::Transform, opacity: f32) {
        for child in group.children() {
            match child {
                usvg::Node::Group(g) => self.group(g, ts, opacity),
                usvg::Node::Path(p) => self.path(p, ts, opacity),
                usvg::Node::Image(_) => self.warn("embedded bitmaps are left out"),
                usvg::Node::Text(_) => self.warn("texts are left out: convert them to paths"),
            }
        }
    }

    fn path(&mut self, path: &usvg::Path, ts: tsp::Transform, opacity: f32) {
        if !path.is_visible() {
            return;
        }
        let fill = |this: &mut Painter| {
            if let Some(f) = path.fill() {
                let ink = this.is_ink(f.paint(), opacity * f.opacity().get());
                let shapes = this.fill_area(path.data(), ts, rule(f.rule()));
                this.paint(shapes, ink);
            }
        };
        let stroke = |this: &mut Painter| {
            if let Some(s) = path.stroke() {
                let ink = this.is_ink(s.paint(), opacity * s.opacity().get());
                if ink.is_some() {
                    let shapes = this.stroke_area(path.data(), s, ts);
                    this.paint(shapes, ink);
                }
            }
        };
        match path.paint_order() {
            usvg::PaintOrder::FillAndStroke => {
                fill(self);
                stroke(self);
            }
            usvg::PaintOrder::StrokeAndFill => {
                stroke(self);
                fill(self);
            }
        }
    }

    /// Ink (`Some(true)`), paper (`Some(false)`) or no mark (`None`).
    fn is_ink(&mut self, paint: &usvg::Paint, opacity: f32) -> Option<bool> {
        let (luminance, alpha) = match paint {
            usvg::Paint::Color(c) => (luminance(*c), 1.0),
            usvg::Paint::LinearGradient(g) => average(g.stops()),
            usvg::Paint::RadialGradient(g) => average(g.stops()),
            usvg::Paint::Pattern(_) => {
                self.warn("patterns count as dark paint");
                (0.0, 1.0)
            }
        };
        (alpha * opacity >= 0.5).then_some((luminance < 0.5) != self.invert)
    }

    fn paint(&mut self, shapes: Vec<Shape>, ink: Option<bool>) {
        match ink {
            Some(true) => self.ink = union(&self.ink, &shapes),
            Some(false) if !self.ink.is_empty() => self.ink = difference(&self.ink, &shapes),
            _ => {}
        }
    }

    /// The area `data` encloses, as simplified shapes.
    fn fill_area(&self, data: &tsp::Path, ts: tsp::Transform, rule: FillRule) -> Vec<Shape> {
        let contours = flatten(data, ts, self.tolerance);
        if contours.is_empty() { Vec::new() } else { contours.simplify_shape(rule) }
    }

    /// The area a stroke of `data` covers (dashed if it is).
    fn stroke_area(&self, data: &tsp::Path, stroke: &usvg::Stroke, ts: tsp::Transform) -> Vec<Shape> {
        // Fine enough that round joins and caps stay within the tolerance.
        let res =
            (PathStroker::compute_resolution_scale(&ts) as f64 / self.tolerance.max(1e-9) * 0.1).clamp(1.0, 1e6) as f32;
        let ts_stroke = stroke.to_tiny_skia();
        let dashed;
        let data = match &ts_stroke.dash {
            Some(dash) => match data.dash(dash, res) {
                Some(d) => {
                    dashed = d;
                    &dashed
                }
                None => return Vec::new(),
            },
            None => data,
        };
        match data.stroke(&ts_stroke, res) {
            Some(outline) => self.fill_area(&outline, ts, FillRule::NonZero),
            None => Vec::new(),
        }
    }

    /// The area of a clip path, in the coordinates `ts` maps to.
    fn clip_area(&self, clip: &usvg::ClipPath, ts: tsp::Transform) -> Vec<Shape> {
        let mut area = self.clip_group(clip.root(), ts.pre_concat(clip.transform()));
        if let Some(inner) = clip.clip_path() {
            area = intersection(&area, &self.clip_area(inner, ts));
        }
        area
    }

    /// Everything `group` draws, as one area (colours don't matter in a clip path).
    fn clip_group(&self, group: &usvg::Group, ts: tsp::Transform) -> Vec<Shape> {
        let mut area = Vec::new();
        for child in group.children() {
            let more = match child {
                usvg::Node::Group(g) => {
                    let ts = ts.pre_concat(g.transform());
                    let inner = self.clip_group(g, ts);
                    match g.clip_path() {
                        Some(c) => intersection(&inner, &self.clip_area(c, ts)),
                        None => inner,
                    }
                }
                usvg::Node::Path(p) if p.is_visible() => {
                    let r = p.fill().map_or(FillRule::NonZero, |f| rule(f.rule()));
                    self.fill_area(p.data(), ts, r)
                }
                _ => Vec::new(),
            };
            area = union(&area, &more);
        }
        area
    }
}

fn rule(r: usvg::FillRule) -> FillRule {
    match r {
        usvg::FillRule::NonZero => FillRule::NonZero,
        usvg::FillRule::EvenOdd => FillRule::EvenOdd,
    }
}

/// Relative luminance of an sRGB colour, 0 (black) to 1 (white).
fn luminance(c: usvg::Color) -> f32 {
    (0.2126 * c.red as f32 + 0.7152 * c.green as f32 + 0.0722 * c.blue as f32) / 255.0
}

/// A gradient's average luminance and opacity.
fn average(stops: &[usvg::Stop]) -> (f32, f32) {
    if stops.is_empty() {
        return (0.0, 0.0);
    }
    let n = stops.len() as f32;
    let l = stops.iter().map(|s| luminance(s.color())).sum::<f32>() / n;
    let a = stops.iter().map(|s| s.opacity().get()).sum::<f32>() / n;
    (l, a)
}

fn overlay(a: &[Shape], b: &[Shape], op: OverlayRule) -> Vec<Shape> {
    let a: Vec<Contour> = a.iter().flatten().cloned().collect();
    let b: Vec<Contour> = b.iter().flatten().cloned().collect();
    a.overlay(&b, op, FillRule::NonZero)
}

fn union(a: &[Shape], b: &[Shape]) -> Vec<Shape> {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_vec(),
        (_, true) => a.to_vec(),
        _ => overlay(a, b, OverlayRule::Union),
    }
}

fn difference(a: &[Shape], b: &[Shape]) -> Vec<Shape> {
    if a.is_empty() || b.is_empty() { a.to_vec() } else { overlay(a, b, OverlayRule::Difference) }
}

fn intersection(a: &[Shape], b: &[Shape]) -> Vec<Shape> {
    if a.is_empty() || b.is_empty() { Vec::new() } else { overlay(a, b, OverlayRule::Intersect) }
}

/// `path`'s subpaths as closed polygons, mapped by `ts` (in f64), curves cut into lines
/// no further than `tolerance` from them.
fn flatten(path: &tsp::Path, ts: tsp::Transform, tolerance: f64) -> Vec<Contour> {
    let map = |p: tsp::Point| {
        let (x, y) = (p.x as f64, p.y as f64);
        [ts.sx as f64 * x + ts.kx as f64 * y + ts.tx as f64, ts.ky as f64 * x + ts.sy as f64 * y + ts.ty as f64]
    };
    let mut out = Vec::new();
    let mut cur: Contour = Vec::new();
    let mut close = |cur: &mut Contour| {
        if cur.len() >= 3 {
            out.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                close(&mut cur);
                cur.push(map(p));
            }
            PathSegment::LineTo(p) => cur.push(map(p)),
            PathSegment::QuadTo(c, p) => {
                let p0 = *cur.last().unwrap_or(&[0.0, 0.0]);
                let (c, p) = (map(c), map(p));
                let n = segments(norm(sub(add(p0, p), scale(c, 2.0))) * 0.25, tolerance);
                for i in 1..=n {
                    let t = i as f64 / n as f64;
                    let u = 1.0 - t;
                    cur.push(add(add(scale(p0, u * u), scale(c, 2.0 * u * t)), scale(p, t * t)));
                }
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let p0 = *cur.last().unwrap_or(&[0.0, 0.0]);
                let (c1, c2, p) = (map(c1), map(c2), map(p));
                let d1 = norm(sub(add(p0, c2), scale(c1, 2.0)));
                let d2 = norm(sub(add(c1, p), scale(c2, 2.0)));
                let n = segments(d1.max(d2) * 0.75, tolerance);
                for i in 1..=n {
                    let t = i as f64 / n as f64;
                    let u = 1.0 - t;
                    let q = add(
                        add(scale(p0, u * u * u), scale(c1, 3.0 * u * u * t)),
                        add(scale(c2, 3.0 * u * t * t), scale(p, t * t * t)),
                    );
                    cur.push(q);
                }
            }
            PathSegment::Close => {
                let start = cur.first().copied();
                close(&mut cur);
                // A subpath continuing after a close starts where the last one did.
                if let Some(s) = start {
                    cur.push(s);
                }
            }
        }
    }
    close(&mut cur);
    out
}

/// Line segments for a curve whose second differences reach `d`.
fn segments(d: f64, tolerance: f64) -> usize {
    ((d / tolerance.max(1e-12)).sqrt().ceil() as usize).clamp(1, 256)
}

fn add(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn scale(a: [f64; 2], f: f64) -> [f64; 2] {
    [a[0] * f, a[1] * f]
}

fn norm(a: [f64; 2]) -> f64 {
    a[0].hypot(a[1])
}
