//! Loose ends of tracks: an end nothing is attached to can be dragged along the track's
//! line, which makes the track longer or shorter.

use model::*;

use crate::connectivity::on_segment_inside;
use crate::copper::{BoardConnectivity, CopperItem, Geo, layer_bit};
use crate::track_band::DragStop;

/// The loose end of a straight track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackEnd {
    /// It is the track's end `a` (else `b`).
    pub is_a: bool,
    pub at: Point,
    /// The track's other end.
    pub far: Point,
}

impl TrackEnd {
    /// The end `is_a` of `t`, loose or not.
    fn of(t: &Track, is_a: bool) -> TrackEnd {
        let (at, far) = if is_a { (t.a, t.b) } else { (t.b, t.a) };
        TrackEnd { is_a, at, far }
    }

    /// `t` with this end moved by `by`.
    pub fn moved(&self, t: &Track, by: Point) -> Track {
        let mut t = t.clone();
        if self.is_a {
            t.a = self.at + by
        } else {
            t.b = self.at + by
        }
        t
    }

    /// `by`, or if that is past the other end, the way to there: the track is gone then.
    pub fn limit(&self, by: Point) -> Point {
        let all = self.far - self.at;
        if dot(by - all, all) >= 0 { all } else { by }
    }
}

/// The loose end of the straight track `id` at most `reach` from `p`. On short tracks only
/// the outer third counts, so the track itself can still be grabbed. Lying in a zone
/// doesn't attach an end.
pub fn loose_end(project: &Project, copper: &BoardConnectivity, id: Id, p: Point, reach: Coord) -> Option<TrackEnd> {
    let t = project.board.tracks.get(id).filter(|t| t.mid.is_none() && t.a != t.b)?;
    let reach = (reach.max(t.width / 2) as f64).min((t.b - t.a).length() / 3.0);
    let end = TrackEnd::of(t, (p - t.a).length() <= (p - t.b).length());
    // Along the track: the pointer may be beside its middle line, or past the end.
    let dir = end.far - end.at;
    if dot(p - end.at, dir) as f64 / dir.length() > reach {
        return None;
    }
    is_loose(copper, t, &end).then_some(end)
}

fn is_loose(copper: &BoardConnectivity, t: &Track, end: &TrackEnd) -> bool {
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
pub fn end_stops(project: &Project, copper: &BoardConnectivity, id: Id, end: &TrackEnd) -> Vec<DragStop> {
    let stop = |offset| DragStop { offset, growth: 1.0 };
    let mut stops = vec![stop(end.far - end.at)];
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
        let across = other.b - other.a;
        let turn = cross(dir, across);
        if turn == 0 {
            continue;
        }
        let k = cross(other.a - end.at, across) as f64 / turn as f64;
        let q = end.at + Point::new((dir.x as f64 * k).round() as Coord, (dir.y as f64 * k).round() as Coord);
        if cross(dir, q - end.at) == 0 && on_segment_inside(q, other.a, other.b) {
            add(q);
        }
    }
    stops
}

fn dot(a: Point, b: Point) -> i128 {
    a.x as i128 * b.x as i128 + a.y as i128 * b.y as i128
}

fn cross(a: Point, b: Point) -> i128 {
    a.x as i128 * b.y as i128 - a.y as i128 * b.x as i128
}
