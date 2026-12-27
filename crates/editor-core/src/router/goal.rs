//! Where a leg ends when its target lies in the hulls: the points of their outline closest
//! to the target. Moving the target along an obstacle moves them along its outline, so the
//! track runs beside it.

use model::Point;

use super::hull::Hull;

/// Within this (nm) two corners are the same one, rounded differently.
const SAME: i64 = 3;

/// The points outside all of `hulls` that are locally closest to `target` (each side of a
/// track has one), nearest first. Empty when the target is outside itself.
pub fn nearest_free(target: Point, hulls: &[Hull]) -> Vec<Point> {
    let near = cluster(target, hulls);
    let free = |p: Point| !near.iter().any(|(h, _)| h.contains(p, 0.5));
    let mut out: Vec<Point> = Vec::new();
    // The closest point of a piece of an edge can be its end, where another edge goes on:
    // only closest if it is for that one too.
    let mut ends: Vec<Point> = Vec::new();
    for (i, (hull, bounds)) in near.iter().enumerate() {
        let n = hull.points.len();
        for k in 0..n {
            let (a, b) = (hull.points[k], hull.points[(k + 1) % n]);
            let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
            let foot = ((target.x - a.x) as f64 * dx + (target.y - a.y) as f64 * dy) / (dx * dx + dy * dy);
            // The pieces of the edge outside the other hulls.
            let mut covered: Vec<(f64, f64)> = near
                .iter()
                .enumerate()
                .filter(|(j, (_, other))| *j != i && other.intersects(bounds))
                .filter_map(|(_, (other, _))| other.crossing(a, b, 0.5).map(|c| (c.t_in, c.t_out)))
                .collect();
            covered.push((1.0, 1.0));
            covered.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut from = 0.0_f64;
            for (t_in, t_out) in covered {
                if t_in > from {
                    let t = foot.clamp(from, t_in);
                    let p = on_line(a, b, t);
                    if !free(p) {
                        // Rounded into another hull.
                    } else if t == foot {
                        out.push(p);
                    } else if ends.iter().any(|&e| same(e, p)) {
                        out.push(p);
                    } else {
                        ends.push(p);
                    }
                }
                from = from.max(t_out);
            }
        }
    }
    out.sort_by(|p, q| (*p - target).length().total_cmp(&(*q - target).length()));
    out.dedup_by(|p, q| same(*p, *q));
    out
}

/// The hulls `target` lies in and those overlapping them, directly or through others.
fn cluster(target: Point, hulls: &[Hull]) -> Vec<(&Hull, model::Rect)> {
    let mut rest: Vec<(&Hull, model::Rect)> = hulls.iter().map(|h| (h, super::bounds(&h.points))).collect();
    let mut out: Vec<_> = rest.extract_if(.., |(h, _)| h.contains(target, 0.5)).collect();
    let mut i = 0;
    while i < out.len() {
        let at = out[i].1;
        out.extend(rest.extract_if(.., |(_, b)| b.intersects(&at)));
        i += 1;
    }
    out
}

fn same(p: Point, q: Point) -> bool {
    (p.x - q.x).abs() <= SAME && (p.y - q.y).abs() <= SAME
}

/// The whole-nm point near `t` along `a`–`b` that is closest to the line: exactly on it
/// for edges at multiples of 45°, so that a path along the edge keeps its direction.
fn on_line(a: Point, b: Point, t: f64) -> Point {
    let p = Hull::at(a, b, t);
    let off = |q: &Point| {
        ((b.x - a.x) as i128 * (q.y - a.y) as i128 - (b.y - a.y) as i128 * (q.x - a.x) as i128).unsigned_abs()
    };
    let around = (-1..=1).flat_map(|x| (-1..=1).map(move |y| Point::new(p.x + x, p.y + y)));
    around.min_by_key(|q| (off(q), (q.x - p.x).abs() + (q.y - p.y).abs())).unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_of_a_track() {
        let hull = Hull::grown(&[Point::new(-9000, 0), Point::new(9000, 0)], 1000);
        let goals = nearest_free(Point::new(2000, 300), std::slice::from_ref(&hull));
        assert_eq!(goals[..2], [Point::new(2000, 1000), Point::new(2000, -1000)]);
        assert!(nearest_free(Point::new(2000, 1001), &[hull]).is_empty());
    }

    #[test]
    fn the_inside_of_a_corner() {
        // Two tracks meeting at a right angle: their inner sides meet at (1000, 1000).
        let hulls = [
            Hull::grown(&[Point::ZERO, Point::new(9000, 0)], 1000),
            Hull::grown(&[Point::ZERO, Point::new(0, 9000)], 1000),
        ];
        let goals = nearest_free(Point::new(500, 600), &hulls);
        assert!(same(goals[0], Point::new(1000, 1000)), "{goals:?}");
        // Along one of them the corner isn't it.
        let goals = nearest_free(Point::new(3000, 600), &hulls);
        assert_eq!(goals[0], Point::new(3000, 1000));
        assert!(!goals.iter().any(|&g| same(g, Point::new(1000, 1000))), "{goals:?}");
    }
}
