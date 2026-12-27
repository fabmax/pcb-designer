//! Taking the copper out of a zone fill that is thinner than the minimum track width.
//!
//! What stays is what a disc of that width reaches staying inside the fill (a morphological
//! opening). Doing that to a whole fill is far too slow on a big board, so the thin spots
//! are looked for first (edges facing each other closer than the width) and only the
//! fill around them is worked on; everything else keeps its exact shape.

use std::collections::BTreeSet;

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
use model::Coord;

use super::{Contour, area};

type P = [f64; 2];
type Shape = Vec<Contour>;

const NONE: Vec<Contour> = Vec::new();

/// Angle step of rounded offsets (rad): their corners are up to 1.2 % off the true circle.
const STEP: f64 = 0.3;

/// `filled` without what is thinner than `width`. Sections joined only by something thinner
/// come out apart.
pub(super) fn without_thin(mut filled: Vec<Shape>, width: Coord) -> Vec<Shape> {
    // What is exactly `width` wide stays.
    let r = (width / 2 - 1_000) as f64;
    if r <= 0.0 {
        return filled;
    }
    let size = width as f64;
    let whole = |s: &Shape| !s.is_empty() && !is_splinter(&s[0], 2.0 * r);
    // Splinters can be too small to have edges facing each other.
    filled.retain(whole);
    let mut tiles = thin_spots(&filled, 2.0 * r, size);
    // Parting two sections takes copper off both, which can leave a thin spot next to it:
    // look again there.
    for _ in 0..4 {
        if tiles.is_empty() {
            break;
        }
        let gaps = pass(&mut filled, &tiles, r, size);
        filled.retain(whole);
        if gaps.is_empty() {
            break;
        }
        let gaps = grown_tiles(&gaps, 2);
        tiles = thin_spots(&filled, 2.0 * r, size);
        tiles.retain(|t| gaps.contains(t));
    }
    filled
}

/// Takes away what is thinner than `2 * r` around `tiles` once; the tiles where that parted
/// sections. `width`, the tiles' size: a little more than `2 * r`.
fn pass(filled: &mut Vec<Shape>, tiles: &Tiles, r: f64, width: f64) -> Tiles {
    // Copper is taken away up to a tile around the spots. Whether a place stays depends on the
    // fill less than `width` away from it: with a tile more, the cut edge of the piece
    // looked at has no influence.
    let near = filled.overlay(&vec![tiles_around(tiles, 2, width)], OverlayRule::Intersect, FillRule::NonZero);
    let mut gaps = Tiles::new();
    let stays = reached(&near, r, |p| {
        gaps.insert(tile(p, width));
    });
    // Overlaying shapes with almost the same edges can take the library minutes, so `filled`
    // only meets shapes whose edges are elsewhere: these are a little outside its own.
    let thin = vec![tiles_around(tiles, 1, width)].overlay(&stays, OverlayRule::Difference, FillRule::NonZero);
    *filled = filled.overlay(&thin, OverlayRule::Difference, FillRule::NonZero);
    gaps
}

/// Tiles (row, column) of a grid.
type Tiles = BTreeSet<(i64, i64)>;

fn tile(p: P, size: f64) -> (i64, i64) {
    ((p[1] / size).floor() as i64, (p[0] / size).floor() as i64)
}

/// The tiles and `n` more on every side.
fn grown_tiles(tiles: &Tiles, n: i64) -> Tiles {
    tiles.iter().flat_map(|&(y, x)| (-n..=n).flat_map(move |dy| (-n..=n).map(move |dx| (y + dy, x + dx)))).collect()
}

/// The tiles and `n` more on every side, as rectangles that don't overlap: outlines around
/// each spot would, by the thousand where two arcs face each other, which makes the
/// overlay take minutes.
fn tiles_around(tiles: &Tiles, n: i64, size: f64) -> Vec<Contour> {
    let grown = grown_tiles(tiles, n);
    // Runs of tiles along each row.
    let mut runs: Vec<(i64, i64, i64)> = Vec::new();
    for (y, x) in grown {
        match runs.last_mut() {
            Some((row, _, end)) if *row == y && *end == x => *end = x + 1,
            _ => runs.push((y, x, x + 1)),
        }
    }
    let at = |i: i64| i as f64 * size;
    runs.into_iter()
        .map(|(y, from, to)| vec![[at(from), at(y)], [at(to), at(y)], [at(to), at(y + 1)], [at(from), at(y + 1)]])
        .collect()
}

fn is_splinter(outer: &Contour, limit: f64) -> bool {
    (0..2).any(|k| {
        let (lo, hi) = extent(outer, k);
        hi - lo < limit
    })
}

/// What discs of radius `r` reach inside `shapes`, and a little more. Places where discs
/// from two sides only overlap in a bridge they can't pass are parted (`parted` gets the corners of the bridge).
fn reached(shapes: &Vec<Shape>, r: f64, mut parted: impl FnMut(P)) -> Vec<Shape> {
    let offset =
        |s: &Vec<Shape>, d: f64| -> Vec<Shape> { s.outline(&OutlineStyle::new(d).line_join(LineJoin::Round(STEP))) };
    // Rounded joins cut inside the true circle by up to 1.2 %: more than that, so that the
    // fill's own edges stay.
    let back = 1.02 * r + 500.0;
    // Where the disc's centre can be, grown back: each on its own, to see where two
    // overlap.
    let cores = offset(shapes, -r);
    let grown: Vec<Shape> = cores.into_iter().flat_map(|core| offset(&vec![core], back)).collect();
    let all = grown.overlay(&NONE, OverlayRule::Subject, FillRule::NonZero);
    let bridges = overlaps(&grown);
    if bridges.is_empty() {
        return all;
    }
    bridges.iter().flatten().flatten().for_each(|&p| parted(p));
    all.overlay(&offset(&bridges, r), OverlayRule::Difference, FillRule::NonZero)
}

/// Where two of `shapes` overlap.
fn overlaps(shapes: &[Shape]) -> Vec<Shape> {
    let bounds: Vec<_> = shapes.iter().map(|s| [extent(&s[0], 0), extent(&s[0], 1)]).collect();
    let mut out = Vec::new();
    for (i, a) in shapes.iter().enumerate() {
        for (j, b) in shapes.iter().enumerate().skip(i + 1) {
            if (0..2).all(|k| bounds[i][k].0 <= bounds[j][k].1 && bounds[j][k].0 <= bounds[i][k].1) {
                out.extend(a.overlay(b, OverlayRule::Intersect, FillRule::NonZero));
            }
        }
    }
    out
}

/// The smallest and largest x (`k` 0) or y (1).
fn extent(c: &Contour, k: usize) -> (f64, f64) {
    c.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p[k]), hi.max(p[k])))
}

fn edges(c: &Contour) -> impl Iterator<Item = (P, P)> + '_ {
    (0..c.len()).map(|i| (c[i], c[(i + 1) % c.len()])).filter(|(a, b)| a != b)
}

/// An edge of the fill, which lies on its left.
struct Edge {
    a: P,
    b: P,
    /// Unit direction.
    d: P,
}

/// The tiles (row, column) of a `size` grid that the fill's edges pass through where another
/// edge is closer than `limit` across the fill.
fn thin_spots(filled: &[Shape], limit: f64, size: f64) -> Tiles {
    let mut all: Vec<Edge> = Vec::new();
    for shape in filled {
        for (i, c) in shape.iter().enumerate() {
            let flip = (area(c) > 0.0) != (i == 0);
            all.extend(edges(c).map(|(a, b)| {
                let (a, b) = if flip { (b, a) } else { (a, b) };
                let l = (b[0] - a[0]).hypot(b[1] - a[1]);
                Edge { a, b, d: [(b[0] - a[0]) / l, (b[1] - a[1]) / l] }
            }));
        }
    }
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    for_each_cell(&all, limit, |cell| {
        for (n, &i) in cell.iter().enumerate() {
            let e = &all[i as usize];
            for &j in &cell[n + 1..] {
                let f = &all[j as usize];
                let dot = e.d[0] * f.d[0] + e.d[1] * f.d[1];
                // Facing each other; the two edges of a corner only when it is sharp (< 60°).
                let joined = e.a == f.b || e.b == f.a;
                if dot < if joined { -0.5 } else { -0.01 } && face(e, f, limit) {
                    pairs.push((i.min(j), i.max(j)));
                }
            }
        }
    });
    pairs.sort_unstable();
    pairs.dedup();
    let mut out = Tiles::new();
    for (i, j) in pairs {
        let (e, f) = (&all[i as usize], &all[j as usize]);
        for (e, f) in [(e, f), (f, e)] {
            // Every quarter tile and the ends; the closest place is an end of one of them.
            let n = ((e.b[0] - e.a[0]).hypot(e.b[1] - e.a[1]) / size * 4.0).ceil().max(1.0);
            for i in 0..=n as usize {
                let p = [0, 1].map(|k| e.a[k] + (e.b[k] - e.a[k]) * i as f64 / n);
                if to_segment(p, f) < limit {
                    out.insert(tile(p, size));
                }
            }
        }
    }
    out
}

/// `e` and `f` are closer than `limit`, with each on the fill's side of the other.
fn face(e: &Edge, f: &Edge, limit: f64) -> bool {
    let left = |e: &Edge, p: P| e.d[0] * (p[1] - e.a[1]) - e.d[1] * (p[0] - e.a[0]);
    let sees = |e: &Edge, f: &Edge| left(e, f.a).max(left(e, f.b)) > 1.0;
    if !sees(e, f) || !sees(f, e) {
        return false;
    }
    // Contours don't cross, so an end of one is the closest.
    let d = to_segment(e.a, f).min(to_segment(e.b, f)).min(to_segment(f.a, e)).min(to_segment(f.b, e));
    d < limit
}

fn to_segment(p: P, e: &Edge) -> f64 {
    let l = (e.b[0] - e.a[0]) * e.d[0] + (e.b[1] - e.a[1]) * e.d[1];
    let t = ((p[0] - e.a[0]) * e.d[0] + (p[1] - e.a[1]) * e.d[1]).clamp(0.0, l);
    (p[0] - e.a[0] - t * e.d[0]).hypot(p[1] - e.a[1] - t * e.d[1])
}

/// Calls `f` with the edges near each cell of a grid: any two closer than `limit` come
/// together in at least one.
fn for_each_cell(edges: &[Edge], limit: f64, mut f: impl FnMut(&[u32])) {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for p in edges.iter().flat_map(|e| [e.a, e.b]) {
        for k in 0..2 {
            (lo[k], hi[k]) = (lo[k].min(p[k] - limit), hi[k].max(p[k] + limit));
        }
    }
    if edges.is_empty() {
        return;
    }
    // About as many cells as edges.
    let size = ((hi[0] - lo[0]) * (hi[1] - lo[1]) / edges.len() as f64).sqrt().max(limit);
    let cols = ((hi[0] - lo[0]) / size) as usize + 1;
    let rows = ((hi[1] - lo[1]) / size) as usize + 1;
    // Each edge is in the cells it passes within half the limit of: the middle between two
    // edges is in a cell of both.
    let grow = limit / 2.0;
    let cells = |e: &Edge, put: &mut dyn FnMut(usize)| {
        let (x0, x1) = (e.a[0].min(e.b[0]), e.a[0].max(e.b[0]));
        let (y0, y1) = (e.a[1].min(e.b[1]), e.a[1].max(e.b[1]));
        let row = |y: f64| (((y - lo[1]) / size) as usize).min(rows - 1);
        let col = |x: f64| (((x - lo[0]) / size) as usize).min(cols - 1);
        for r in row(y0 - grow)..=row(y1 + grow) {
            // Where the edge is while within reach of the row.
            let (from, to) = if y1 - y0 < size {
                (x0, x1)
            } else {
                let bottom = lo[1] + r as f64 * size - grow;
                let x = |y: f64| e.a[0] + (y.clamp(y0, y1) - e.a[1]) * e.d[0] / e.d[1];
                let (p, q) = (x(bottom), x(bottom + size + 2.0 * grow));
                (p.min(q).max(x0), p.max(q).min(x1))
            };
            for c in col(from - grow)..=col(to + grow) {
                put(r * cols + c);
            }
        }
    };
    let mut start = vec![0u32; cols * rows + 1];
    for e in edges {
        cells(e, &mut |c| start[c + 1] += 1);
    }
    for c in 0..cols * rows {
        start[c + 1] += start[c];
    }
    let mut next = start.clone();
    let mut items = vec![0u32; start[cols * rows] as usize];
    for (i, e) in edges.iter().enumerate() {
        cells(e, &mut |c| {
            items[next[c] as usize] = i as u32;
            next[c] += 1;
        });
    }
    for w in start.windows(2) {
        if w[1] - w[0] > 1 {
            f(&items[w[0] as usize..w[1] as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::capsule_contour;
    use super::*;
    use model::Point;

    fn size(shapes: &[Shape]) -> f64 {
        shapes.iter().flatten().map(|c| area(c)).sum::<f64>() / 1e12
    }

    fn largest(shapes: &[Shape]) -> f64 {
        shapes.iter().map(|s| size(std::slice::from_ref(s))).fold(0.0, f64::max)
    }

    /// A 20 mm square with 60 round-ended lines across it in changing directions.
    fn board(seed: u64) -> Vec<Shape> {
        let mut state = seed;
        let mut next = |max: i64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as i64 % max
        };
        let mut lines = Vec::new();
        for _ in 0..60 {
            let a = Point::new(next(20_000_000), next(20_000_000));
            let b = a + Point::new(next(6_000_000) - 3_000_000, next(6_000_000) - 3_000_000);
            lines.push(capsule_contour(a, b, 300_000));
        }
        let square = vec![vec![[0.0, 0.0], [2e7, 0.0], [2e7, 2e7], [0.0, 2e7]]];
        vec![square].overlay(&vec![lines], OverlayRule::Difference, FillRule::NonZero)
    }

    #[test]
    fn working_on_the_thin_spots_gives_what_the_whole_fill_would() {
        let width = 200_000;
        for seed in 1..=4 {
            let filled = board(seed);
            let local = without_thin(filled.clone(), width);
            let whole = reached(&filled, width as f64 / 2.0 - 1_000.0, |_| {});
            let whole = filled.overlay(&whole, OverlayRule::Intersect, FillRule::NonZero);
            // What the thorough way keeps is only lost at pinches (which it doesn't part
            // when the sections are joined elsewhere), ...
            let lost = whole.overlay(&local, OverlayRule::Difference, FillRule::NonZero);
            assert!(largest(&lost) < 0.1, "seed {seed}: {} mm² lost", largest(&lost));
            // ... and what is left besides is only the tips of corners.
            let extra = local.overlay(&whole, OverlayRule::Difference, FillRule::NonZero);
            assert!(largest(&extra) < 0.01, "seed {seed}: {} mm² of thin copper left", largest(&extra));
            // Nothing thin holds sections together any more.
            let again = without_thin(local.clone(), width);
            assert_eq!(again.len(), local.len(), "seed {seed}: sections");
            assert!(size(&filled) - size(&local) > 0.01, "seed {seed}: something was thin");
        }
    }
}
