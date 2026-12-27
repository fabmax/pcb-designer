//! Smoothing: a path made shorter and with fewer corners where it stays clear. Walking
//! round hulls leaves the outline's corners in a path (walls along a hull's sides, steps
//! round each obstacle); smoothing replaces runs of corners by the shortest octilinear
//! connection (one segment, or a straight and a diagonal one either way round), then
//! cuts the square corners left at 45°. The path's ends stay; it never turns back on
//! itself more sharply than a square corner.

use model::Point;

use super::walk::{length, simplify};

/// Most corners a shortcut replaces at once (longer runs are taken in steps).
const WINDOW: usize = 8;

/// Most passes over the path.
const PASSES: usize = 4;

/// A shortcut must save this much length (nm) unless it saves a corner.
const GAIN: f64 = 1000.0;

/// `path` smoothed: `clear(segments)` says whether new copper along `segments` (a path
/// from a corner kept to a corner kept) breaks no rule.
pub fn smooth(path: Vec<Point>, clear: &mut dyn FnMut(&[Point]) -> bool) -> Vec<Point> {
    smooth_between(path, &[], clear)
}

/// [`smooth`], but the corners `held` stay, and so do the lines the path takes from and to
/// them (they may get shorter): only what's between changes.
pub fn smooth_between(path: Vec<Point>, held: &[Point], clear: &mut dyn FnMut(&[Point]) -> bool) -> Vec<Point> {
    let mut path = simplify(path);
    for _ in 0..PASSES {
        let before = path.len();
        let shortened = shortcuts(&mut path, held, clear);
        let cut = chamfers(&mut path, held, clear);
        if !shortened && !cut && path.len() == before {
            break;
        }
    }
    path
}

/// The corners and ends of `path` that a change of the line `old` left alone: still there,
/// with the line running the same way on both sides.
pub fn untouched(old: &[Point], path: &[Point]) -> Vec<Point> {
    let mut out = Vec::new();
    let mut from = 0;
    for (i, &p) in old.iter().enumerate() {
        let Some(at) = (from..path.len()).find(|&k| path[k] == p) else { continue };
        let before = match (i.checked_sub(1), at.checked_sub(1)) {
            (Some(a), Some(b)) => same_way(p, old[a], path[b]),
            (a, b) => a.is_none() && b.is_none(),
        };
        let after = match (old.get(i + 1), path.get(at + 1)) {
            (Some(&a), Some(&b)) => same_way(p, a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if before && after {
            out.push(p);
            from = at + 1;
        }
    }
    out
}

/// Do `a` and `b` lie in the same direction from `p` (to rounding)?
fn same_way(p: Point, a: Point, b: Point) -> bool {
    let (u, v) = (a - p, b - p);
    let cross = (u.x as i128 * v.y as i128 - u.y as i128 * v.x as i128).unsigned_abs() as f64;
    let dot = u.x as i128 * v.x as i128 + u.y as i128 * v.y as i128;
    // How far the nearer one is off the line to the other.
    dot > 0 && cross <= 2.0 * u.length().max(v.length())
}

/// Replace runs of corners by shorter connections; whether any was.
fn shortcuts(path: &mut Vec<Point>, held: &[Point], clear: &mut dyn FnMut(&[Point]) -> bool) -> bool {
    let mut any = false;
    let mut i = 0;
    while i + 2 < path.len() {
        let mut taken = false;
        // Not past a held corner.
        let far = (i + WINDOW + 1).min(path.len() - 1);
        let far = (i + 1..far).find(|&k| held.contains(&path[k])).unwrap_or(far);
        for j in (i + 2..=far).rev() {
            let old = length(&path[i..=j]);
            for way in connections(path[i], path[j]) {
                let corners = way.len() - 2;
                let saves_corner = corners < j - i - 1;
                let new = length(&way);
                if !(new < old - GAIN || (saves_corner && new <= old + 1.0)) {
                    continue;
                }
                if !fits(path, i, j, &way) || !holds(path, held, i, j, &way) || !clear(&way) {
                    continue;
                }
                let mut next = path[..i].to_vec();
                next.extend_from_slice(&way);
                next.extend_from_slice(&path[j + 1..]);
                *path = simplify(next);
                taken = true;
                break;
            }
            if taken {
                break;
            }
        }
        any |= taken;
        if !taken {
            i += 1;
        }
    }
    any
}

/// Cut square corners at 45° (the whole shorter side, half or a quarter of it); whether
/// any was.
fn chamfers(path: &mut Vec<Point>, held: &[Point], clear: &mut dyn FnMut(&[Point]) -> bool) -> bool {
    let mut any = false;
    let mut i = 1;
    while i + 1 < path.len() {
        match chamfer(path, held, i, clear) {
            Some(cut) => {
                *path = simplify(cut);
                any = true;
                i = 1; // corners shifted
            }
            None => i += 1,
        }
    }
    any
}

fn chamfer(path: &[Point], held: &[Point], i: usize, clear: &mut dyn FnMut(&[Point]) -> bool) -> Option<Vec<Point>> {
    if held.contains(&path[i]) {
        return None;
    }
    let (a, b, c) = (path[i - 1], path[i], path[i + 1]);
    let (u, v) = (dir(a, b), dir(b, c));
    if u.x * v.x + u.y * v.y != 0 {
        return None; // not a square corner
    }
    let most = steps(a, b).min(steps(b, c));
    for k in [most, most / 2, most / 4] {
        if k < super::SLACK {
            break;
        }
        let (p, q) = (b - Point::new(u.x * k, u.y * k), b + Point::new(v.x * k, v.y * k));
        // Something of the line at a held corner stays.
        if (p == a && held.contains(&a)) || (q == c && held.contains(&c)) {
            continue;
        }
        // Only the new copper needs checking: from the corner before to the one after.
        if clear(&[a, p, q, c]) {
            let mut cut = path[..i].to_vec();
            cut.extend([p, q]);
            cut.extend_from_slice(&path[i + 1..]);
            return Some(cut);
        }
    }
    None
}

/// Octilinear ways from `a` to `b`: one segment if it's a 45° multiple (to rounding),
/// else a straight and a diagonal segment, either way round.
fn connections(a: Point, b: Point) -> Vec<Vec<Point>> {
    let d = b - a;
    let (dx, dy) = (d.x.abs(), d.y.abs());
    if dx == 0 || dy == 0 || dx.abs_diff(dy) <= 2 {
        return vec![vec![a, b]];
    }
    let m = dx.min(dy);
    let diag = Point::new(d.x.signum() * m, d.y.signum() * m);
    vec![vec![a, a + diag, b], vec![a, b - diag, b]]
}

/// Does `way` join the path at corners `i` and `j` without turning more sharply than a
/// square corner?
fn fits(path: &[Point], i: usize, j: usize, way: &[Point]) -> bool {
    let turn_ok = |p: Point, q: Point, r: Point| {
        let (u, v) = (q - p, r - q);
        u.x as i128 * v.x as i128 + u.y as i128 * v.y as i128 >= 0
    };
    (i == 0 || turn_ok(path[i - 1], way[0], way[1]))
        && (j + 1 == path.len() || turn_ok(way[way.len() - 2], way[way.len() - 1], path[j + 1]))
}

/// Does `way` leave a held corner `i`, and reach a held corner `j`, on the line the path
/// takes there now?
fn holds(path: &[Point], held: &[Point], i: usize, j: usize, way: &[Point]) -> bool {
    (!held.contains(&path[i]) || same_way(path[i], path[i + 1], way[1]))
        && (!held.contains(&path[j]) || same_way(path[j], path[j - 1], way[way.len() - 2]))
}

fn dir(p: Point, q: Point) -> Point {
    Point::new((q.x - p.x).signum(), (q.y - p.y).signum())
}

fn steps(p: Point, q: Point) -> i64 {
    (q.x - p.x).abs().max((q.y - p.y).abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: i64, y: i64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn steps_round_nothing_become_one_dog_leg() {
        // A staircase with nothing in the way.
        let stairs = vec![p(0, 0), p(1000, 0), p(1000, 1000), p(2000, 1000), p(2000, 2000), p(10_000, 2000)];
        let s = smooth(stairs, &mut |_| true);
        assert_eq!(s.len(), 3, "{s:?}");
        assert_eq!((s[0], s[2]), (p(0, 0), p(10_000, 2000)));
    }

    #[test]
    fn keeps_what_is_needed() {
        // A detour round a block between x 4000..6000, y -500..500: nothing may enter it.
        let block = |w: &[Point]| {
            w.windows(2).all(|s| {
                let (a, b) = (s[0], s[1]);
                // Sample the segment.
                (0..=100).all(|k| {
                    let t = k as f64 / 100.0;
                    let x = a.x as f64 + (b.x - a.x) as f64 * t;
                    let y = a.y as f64 + (b.y - a.y) as f64 * t;
                    !(x > 4000.0 && x < 6000.0 && y > -500.0 && y < 500.0)
                })
            })
        };
        let detour = vec![p(0, 0), p(3000, 0), p(3000, 600), p(7000, 600), p(7000, 0), p(10_000, 0)];
        let s = smooth(detour.clone(), &mut |w| block(w));
        assert!(block(&s), "{s:?}");
        assert!(length(&s) < length(&detour), "{s:?}");
        for w in s.windows(3) {
            let (u, v) = (w[1] - w[0], w[2] - w[1]);
            assert!(u.x * v.x + u.y * v.y > 0, "45° turns only: {s:?}");
        }
    }

    #[test]
    fn only_what_changed_is_smoothed() {
        // Stairs that could all go, and a step pushed into the first one.
        let old = vec![p(0, 0), p(9000, 0), p(12_000, 3000), p(12_000, 9000), p(20_000, 9000), p(20_000, 15_000)];
        let mut path = old.clone();
        path.splice(1..1, [p(3000, 0), p(3000, 500), p(5000, 500), p(5000, 0)]);
        let held = untouched(&old, &path);
        assert_eq!(held, old);
        let s = smooth_between(path.clone(), &held, &mut |_| true);
        assert_eq!(s, old, "the step goes, the rest stays");
        assert!(smooth(path, &mut |_| true).len() < old.len(), "without holding it doesn't");
        // A corner where the line leaves another way than before is no longer held.
        let mut turned = old.clone();
        turned[1] = p(9000, 100);
        assert_eq!(untouched(&old, &turned), old[3..].to_vec());
    }

    #[test]
    fn a_plain_dog_leg_stays_as_it_is() {
        let leg = vec![p(0, 0), p(5000, 0), p(8000, 3000)];
        assert_eq!(smooth(leg.clone(), &mut |_| true), leg);
    }
}
