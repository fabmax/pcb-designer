//! Keep tracks attached while board objects move (the board side of
//! [`rubber_band`](crate::rubber_band)). Planned from the geometry before the move.
//!
//! * A track end inside the copper of a moved pad or via (on the track's layer) moves by
//!   the same transform. On a translation of a straight track, the whole track moves
//!   along, keeping its direction, and its far end slides along the line of the next
//!   track, if exactly one straight, non-parallel track continues there and nothing else
//!   is there. Otherwise the track stretches.
//! * An end of a moved track that sat on copper staying put slides the same way along a
//!   single straight, non-parallel neighbour track (keeping 45° and 90° corners), or a
//!   new track joins it back to the old point (on a pad, a via, a branch, or next to a
//!   parallel or arc neighbour).
//! * Pushed past the neighbour's far end, the neighbour disappears and the end slides along
//!   the track after it, or the neighbour comes back leaning the other way (see
//!   [`slide`]). A drag replays from its start, so moving back brings everything back.
//!
//! Arc tracks keep their bulge when their ends move (see [`Track::set_ends`]).

use std::collections::{HashMap, HashSet};

use model::*;

use crate::CommandError;
use crate::copper::{Geo, LayerMask, footprint_copper, layer_bit, via_geo, via_layers};
use crate::segment_tidy::pads_near;
use crate::transaction::Transaction;

/// Grid cell size for indexing track ends (1 mm).
const CELL: Coord = 1_000_000;

fn cell(p: Point) -> (Coord, Coord) {
    (p.x.div_euclid(CELL), p.y.div_euclid(CELL))
}

pub(crate) struct BoardPlan {
    /// Unmoved tracks with ends on moved copper: (track, end `a` moves, end `b` moves,
    /// the neighbour the far end slides along).
    followers: Vec<(Id, bool, bool, Option<Id>)>,
    /// Ends of moved tracks on copper staying put: (track, end `a`?, point, the neighbour
    /// to slide along).
    held: Vec<(Id, bool, Point, Option<Id>)>,
    /// Where moved tracks and followers ended before the move: something still has to be
    /// attached there, so slides don't remove the tracks meeting there.
    pinned: HashSet<(LayerId, Point)>,
}

/// Plan how tracks stay attached when `ids` move by `t`.
pub(crate) fn plan(p: &Project, ids: &[ObjectId], t: &Transform) -> BoardPlan {
    let b = &p.board;
    let mut plan = BoardPlan { followers: Vec::new(), held: Vec::new(), pinned: HashSet::new() };
    let moved_tracks: HashSet<Id> =
        ids.iter().filter_map(|id| if let ObjectId::Track(i) = id { Some(*i) } else { None }).collect();
    let moved_vias: HashSet<Id> =
        ids.iter().filter_map(|id| if let ObjectId::Via(i) = id { Some(*i) } else { None }).collect();
    let moved_fps: HashSet<Id> =
        ids.iter().filter_map(|id| if let ObjectId::Footprint(i) = id { Some(*i) } else { None }).collect();
    if moved_tracks.is_empty() && moved_vias.is_empty() && moved_fps.is_empty() {
        return plan;
    }
    let translation = (!t.mirror && t.rotation.degrees() == 0.0).then_some(t.offset);

    // Copper: moving and staying.
    let mut moving: Vec<(LayerMask, Geo)> = Vec::new();
    let mut staying: Vec<(LayerMask, Geo)> = Vec::new();
    for f in b.footprints.iter() {
        let into = if moved_fps.contains(&f.id) && !f.locked { &mut moving } else { &mut staying };
        // Staying copper is only needed around moved tracks.
        if !moved_fps.contains(&f.id) && moved_tracks.is_empty() {
            continue;
        }
        into.extend(footprint_copper(p, f).into_iter().map(|(_, l, g)| (l, g)));
    }
    for v in b.vias.iter() {
        let entry = (via_layers(b, v), via_geo(v));
        if moved_vias.contains(&v.id) {
            moving.push(entry);
        } else if !moved_tracks.is_empty() {
            staying.push(entry);
        }
    }
    let on = |copper: &[(LayerMask, Geo)], layer: LayerId, q: Point| {
        let bit = layer_bit(layer);
        copper.iter().any(|(l, g)| l & bit != 0 && g.bounds().contains(q) && g.contains(q))
    };

    // Track ends: exact (layer, point) and by grid cell.
    let mut ends: HashMap<(LayerId, Point), Vec<Id>> = HashMap::new();
    let mut cells: HashMap<(Coord, Coord), Vec<(Id, bool)>> = HashMap::new();
    for tr in b.tracks.iter() {
        ends.entry((tr.layer, tr.a)).or_default().push(tr.id);
        ends.entry((tr.layer, tr.b)).or_default().push(tr.id);
        if !moved_tracks.contains(&tr.id) {
            cells.entry(cell(tr.a)).or_default().push((tr.id, true));
            cells.entry(cell(tr.b)).or_default().push((tr.id, false));
        }
    }

    // The neighbour track `me`'s end at `q` slides along: the single other track there,
    // straight, not parallel to `dir` and staying put (`stays`), with no copper there.
    let slide_along = |me: Id, layer: LayerId, q: Point, dir: Point, stays: &dyn Fn(Id) -> bool| -> Option<Id> {
        let others: Vec<Id> = ends.get(&(layer, q))?.iter().copied().filter(|&i| i != me).collect();
        let [n] = others[..] else { return None };
        let nt = b.tracks.get(n).filter(|_| stays(n))?;
        if nt.mid.is_some() || on(&staying, layer, q) || on(&moving, layer, q) {
            return None;
        }
        let nd = nt.b - nt.a;
        let cross = dir.x as i128 * nd.y as i128 - dir.y as i128 * nd.x as i128;
        (cross != 0).then_some(n)
    };

    // Followers: unmoved track ends on moving copper.
    let mut follow: HashMap<Id, (bool, bool)> = HashMap::new();
    for (_, geo) in &moving {
        let r = geo.bounds();
        let (lo, hi) = (cell(r.min), cell(r.max));
        for cx in lo.0..=hi.0 {
            for cy in lo.1..=hi.1 {
                for &(id, is_a) in cells.get(&(cx, cy)).into_iter().flatten() {
                    let Some(tr) = b.tracks.get(id) else { continue };
                    let q = if is_a { tr.a } else { tr.b };
                    if on(&moving, tr.layer, q) {
                        let e = follow.entry(id).or_default();
                        if is_a { e.0 = true } else { e.1 = true }
                    }
                }
            }
        }
    }
    let mut followers: Vec<(Id, bool, bool, Option<Id>)> = Vec::new();
    for (&id, &(a, bb)) in &follow {
        let Some(tr) = b.tracks.get(id) else { continue };
        let slide = match (translation, a, bb, tr.mid) {
            (Some(_), true, false, None) => slide_along(id, tr.layer, tr.b, tr.b - tr.a, &|i| {
                !follow.contains_key(&i) && !moved_tracks.contains(&i)
            }),
            (Some(_), false, true, None) => slide_along(id, tr.layer, tr.a, tr.b - tr.a, &|i| {
                !follow.contains_key(&i) && !moved_tracks.contains(&i)
            }),
            _ => None,
        };
        followers.push((id, a, bb, slide));
    }
    followers.sort_by_key(|f| f.0);
    plan.followers = followers;

    // Held ends of moved tracks.
    for tr in b.tracks.iter().filter(|tr| moved_tracks.contains(&tr.id)) {
        for (is_a, q) in [(true, tr.a), (false, tr.b)] {
            let at = ends.get(&(tr.layer, q)).map_or(&[][..], Vec::as_slice);
            if at.iter().any(|&i| i != tr.id && moved_tracks.contains(&i)) || on(&moving, tr.layer, q) {
                continue; // moves rigidly
            }
            let neighbours = at.iter().filter(|&&i| i != tr.id).count();
            if neighbours == 0 && !on(&staying, tr.layer, q) {
                continue; // dangling
            }
            let slide = match (translation, tr.mid) {
                (Some(_), None) => slide_along(tr.id, tr.layer, q, tr.b - tr.a, &|i| !moved_tracks.contains(&i)),
                _ => None,
            };
            plan.held.push((tr.id, is_a, q, slide));
        }
    }
    let followers = plan.followers.iter().map(|f| f.0);
    for tr in moved_tracks.iter().copied().chain(followers).filter_map(|id| b.tracks.get(id)) {
        plan.pinned.extend([(tr.layer, tr.a), (tr.layer, tr.b)]);
    }
    plan
}

/// Carry out `plan` after the objects moved by `t`.
pub(crate) fn apply(tx: &mut Transaction, plan: BoardPlan, t: &Transform) -> Result<(), CommandError> {
    let BoardPlan { followers, held, pinned } = plan;
    for held in held.chunk_by(|x, y| x.0 == y.0) {
        slide_or_join(tx, held, &pinned)?;
    }
    for (id, a_moves, b_moves, neighbour) in followers {
        let Some(tr) = tx.project().board.tracks.get(id).cloned() else { continue };
        let mut new = tr.clone();
        if a_moves && b_moves {
            new.a = t.point(tr.a);
            new.b = t.point(tr.b);
            new.mid = tr.mid.map(|m| t.point(m));
        } else {
            let (q, far) = if a_moves { (tr.a, tr.b) } else { (tr.b, tr.a) };
            let to = t.point(q);
            // The track keeps its direction: its far end moves to where the shifted line
            // meets the neighbour.
            let far_to = neighbour
                .and_then(|n| slide(tx.project(), &pinned, n, far, far + (to - q), far - q))
                .filter(|s| dot(s.to - to, far - q) > 0);
            match far_to {
                Some(s) => {
                    if a_moves {
                        new.set_ends(to, s.to)
                    } else {
                        new.set_ends(s.to, to)
                    }
                    s.apply(tx)?;
                }
                None if a_moves => new.set_ends(to, far),
                None => new.set_ends(far, to),
            }
        }
        if new.a == new.b {
            tx.remove(ObjectId::Track(id))?;
        } else if new != tr {
            tx.replace(Object::Track(new))?;
        }
    }
    Ok(())
}

/// Attach the `held` ends of one moved track. Both ends are worked out from the track as it
/// was moved, before either slides: one may slide past where the other was until then.
fn slide_or_join(
    tx: &mut Transaction,
    held: &[(Id, bool, Point, Option<Id>)],
    pinned: &HashSet<(LayerId, Point)>,
) -> Result<(), CommandError> {
    let Some(tr) = held.first().and_then(|h| tx.project().board.tracks.get(h.0)).cloned() else { return Ok(()) };
    let dir = tr.b - tr.a;
    let slide_end = |p: &Project, &(_, is_a, q, neighbour): &(Id, bool, Point, Option<Id>)| {
        let (at, dir) = if is_a { (tr.a, tr.a - tr.b) } else { (tr.b, dir) };
        slide(p, pinned, neighbour?, q, at, dir)
    };
    // Where the ends go. An end that would turn the track around doesn't slide.
    let to = |is_a: bool| {
        let h = held.iter().find(|h| h.1 == is_a)?;
        slide_end(tx.project(), h).map(|s| s.to)
    };
    let (mut a, mut b) = (to(true), to(false));
    let forward = |a: Option<Point>, b: Option<Point>| dot(b.unwrap_or(tr.b) - a.unwrap_or(tr.a), dir) > 0;
    if !forward(a, b) {
        if a.is_some() && forward(None, b) {
            a = None;
        } else if b.is_some() && forward(a, None) {
            b = None;
        } else {
            (a, b) = (None, None);
        }
    }
    let mut new = tr.clone();
    for h in held {
        let &(_, is_a, q, _) = h;
        let moved_end = if is_a { tr.a } else { tr.b };
        // Again, as the first end may have changed the tracks the second slides along.
        let slides = if is_a { a.is_some() } else { b.is_some() };
        if let Some(s) = slides.then(|| slide_end(tx.project(), h)).flatten() {
            if is_a {
                new.set_ends(s.to, new.b)
            } else {
                new.set_ends(new.a, s.to)
            }
            s.apply(tx)?;
        } else if moved_end != q {
            tx.insert(Object::Track(Track::straight(tr.layer, q, moved_end, tr.width)))?;
        }
    }
    if new.a == new.b {
        tx.remove(ObjectId::Track(tr.id))?;
    } else if new != tr {
        tx.replace(Object::Track(new))?;
    }
    Ok(())
}

/// An offset of a dragged track at which a section next to it is gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragStop {
    pub offset: Point,
    /// How much longer the section gets per length the track is away from `offset`.
    pub growth: f64,
}

/// Where dragging the straight track `id` across itself makes sections next to it
/// disappear: its line then runs through their far ends.
pub fn drag_stops(p: &Project, id: Id) -> Vec<DragStop> {
    let Some(tr) = p.board.tracks.get(id).filter(|t| t.mid.is_none() && t.a != t.b) else { return Vec::new() };
    let plan = plan(p, &[ObjectId::Track(id)], &Transform::new(Point::ZERO, Angle::ZERO, false));
    let dir = tr.b - tr.a;
    // Where the track's ends are at an offset.
    let end_at = |is_a: bool, offset: Point| {
        let (q, dir) = if is_a { (tr.a, tr.a - tr.b) } else { (tr.b, dir) };
        plan.held
            .iter()
            .find(|h| h.1 == is_a)
            .and_then(|h| slide(p, &plan.pinned, h.3?, q, q + offset, dir))
            .map_or(q + offset, |s| s.to)
    };
    let mut stops = Vec::new();
    for &(_, _, q, neighbour) in &plan.held {
        let (mut next, mut near) = (neighbour.and_then(|n| p.board.tracks.get(n)), q);
        let mut last = 0i128;
        while let Some(n) = next {
            let far = if n.a == near { n.b } else { n.a };
            let away = cross(dir, far - q);
            // Further out on the same side only: turning back, it's not passed.
            if away == 0 || away.signum() * last.signum() < 0 || away.abs() <= last.abs() {
                break;
            }
            let offset = across(far - q, dir);
            if dot(end_at(false, offset) - end_at(true, offset), dir) > 0 {
                let v = far - near;
                let length = |v: Point| (v.x as f64).hypot(v.y as f64);
                let growth = length(v) * length(dir) / cross(dir, v).abs() as f64;
                stops.push(DragStop { offset, growth });
            }
            last = away;
            next = if n.locked { None } else { next_track(p, &plan.pinned, n, far) };
            near = far;
        }
    }
    stops
}

/// The part of `v` across `dir`. For a 45° `dir` a line through the result is exactly the
/// one through `v`: rounding both coordinates could miss it by a nanometre.
fn across(v: Point, dir: Point) -> Point {
    let k = cross(dir, v) as f64 / dot(dir, dir) as f64;
    let mut out = Point::new((-k * dir.y as f64).round() as Coord, (k * dir.x as f64).round() as Coord);
    if dir.x == dir.y {
        out.y = out.x + v.y - v.x;
    } else if dir.x == -dir.y {
        out.y = v.x + v.y - out.x;
    }
    out
}

fn cross(a: Point, b: Point) -> i128 {
    a.x as i128 * b.y as i128 - a.y as i128 * b.x as i128
}

/// Where a track's end slides to, and what that does to the tracks it slides along.
struct Slide {
    to: Point,
    /// The track that ends at `to` now, and whether with its end `a`.
    along: (Track, bool),
    /// Tracks passed on the way: they have no length left.
    passed: Vec<Id>,
}

impl Slide {
    fn apply(self, tx: &mut Transaction) -> Result<(), CommandError> {
        for id in self.passed {
            tx.remove(ObjectId::Track(id))?;
        }
        set_end(tx, &self.along.0, self.along.1, self.to)
    }
}

/// Slide the end of a straight track along its neighbour `first`, which met it at `q`. The
/// track's line now runs through `at` in direction `dir` (towards the sliding end).
///
/// The end goes where that line meets the neighbour. If that is past the neighbour's far
/// end, the neighbour has shrunk to nothing, and the end goes on along the next track. The
/// neighbour is kept, mirrored about `dir` (so the corners keep their angles), where there
/// is no next track to go on along (a pad, a via, a branch, an arc), it is parallel, or
/// meeting it would take a sharp corner.
///
/// `None` if the lines are parallel. The caller checks that the track doesn't turn around.
fn slide(p: &Project, pinned: &HashSet<(LayerId, Point)>, first: Id, q: Point, at: Point, dir: Point) -> Option<Slide> {
    let mut n = p.board.tracks.get(first)?;
    let mut near = q;
    let mut passed = Vec::new();
    loop {
        let near_is_a = n.a == near;
        let far = if near_is_a { n.b } else { n.a };
        let (to, r) = meet(at, dir, far, near - far)?;
        if r > 0.0 {
            let to = unless_rounding(to, far);
            return Some(Slide { to, along: (n.clone(), near_is_a), passed });
        }
        let next = next_track(p, pinned, n, far).filter(|next| {
            let v = if next.a == far { next.b - far } else { next.a - far };
            // Beyond its start (`r` < 0 seen from there) the next track gets longer.
            !n.locked && meet(at, dir, far, v).is_some_and(|(_, r)| r >= 0.0 || dot(dir, v) >= 0)
        });
        let Some(next) = next else {
            let (to, _) = meet(at, dir, far, mirrored(near - far, dir))?;
            let to = unless_rounding(to, far);
            return Some(Slide { to, along: (n.clone(), near_is_a), passed });
        };
        passed.push(n.id);
        if passed.contains(&next.id) {
            return None; // a closed loop
        }
        (n, near) = (next, far);
    }
}

/// `to`, or `far` if only rounding keeps them apart (no neighbour a nanometre long).
fn unless_rounding(to: Point, far: Point) -> Point {
    let d = to - far;
    if d.x.abs().max(d.y.abs()) <= 2 { far } else { to }
}

/// The track going on from `n`'s end at `q`: the only other one there, straight, with
/// nothing else attached.
fn next_track<'a>(p: &'a Project, pinned: &HashSet<(LayerId, Point)>, n: &Track, q: Point) -> Option<&'a Track> {
    if pinned.contains(&(n.layer, q)) {
        return None;
    }
    let mut others = p.board.tracks.iter().filter(|t| t.id != n.id && t.layer == n.layer && (t.a == q || t.b == q));
    let next = others.next().filter(|t| t.mid.is_none())?;
    if others.next().is_some() {
        return None;
    }
    let bit = layer_bit(n.layer);
    let covers = |layers: LayerMask, geo: &Geo| layers & bit != 0 && geo.bounds().contains(q) && geo.contains(q);
    let covered = p.board.vias.iter().any(|v| covers(via_layers(&p.board, v), &via_geo(v)))
        || pads_near(p, Rect::from_points(q, q)).iter().any(|(layers, geo)| covers(*layers, geo));
    (!covered).then_some(next)
}

/// Where the line through `at` along `u` meets the one through `from` along `v`, and how
/// far along `v` that is (1: at `from + v`). `None` if they are parallel.
fn meet(at: Point, u: Point, from: Point, v: Point) -> Option<(Point, f64)> {
    let f = |p: Point| (p.x as f64, p.y as f64);
    let (d, u, v) = (f(at - from), f(u), f(v));
    let cross = v.0 * u.1 - v.1 * u.0;
    if cross == 0.0 {
        return None;
    }
    let r = (d.0 * u.1 - d.1 * u.0) / cross;
    Some((from + Point::new((r * v.0).round() as Coord, (r * v.1).round() as Coord), r))
}

/// `v` mirrored about the direction `axis`.
fn mirrored(v: Point, axis: Point) -> Point {
    let k = 2.0 * dot(v, axis) as f64 / dot(axis, axis) as f64;
    Point::new((k * axis.x as f64).round() as Coord, (k * axis.y as f64).round() as Coord) - v
}

fn dot(a: Point, b: Point) -> i128 {
    a.x as i128 * b.x as i128 + a.y as i128 * b.y as i128
}

fn set_end(tx: &mut Transaction, tr: &Track, is_a: bool, to: Point) -> Result<(), CommandError> {
    let Some(cur) = tx.project().board.tracks.get(tr.id).cloned() else { return Ok(()) };
    let mut new = cur.clone();
    if is_a {
        new.set_ends(to, cur.b)
    } else {
        new.set_ends(cur.a, to)
    }
    if new.a == new.b {
        tx.remove(ObjectId::Track(tr.id))?;
        return Ok(());
    }
    tx.replace(Object::Track(new))
}
