//! Loose ends of tracks, wires and bus wires: an end nothing is attached to can be dragged
//! along the segment's line, which makes the segment longer or shorter.

use std::collections::HashSet;

use model::*;

use crate::connectivity::on_segment_inside;
use crate::copper::{BoardConnectivity, CopperItem, Geo, layer_bit};
use crate::rubber_band::{Kind, Seg};
use crate::track_band::DragStop;

/// The loose end of a straight track, wire or bus wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LooseEnd {
    /// It is the segment's end `a` (else `b`).
    pub is_a: bool,
    pub at: Point,
    /// The segment's other end.
    pub far: Point,
    /// How far back it can go: the other end, or the first thing attached on the way
    /// (a label on a wire).
    pub back: Point,
}

impl LooseEnd {
    /// The end of the segment from `a` to `b` at most `reach` from `p`, loose or not. On
    /// short segments only the outer third counts, so the segment itself can still be
    /// grabbed.
    fn near(a: Point, b: Point, p: Point, reach: Coord) -> Option<LooseEnd> {
        if a == b {
            return None;
        }
        let is_a = (p - a).length() <= (p - b).length();
        let (at, far) = if is_a { (a, b) } else { (b, a) };
        // Along the segment: the pointer may be beside its middle line, or past the end.
        let length = (far - at).length();
        let along = dot(p - at, far - at) as f64 / length;
        (along <= (reach as f64).min(length / 3.0)).then_some(LooseEnd { is_a, at, far, back: far })
    }

    /// The segment's ends `a` and `b` with this one moved by `by`.
    pub fn moved_ends(&self, by: Point) -> (Point, Point) {
        let to = self.at + by;
        if self.is_a { (to, self.far) } else { (self.far, to) }
    }

    /// `t` with this end moved by `by`.
    pub fn moved(&self, t: &Track, by: Point) -> Track {
        let (a, b) = self.moved_ends(by);
        Track { a, b, ..t.clone() }
    }

    /// `by`, or if that is further back than the end can go, the way to there. At the
    /// other end the segment is gone.
    pub fn limit(&self, by: Point) -> Point {
        let all = self.back - self.at;
        if dot(by - all, all) >= 0 { all } else { by }
    }
}

/// The loose end of the straight track `id` at most `reach` from `p`. Lying in a zone
/// doesn't attach an end.
pub fn of_track(project: &Project, copper: &BoardConnectivity, id: Id, p: Point, reach: Coord) -> Option<LooseEnd> {
    let t = project.board.tracks.get(id).filter(|t| t.mid.is_none())?;
    let end = LooseEnd::near(t.a, t.b, p, reach.max(t.width / 2))?;
    is_loose(copper, t, &end).then_some(end)
}

fn is_loose(copper: &BoardConnectivity, t: &Track, end: &LooseEnd) -> bool {
    let item = CopperItem::Track(t.id);
    let Some(own) = copper.get(item) else { return false };
    let cap = Geo::Capsule { a: end.at, b: end.at, r: t.width / 2 };
    !copper.query(cap.bounds()).any(|o| {
        // The track it continues at its other end doesn't count: a piece shorter than its
        // width touches that with both ends.
        let before =
            matches!(o.item, CopperItem::Track(_)) && o.anchors.contains(&end.far) && !o.anchors.contains(&end.at);
        o.item != item
            && o.island == own.island
            && o.layers & layer_bit(t.layer) != 0
            && o.item.connects()
            && !before
            && o.geo.touches(&cap)
    })
}

/// Offsets a drag of the loose `end` of track `id` snaps to: where the track is gone, and
/// where the end meets copper of its net on its line (pad and via centres, track ends,
/// tracks crossing it).
pub fn track_stops(project: &Project, copper: &BoardConnectivity, id: Id, end: &LooseEnd) -> Vec<DragStop> {
    let mut stops = vec![stop(end.back - end.at)];
    let Some(own) = copper.get(CopperItem::Track(id)) else { return stops };
    let Some(net) = own.net else { return stops };
    let dir = end.at - end.far;
    let mut add = |q: Point| {
        // Outwards only: the track itself has nothing attached on the way back.
        if dot(q - end.at, dir) > 0 {
            stops.push(stop(q - end.at));
        }
    };
    for o in copper.items_of_net(net).filter(|o| o.item != own.item && o.layers & own.layers != 0) {
        o.anchors.iter().copied().filter(|&q| cross(dir, q - end.at) == 0).for_each(&mut add);
        let CopperItem::Track(other) = o.item else { continue };
        let Some(other) = project.board.tracks.get(other).filter(|t| t.mid.is_none()) else { continue };
        crossing(end, other.a, other.b).into_iter().for_each(&mut add);
    }
    stops
}

fn stop(offset: Point) -> DragStop {
    DragStop { offset, growth: 1.0 }
}

/// Where the line of `end`'s segment crosses the inside of a-b, if exactly at a whole
/// position.
fn crossing(end: &LooseEnd, a: Point, b: Point) -> Option<Point> {
    let (dir, across) = (end.at - end.far, b - a);
    let turn = cross(dir, across);
    if turn == 0 {
        return None;
    }
    let k = cross(a - end.at, across) as f64 / turn as f64;
    let q = end.at + Point::new((dir.x as f64 * k).round() as Coord, (dir.y as f64 * k).round() as Coord);
    (cross(dir, q - end.at) == 0 && on_segment_inside(q, a, b)).then_some(q)
}

/// The loose end of the wire or bus wire `id` at most `reach` from `p`: no pin, wire,
/// label or anything else is at it. Only on horizontal, vertical and 45° wires (others
/// would leave the grid).
pub fn of_wire(project: &Project, id: ObjectId, p: Point, reach: Coord) -> Option<LooseEnd> {
    let (kind, id) = Kind::of(id)?;
    let w = kind.get(project, id)?;
    let d = w.b - w.a;
    if d.x != 0 && d.y != 0 && d.x.abs() != d.y.abs() {
        return None;
    }
    let mut end = LooseEnd::near(w.a, w.b, p, reach)?;
    let segments = kind.segments(project);
    let mut others = segments.iter().filter(|o| o.id != w.id && o.sheet == w.sheet);
    if others.any(|o| o.a == end.at || o.b == end.at || on_segment_inside(end.at, o.a, o.b)) {
        return None;
    }
    let points = wire_points(project, kind, &w, Rect::from_points(w.a, w.b));
    if points.contains(&end.at) {
        return None;
    }
    // What is attached on the wire (labels don't cut it) stays attached.
    let on_it = points.into_iter().filter(|&q| on_segment_inside(q, w.a, w.b));
    if let Some(q) = on_it.min_by(|&x, &y| (x - end.at).length().total_cmp(&(y - end.at).length())) {
        end.back = q;
    }
    Some(end)
}

/// Offsets a drag of the loose `end` of wire or bus wire `id` snaps to: as far back as it
/// goes, and where it meets something it connects to on its line.
pub fn wire_stops(project: &Project, id: ObjectId, end: &LooseEnd) -> Vec<DragStop> {
    let mut stops = vec![stop(end.back - end.at)];
    let Some((kind, w)) = Kind::of(id).and_then(|(kind, id)| Some((kind, kind.get(project, id)?))) else {
        return stops;
    };
    let segments = kind.segments(project);
    let others = || segments.iter().filter(|o| o.id != w.id && o.sheet == w.sheet);
    let everywhere =
        Rect::from_points(Point::new(Coord::MIN / 4, Coord::MIN / 4), Point::new(Coord::MAX / 4, Coord::MAX / 4));
    let dir = end.at - end.far;
    let on_line = wire_points(project, kind, &w, everywhere)
        .into_iter()
        .chain(others().flat_map(|o| [o.a, o.b]))
        .filter(|&q| cross(dir, q - end.at) == 0);
    let met = on_line.chain(others().filter_map(|o| crossing(end, o.a, o.b)));
    stops.extend(met.filter(|&q| dot(q - end.at, dir) > 0).map(|q| stop(q - end.at)));
    stops
}

/// What else than segments of its `kind` `w` can connect to in `region` of its sheet: pins,
/// sheet pins, bus entries, labels, junctions and (wires) power flags.
fn wire_points(p: &Project, kind: Kind, w: &Seg, region: Rect) -> Vec<Point> {
    let s = &p.schematic;
    let mut out: Vec<Point> =
        kind.pins_in(p, &HashSet::from([w.sheet]), region).into_iter().map(|(_, _, q)| q).collect();
    let labels = s.labels.iter().map(|l| (l.sheet, l.pos));
    let junctions = s.junctions.iter().map(|j| (j.sheet, j.pos));
    let flags = s.power_flags.iter().filter(|_| kind == Kind::Wire).map(|f| (f.sheet, f.pos));
    let here = |&(sheet, q): &(Id, Point)| sheet == w.sheet && region.contains(q);
    out.extend(labels.chain(junctions).chain(flags).filter(here).map(|(_, q)| q));
    out
}

fn dot(a: Point, b: Point) -> i128 {
    a.x as i128 * b.x as i128 + a.y as i128 * b.y as i128
}

fn cross(a: Point, b: Point) -> i128 {
    a.x as i128 * b.y as i128 - a.y as i128 * b.x as i128
}
