//! The manufactured board as the Gerber and drill files describe it, for
//! [`render::board3d`]: its outline cut out, holes drilled, and the layers of both sides.
//! Its colours and thickness come from the job file ([`GerberView::stackup`]).

use std::ops::Range;

use gerber::reader::{Image, Prim};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use model::{Finish, LayerId, MaskColor, Point, SilkColor, Stackup};
use render::board3d::{
    BoardLook, BoardScene, BoardVertex, MATERIAL_CAP, MATERIAL_DRILLED, MATERIAL_EDGE, MATERIAL_PLATED, MapChannel,
    ShadowMap,
};
use render::{Color, Instance};
use rstar::RTree;
use rstar::primitives::GeomWithData;

use crate::gerber_view::{GerberView, push_prim};
use crate::style::Theme;

/// Millimetres.
type Contour = Vec<[f64; 2]>;
/// An outline and its holes.
type Shape = Vec<Contour>;

/// Segments of a drilled hole's circle.
const HOLE_SEGMENTS: usize = 48;
/// The mask closes holes up to this size (mm); over larger ones it breaks.
const TENTED: f64 = 0.65;
/// Outline ends this far apart (mm) still meet.
const OUTLINE_GAP: f64 = 0.05;

fn mm(p: Point) -> [f64; 2] {
    [p.x as f64 * 1e-6, p.y as f64 * 1e-6]
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn len(a: [f64; 2]) -> f64 {
    a[0].hypot(a[1])
}

fn area(c: &[[f64; 2]]) -> f64 {
    (0..c.len()).map(|i| (c[i], c[(i + 1) % c.len()])).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>() * 0.5
}

fn segments(c: &[[f64; 2]]) -> impl Iterator<Item = ([f64; 2], [f64; 2])> {
    (0..c.len()).map(|i| (c[i], c[(i + 1) % c.len()]))
}

fn distance_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (d, q) = (sub(b, a), sub(p, a));
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l == 0.0 { 0.0 } else { ((q[0] * d[0] + q[1] * d[1]) / l).clamp(0.0, 1.0) };
    len([q[0] - d[0] * t, q[1] - d[1] * t])
}

/// Is `p` inside (even-odd over all contours)?
fn inside(shapes: &[Shape], p: [f64; 2]) -> bool {
    shapes
        .iter()
        .flatten()
        .flat_map(|c| segments(c))
        .filter(|(a, b)| (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
        .count()
        % 2
        == 1
}

/// The closed loops an outline file's strokes make, along their centre lines: the ends of
/// its lines joined where they meet. Filled regions count as drawn.
fn outline_loops(image: &Image) -> Vec<Contour> {
    let mut loops: Vec<Contour> = Vec::new();
    let mut lines: Vec<([f64; 2], [f64; 2])> = Vec::new();
    for prim in image.objects.iter().filter(|o| o.dark).flat_map(|o| &o.prims) {
        match prim {
            Prim::Line { a, b, .. } if a != b => lines.push((mm(*a), mm(*b))),
            Prim::Polygon(p) => loops.push(p.iter().map(|&q| mm(q)).collect()),
            _ => {}
        }
    }
    let ends = lines.iter().enumerate().flat_map(|(i, (a, b))| [GeomWithData::new(*a, i), GeomWithData::new(*b, i)]);
    let mut open = RTree::bulk_load(ends.collect());
    let mut used = vec![false; lines.len()];
    for start in 0..lines.len() {
        if used[start] {
            continue;
        }
        let mut take = |i: usize, open: &mut RTree<GeomWithData<[f64; 2], usize>>| {
            used[i] = true;
            for end in [lines[i].0, lines[i].1] {
                open.remove(&GeomWithData::new(end, i));
            }
        };
        take(start, &mut open);
        let mut chain = vec![lines[start].0, lines[start].1];
        loop {
            let tail = chain[chain.len() - 1];
            let back = len(sub(tail, chain[0]));
            let next = open.nearest_neighbor(tail).map(|e| (*e.geom(), e.data, len(sub(*e.geom(), tail))));
            match next {
                // Back at the start before anything else is as close.
                _ if chain.len() > 3 && back <= next.map_or(OUTLINE_GAP, |n| n.2.min(OUTLINE_GAP)) => {
                    chain.pop();
                    loops.push(chain);
                    break;
                }
                Some((end, i, gap)) if gap <= OUTLINE_GAP => {
                    let (a, b) = lines[i];
                    take(i, &mut open);
                    chain.push(if end == a { b } else { a });
                }
                // It ends in the open: not an edge of the board.
                _ => break,
            }
        }
    }
    loops.retain(|c| c.len() >= 3 && area(c).abs() > 1e-3);
    loops
}

fn subtract(shapes: &[Shape], holes: &[Contour]) -> Vec<Shape> {
    if holes.is_empty() {
        return shapes.to_vec();
    }
    shapes.to_vec().overlay(&holes.to_vec(), OverlayRule::Difference, FillRule::NonZero)
}

/// The shapes of `image` in `color`: what is dark in the end (objects of clear polarity
/// erase those before them).
fn dark_instances(image: &Image, color: Color) -> Vec<Instance> {
    let mut out = Vec::new();
    if image.objects.iter().all(|o| o.dark) {
        image.objects.iter().flat_map(|o| &o.prims).for_each(|p| push_prim(p, color, &mut out));
        return out;
    }
    let mut shapes: Vec<Shape> = Vec::new();
    for run in image.objects.chunk_by(|a, b| a.dark == b.dark) {
        let contours: Vec<Contour> = run
            .iter()
            .flat_map(|o| &o.prims)
            .flat_map(|p| p.outline(HOLE_SEGMENTS))
            .map(|c| {
                let mut c: Contour = c.into_iter().map(mm).collect();
                // All the same way round: overlapping ones add up.
                if area(&c) < 0.0 {
                    c.reverse();
                }
                c
            })
            .collect();
        let rule = if run[0].dark { OverlayRule::Union } else { OverlayRule::Difference };
        shapes = shapes.overlay(&contours, rule, FillRule::NonZero);
    }
    for shape in shapes {
        let contours: Vec<Vec<[f32; 2]>> =
            shape.iter().map(|c| c.iter().map(|q| [q[0] as f32, q[1] as f32]).collect()).collect();
        out.extend(render::tess::fill_region(&contours, color));
    }
    out
}

/// One drilled hole or slot.
struct Hole {
    /// Counterclockwise.
    outline: Contour,
    center: [f64; 2],
    /// Half its width, and half its length.
    radius: f64,
    reach: f64,
    plated: bool,
    /// Where it starts and ends (height from the board's middle, the top one first).
    z: [f64; 2],
    /// Not covered by solder mask, where it comes out at the top and at the bottom.
    open: [bool; 2],
    /// Comes out at the top and at the bottom.
    through: [bool; 2],
}

/// What an X2 drill file function (`Plated,1,2,Blind`) says: plated, from and to which
/// copper layer.
fn drill_function(function: Option<&str>, name: &str) -> (bool, Option<[usize; 2]>) {
    let Some(f) = function else { return (!name.to_uppercase().contains("NPTH"), None) };
    let parts: Vec<&str> = f.split(',').collect();
    let number = |i: usize| parts.get(i).and_then(|s| s.parse().ok());
    (parts[0] != "NonPlated", number(1).zip(number(2)).map(|(a, b): (usize, usize)| [a.min(b), a.max(b)]))
}

/// Builds the triangles.
struct Mesh {
    origin: [f64; 2],
    vertices: Vec<BoardVertex>,
}

impl Mesh {
    fn vertex(&mut self, p: [f64; 2], z: f64, normal: [f64; 3], material: f32, radius: f64) {
        let p = sub(p, self.origin);
        self.vertices.push(BoardVertex {
            pos: [p[0] as f32, p[1] as f32, z as f32],
            normal: normal.map(|v| v as f32),
            material,
            radius: radius as f32,
        });
    }

    /// The flat side at `z`.
    fn surface(&mut self, shapes: &[Shape], z: f64) -> Range<u32> {
        let start = self.vertices.len() as u32;
        for shape in shapes {
            let local: Vec<Vec<[f32; 2]>> = shape
                .iter()
                .map(|c| c.iter().map(|&p| sub(p, self.origin)).map(|p| [p[0] as f32, p[1] as f32]).collect())
                .collect();
            for (triangle, _) in render::tess::region_triangles(&local) {
                for [x, y] in triangle {
                    self.vertices.push(BoardVertex {
                        pos: [x, y, z as f32],
                        normal: [0.0, 0.0, z.signum() as f32],
                        material: 0.0,
                        radius: 0.0,
                    });
                }
            }
        }
        start..self.vertices.len() as u32
    }

    /// Upright walls along `contour` from `z[1]` up to `z[0]`, facing its right side
    /// (outwards of a counterclockwise one), smooth where it bends gently.
    fn wall(
        &mut self,
        contour: &[[f64; 2]],
        z: [f64; 2],
        radius: f64,
        facing: f64,
        material: impl Fn([f64; 2]) -> f32,
    ) {
        let n = contour.len();
        let normal = |i: usize| {
            let d = sub(contour[(i + 1) % n], contour[i % n]);
            let l = len(d).max(1e-12);
            [facing * d[1] / l, -facing * d[0] / l]
        };
        for i in 0..n {
            let (a, b) = (contour[i], contour[(i + 1) % n]);
            let own = normal(i);
            let with = |other: [f64; 2]| {
                if own[0] * other[0] + own[1] * other[1] < 0.85 {
                    return [own[0], own[1], 0.0];
                }
                let s = [own[0] + other[0], own[1] + other[1]];
                let l = len(s);
                [s[0] / l, s[1] / l, 0.0]
            };
            let (na, nb) = (with(normal(i + n - 1)), with(normal(i + 1)));
            let m = material([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]);
            for (p, z, normal) in
                [(a, z[0], na), (a, z[1], na), (b, z[0], nb), (b, z[0], nb), (a, z[1], na), (b, z[1], nb)]
            {
                self.vertex(p, z, normal, m, radius);
            }
        }
    }

    /// Closes a hole at `z`, facing up or down.
    fn cap(&mut self, hole: &Hole, z: f64, up: f64, material: f32) {
        for (a, b) in segments(&hole.outline) {
            for p in [hole.center, a, b] {
                self.vertex(p, z, [0.0, 0.0, up], material, hole.radius);
            }
        }
    }
}

/// The soft shadow of `board` on what it lies on.
fn shadow(board: &[Shape], origin: [f64; 2], half: [f64; 3]) -> ShadowMap {
    const CELLS: f64 = 160.0;
    let blur = (half[0].max(half[1]) * 0.05).clamp(0.8, 5.0);
    let size = [0, 1].map(|k| 2.0 * (half[k] + 4.0 * blur));
    let cell = size[0].max(size[1]) / CELLS;
    let [w, h] = size.map(|s| (s / cell).ceil().max(1.0) as usize);
    let min = [0, 1].map(|k| -(half[k] + 4.0 * blur));
    let mut v = vec![0f32; w * h];
    for y in 0..h {
        let wy = origin[1] + min[1] + (y as f64 + 0.5) * cell;
        // Even-odd spans of the row.
        let mut cuts: Vec<f64> = board
            .iter()
            .flatten()
            .flat_map(|c| segments(c))
            .filter(|(a, b)| (a[1] > wy) != (b[1] > wy))
            .map(|(a, b)| (a[0] + (wy - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) - origin[0] - min[0]) / cell)
            .collect();
        cuts.sort_by(f64::total_cmp);
        for span in cuts.as_chunks::<2>().0 {
            for x in (span[0].round().max(0.0) as usize)..(span[1].round().max(0.0) as usize).min(w) {
                v[y * w + x] = 1.0;
            }
        }
    }
    // Three box blurs are close to a Gaussian one.
    let r = (blur / cell).round().max(1.0) as isize;
    let pass = |v: &[f32], n: usize, lines: usize, step: usize, line: usize| {
        let mut out = vec![0f32; v.len()];
        for l in 0..lines {
            for i in 0..n as isize {
                let sum: f32 = (i - r..=i + r)
                    .filter(|j| (0..n as isize).contains(j))
                    .map(|j| v[l * line + j as usize * step])
                    .sum();
                out[l * line + i as usize * step] = sum / (2 * r + 1) as f32;
            }
        }
        out
    };
    for _ in 0..3 {
        v = pass(&v, w, h, 1, w);
        v = pass(&v, h, w, w, 1);
    }
    ShadowMap {
        size: [w as u32, h as u32],
        data: v.iter().map(|s| (s * 255.0).round() as u8).collect(),
        rect: [min[0] as f32, min[1] as f32, (w as f64 * cell) as f32, (h as f64 * cell) as f32],
    }
}

impl GerberView {
    /// The board the files make. `None`: they show nothing.
    pub fn board(&self) -> Option<BoardScene> {
        let images = |layer: LayerId| self.files.iter().filter(move |f| f.layer == Some(layer));
        // The outline cut out; without a closed one, everything's extent.
        let loops: Vec<Contour> = images(LayerId::OUTLINE).flat_map(|f| outline_loops(&f.image)).collect();
        let mut shapes: Vec<Shape> = loops.overlay(&Vec::<Contour>::new(), OverlayRule::Subject, FillRule::EvenOdd);
        if shapes.is_empty() {
            let r = self.board_area()?;
            let (a, b) = (mm(r.min), mm(r.max));
            shapes = vec![vec![vec![a, [b[0], a[1]], b, [a[0], b[1]]]]];
        }
        let points = || shapes.iter().flatten().flatten();
        let bound =
            |k: usize| points().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[k]), hi.max(p[k])));
        let (x, y) = (bound(0), bound(1));
        if x.1 - x.0 <= 0.0 || y.1 - y.0 <= 0.0 {
            return None;
        }
        let origin = [(x.0 + x.1) * 0.5, (y.0 + y.1) * 0.5];
        let top = self.stackup.thickness as f64 * 0.5e-6;
        let mut scene = BoardScene::new(origin, [(x.1 - x.0) * 0.5, (y.1 - y.0) * 0.5, top]);

        let holes = self.holes(&shapes, top);
        // Holes cut by the board's edge (castellations) are part of it.
        let edges: Vec<([f64; 2], [f64; 2])> = shapes.iter().flatten().flat_map(|c| segments(c)).collect();
        let (cut, holes): (Vec<Hole>, Vec<Hole>) =
            holes.into_iter().partition(|h| edges.iter().any(|&(a, b)| distance_to_segment(h.center, a, b) <= h.reach));
        let cut_outlines: Vec<Contour> = cut.iter().map(|h| h.outline.clone()).collect();
        let board = subtract(&shapes, &cut_outlines);

        let mut mesh = Mesh { origin, vertices: Vec::new() };
        for contour in board.iter().flat_map(|s| s.iter().enumerate()) {
            let (i, c) = contour;
            // The material lies left of an outline that runs counterclockwise, and left of
            // a hole that runs clockwise.
            let facing = if (area(c) > 0.0) == (i == 0) { 1.0 } else { -1.0 };
            mesh.wall(c, [top, -top], 0.0, facing, |p| {
                let hole = cut.iter().find(|h| segments(&h.outline).any(|(a, b)| distance_to_segment(p, a, b) < 1e-4));
                if hole.is_some_and(|h| h.plated) { MATERIAL_PLATED } else { MATERIAL_EDGE }
            });
        }
        for h in holes.iter().filter(|h| h.open != [false; 2]) {
            let material = if h.plated { MATERIAL_PLATED } else { MATERIAL_DRILLED };
            mesh.wall(&h.outline, h.z, h.radius, -1.0, |_| material);
            for (side, up) in [(0, -1.0), (1, 1.0)] {
                if !h.through[side] {
                    // A blind via ends on copper.
                    mesh.cap(h, h.z[side], up, MATERIAL_PLATED);
                } else if !h.open[side] {
                    mesh.cap(h, h.z[side], up, MATERIAL_CAP);
                }
            }
        }
        scene.walls = 0..mesh.vertices.len() as u32;
        for (side, z) in [(0, top), (1, -top)] {
            let open: Vec<Contour> = holes.iter().filter(|h| h.open[side]).map(|h| h.outline.clone()).collect();
            let range = mesh.surface(&subtract(&board, &open), z);
            if side == 0 { scene.top = range } else { scene.bottom = range }
        }
        scene.vertices = mesh.vertices;
        scene.shadow = shadow(&board, origin, scene.half);

        let sides = [
            (true, LayerId::TOP_COPPER, LayerId::TOP_MASK, LayerId::TOP_SILK),
            (false, LayerId::BOTTOM_COPPER, LayerId::BOTTOM_MASK, LayerId::BOTTOM_SILK),
        ];
        for (is_top, copper, mask, silk) in sides {
            for (channel, layer) in
                [(MapChannel::Copper, copper), (MapChannel::Opening, mask), (MapChannel::Silk, silk)]
            {
                // A mask file's shapes are its openings, whatever polarity it states.
                let mut instances: Vec<Instance> =
                    images(layer).flat_map(|f| dark_instances(&f.image, channel.color())).collect();
                if channel == MapChannel::Opening && images(mask).next().is_none() {
                    let size = [(x.1 - x.0 + 2.0) as f32, (y.1 - y.0 + 2.0) as f32];
                    instances.push(Instance::rect(origin.map(|v| v as f32), size, 0.0, 0.0, channel.color()));
                }
                let id = channel.layer(is_top);
                scene.maps.set_item(id as u64, instances.into_iter().map(|i| (id, i)));
            }
            let id = MapChannel::Tented.layer(is_top);
            let side = usize::from(!is_top);
            let mut dimples = Vec::new();
            for h in holes.iter().filter(|h| h.through[side] && !h.open[side]) {
                let points: Vec<[f32; 2]> = h.outline.iter().map(|p| [p[0] as f32, p[1] as f32]).collect();
                dimples.extend(render::tess::fill_polygon(&points, MapChannel::Tented.color()));
            }
            scene.maps.set_item(id as u64, dimples.into_iter().map(|i| (id, i)));
        }
        Some(scene)
    }

    /// The holes of all drill files on the board.
    fn holes(&self, board: &[Shape], top: f64) -> Vec<Hole> {
        let copper = self.files.iter().filter(|f| f.layer.is_some_and(LayerId::is_copper)).count().max(2);
        let has_mask = [LayerId::TOP_MASK, LayerId::BOTTOM_MASK].map(|l| self.files.iter().any(|f| f.layer == Some(l)));
        let mut out = Vec::new();
        for file in self.files.iter().filter(|f| f.drill) {
            let (plated, span) = drill_function(file.image.file_function(), &file.name);
            let [from, to] = span.unwrap_or([1, copper]);
            let through = [from <= 1, to >= copper];
            if through == [false; 2] {
                continue;
            }
            let height = |layer: usize| top - 2.0 * top * (layer.clamp(1, copper) - 1) as f64 / (copper - 1) as f64;
            for prim in file.image.objects.iter().flat_map(|o| &o.prims) {
                let (a, b, width) = match prim {
                    Prim::Circle { center, diameter } => (mm(*center), mm(*center), *diameter),
                    Prim::Line { a, b, width } => (mm(*a), mm(*b), *width),
                    _ => continue,
                };
                let radius = width as f64 * 0.5e-6;
                let center = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
                let reach = radius + len(sub(b, a)) * 0.5;
                // Over the edge counts too: half holes are drilled exactly on it.
                let on_edge = || {
                    board
                        .iter()
                        .flatten()
                        .flat_map(|c| segments(c))
                        .any(|(p, q)| distance_to_segment(center, p, q) <= reach)
                };
                if radius <= 0.0 || (!inside(board, center) && !on_edge()) {
                    continue;
                }
                let mut outline: Contour = prim.outline(HOLE_SEGMENTS).into_iter().flatten().map(mm).collect();
                outline.dedup();
                if area(&outline) < 0.0 {
                    outline.reverse();
                }
                let at = Point::mm(center[0], center[1]);
                let open = [(0, LayerId::TOP_MASK), (1, LayerId::BOTTOM_MASK)]
                    .map(|(i, mask)| through[i] && (2.0 * radius > TENTED || !has_mask[i] || self.covers(mask, at)));
                out.push(Hole { outline, center, radius, reach, plated, z: [height(from), height(to)], open, through });
            }
        }
        out
    }
}

/// The materials of `stackup`, on a backdrop for `theme`. A finish left to the fab shows
/// as lead-free HASL.
pub fn look(stackup: &Stackup, theme: Theme) -> BoardLook {
    let linear = |hex: u32| {
        [hex >> 16 & 255, hex >> 8 & 255, hex & 255].map(|v| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        })
    };
    let (mask_laminate, mask_copper) = match stackup.mask_color {
        MaskColor::Green => (0x0a4428, 0x176b3d),
        MaskColor::Red => (0x8a1015, 0xbe242a),
        MaskColor::Yellow => (0xb88a12, 0xddb02c),
        MaskColor::Blue => (0x0b2c70, 0x1d52ad),
        MaskColor::White => (0xdcdcd6, 0xecebe6),
        MaskColor::Black => (0x101113, 0x202226),
        MaskColor::Purple => (0x2d1048, 0x512079),
    };
    let silk = match stackup.silk_color {
        SilkColor::White => 0xeeeeea,
        SilkColor::Black => 0x161616,
        SilkColor::Yellow => 0xe5c832,
    };
    let (finish, roughness, lumpy) = match stackup.finish {
        Finish::Hasl => (0xd9dadc, 0.16, 1.0),
        Finish::Unspecified | Finish::HaslLeadFree => (0xdcdad4, 0.20, 1.0),
        Finish::Enig => (0xf0c060, 0.22, 0.3),
        Finish::Osp => (0xe29c74, 0.34, 0.1),
        Finish::ImmersionTin => (0xcfd0d0, 0.42, 0.1),
        Finish::ImmersionSilver => (0xe9e6e0, 0.30, 0.1),
        Finish::None => (0xe8a07c, 0.28, 0.1),
    };
    let (backdrop, shadow) = match theme {
        Theme::Dark => ([0x4a4e55, 0x1e2024], 0.72),
        Theme::Light => ([0xf3f4f5, 0xc9cdd2], 0.5),
    };
    BoardLook {
        mask_laminate: linear(mask_laminate),
        mask_copper: linear(mask_copper),
        silk: linear(silk),
        finish: linear(finish),
        roughness,
        lumpy,
        backdrop: backdrop.map(linear),
        shadow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gerber::reader::Object;

    fn strokes(lines: &[[f64; 4]]) -> Image {
        let object = |l: &[f64; 4]| Object {
            dark: true,
            dcode: Some(10),
            prims: vec![Prim::Line { a: Point::mm(l[0], l[1]), b: Point::mm(l[2], l[3]), width: 100_000 }],
            flash: None,
            attributes: None,
        };
        Image { objects: lines.iter().map(object).collect(), ..Default::default() }
    }

    #[test]
    fn outlines_join_in_any_order_and_direction() {
        // A square drawn out of order, one line backwards and a corner 0.01 mm open; a
        // cutout in it, and a stray line.
        let image = strokes(&[
            [0.0, 0.0, 10.0, 0.0],
            [10.0, 10.0, 0.0, 10.0],
            [10.0, 10.0, 10.01, 0.0],
            [0.0, 10.0, 0.0, 0.0],
            [4.0, 4.0, 6.0, 4.0],
            [6.0, 4.0, 5.0, 6.0],
            [5.0, 6.0, 4.0, 4.0],
            [20.0, 0.0, 25.0, 0.0],
        ]);
        let loops = outline_loops(&image);
        let mut sizes: Vec<usize> = loops.iter().map(Vec::len).collect();
        sizes.sort();
        assert_eq!(sizes, [3, 4], "{loops:?}");
        let shapes: Vec<Shape> = loops.overlay(&Vec::<Contour>::new(), OverlayRule::Subject, FillRule::EvenOdd);
        assert!(inside(&shapes, [1.0, 1.0]));
        assert!(!inside(&shapes, [5.0, 4.5]), "the cutout");
        assert!(!inside(&shapes, [-1.0, 5.0]));
    }

    #[test]
    fn clear_objects_erase() {
        let mut image = strokes(&[[0.0, 0.0, 10.0, 0.0], [5.0, -1.0, 5.0, 1.0], [0.0, 0.0, 1.0, 0.0]]);
        image.objects[1].dark = false;
        let out = dark_instances(&image, Color::rgb(255, 0, 0));
        let covers = |x: f32| {
            out.iter().any(|i| {
                let (a, b, c) = (i.p0, i.p1, [i.r, i.r2]);
                let side = |p: [f32; 2], q: [f32; 2]| (q[0] - p[0]) * (0.0 - p[1]) - (q[1] - p[1]) * (x - p[0]);
                let s = [side(a, b), side(b, c), side(c, a)];
                s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
            })
        };
        assert!(covers(2.01) && covers(8.01) && covers(0.51));
        assert!(!covers(5.0));
    }

    #[test]
    fn drill_functions() {
        assert_eq!(drill_function(Some("Plated,1,4,PTH"), "a.drl"), (true, Some([1, 4])));
        assert_eq!(drill_function(Some("NonPlated,1,2,NPTH"), "a.drl"), (false, Some([1, 2])));
        assert_eq!(drill_function(None, "board-NPTH.drl"), (false, None));
    }
}
