//! The interactive router (design in design/connectivity.md, "Router"): obstacle hulls around the copper
//! of other nets and keepouts, and a track leg that walks round them. Pure: it reads the
//! project and its board connectivity and says where the leg goes; the Route tool adds it.

pub mod goal;
pub mod hull;
pub mod line;
pub mod shove;
pub mod smooth;
pub mod walk;

use model::*;

use crate::copper::{BoardConnectivity, Copper, CopperItem, LayerMask, layer_bit};
use crate::route_check::{self, Clash, Probe};
use hull::Hull;

/// Extra room the router keeps beyond the clearance (nm), so rounding to whole nm never
/// takes a path below it.
const SLACK: Coord = 10;

/// How the Route tool deals with copper in the way.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RouteMode {
    /// Show the clash and refuse the click.
    Highlight,
    /// Push other nets' tracks aside (going round what can't move).
    Shove,
    /// Go round obstacles.
    #[default]
    Walkaround,
}

impl RouteMode {
    pub const ALL: &[RouteMode] = &[RouteMode::Highlight, RouteMode::Shove, RouteMode::Walkaround];

    pub fn label(self) -> &'static str {
        match self {
            RouteMode::Highlight => "Highlight collisions",
            RouteMode::Shove => "Shove",
            RouteMode::Walkaround => "Walk around",
        }
    }

    pub fn next(self) -> RouteMode {
        let i = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// A leg as the router lays it.
#[derive(Clone, Debug, PartialEq)]
pub struct Routed {
    /// The centre line, from the leg's start; a single point when nothing fits.
    pub points: Vec<Point>,
    /// It gets to the end asked for (else it stops short).
    pub reached: bool,
    /// What the straight leg runs into, when it stops short.
    pub blocked: Option<Clash>,
    /// Lines and vias pushed aside (Shove).
    pub shoved: shove::Shoved,
}

/// The leg along `points` laid in `mode` (Shove or Walkaround; Highlight takes it as it
/// is): see [`walkaround`] and [`shove`].
#[allow(clippy::too_many_arguments)]
pub fn route(
    project: &Project,
    copper: &BoardConnectivity,
    mode: RouteMode,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    points: &[Point],
    via: Option<(Coord, LayerMask)>,
) -> Routed {
    match mode {
        RouteMode::Highlight => {
            Routed { points: points.to_vec(), reached: true, blocked: None, shoved: Default::default() }
        }
        RouteMode::Walkaround => walkaround(project, copper, layer, width, net, points),
        RouteMode::Shove => shove_leg(project, copper, layer, width, net, points, via, None),
    }
}

/// A leg from `points[0]` on `layers[0]` to a via (diameter, layers) at `points[1]`, and on
/// from there on `layers[1]` to `points[2]`, laid in `mode`: both parts. There is no second
/// one when the first stops short (the via is at its end then). The first has the pushes
/// of both.
#[allow(clippy::too_many_arguments)]
pub fn route_through_via(
    project: &Project,
    copper: &BoardConnectivity,
    mode: RouteMode,
    layers: [LayerId; 2],
    width: Coord,
    net: Option<&str>,
    points: [Point; 3],
    via: (Coord, LayerMask),
) -> (Routed, Option<Routed>) {
    let [start, corner, end] = points;
    let mut first = route(project, copper, mode, layers[0], width, net, &[start, corner], Some(via));
    if !first.reached {
        return (first, None);
    }
    let on = [corner, end];
    let mut second = match mode {
        RouteMode::Shove => {
            let before = shove::Before { layer: layers[0], path: &first.points, via };
            shove_leg(project, copper, layers[1], width, net, &on, None, Some(before))
        }
        _ => route(project, copper, mode, layers[1], width, net, &on, None),
    };
    let shoved = std::mem::take(&mut second.shoved);
    if second.points.len() > 1 {
        first.shoved = shoved;
    }
    (first, Some(second))
}

/// The leg along `points` on `layers[1]`, laid in `mode`, of a track that comes from
/// `layers[0]` through a via (diameter, layers) at `points[0]` (`None`: something there
/// joins them already). Just the via when the leg ends where it starts.
#[allow(clippy::too_many_arguments)]
pub fn route_from_via(
    project: &Project,
    copper: &BoardConnectivity,
    mode: RouteMode,
    layers: [LayerId; 2],
    width: Coord,
    net: Option<&str>,
    points: &[Point],
    via: Option<(Coord, LayerMask)>,
) -> Routed {
    let start = points[0];
    if points.iter().all(|&p| p == start) {
        let shoved = match via {
            // What it can't push is for `check_via` to say.
            Some((d, mask)) if mode == RouteMode::Shove => {
                shove_via(project, copper, layers[0], net, start, d, mask).map_err(Some)
            }
            _ => Ok(Default::default()),
        };
        let reached = shoved.is_ok();
        let (shoved, blocked) = shoved.map_or_else(|c| (Default::default(), c), |s| (s, None));
        return Routed { points: vec![start], reached, blocked, shoved };
    }
    match via {
        Some(via) if mode == RouteMode::Shove => {
            let before = shove::Before { layer: layers[0], path: &points[..1], via };
            shove_leg(project, copper, layers[1], width, net, points, None, Some(before))
        }
        _ => route(project, copper, mode, layers[1], width, net, points, None),
    }
}

/// The leg along `points` walked round what can't be pushed (pads, vias, locked tracks,
/// arcs, keepouts), pushing the tracks in its way aside. Where they can't give way, the
/// leg stops at the furthest point that works.
pub fn shove(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    points: &[Point],
) -> Routed {
    shove_leg(project, copper, layer, width, net, points, None, None)
}

/// [`shove`] with a via (diameter, layers) at the leg's end that pushes too (and moves
/// back with the end where the leg stops short), and the part of the track laid `before` it.
#[allow(clippy::too_many_arguments)]
pub fn shove_leg(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    points: &[Point],
    via: Option<(Coord, LayerMask)>,
    before: Option<shove::Before>,
) -> Routed {
    // A frame or two at most, the search for where to stop included.
    let deadline = web_time::Instant::now() + SHOVE_TIME;
    let attempt =
        |path: &[Point]| shove::shove(project, copper, &shove::Head { layer, width, net, path, via, before, deadline });
    let walked = lay(project, copper, layer, width, net, points, true, &[]);
    let blocked = match attempt(&walked.points) {
        Ok(shoved) => return Routed { shoved, ..walked },
        Err(stuck) => stuck,
    };
    // Hug and push: walk round what the head pushed into the stuck cascade, push the rest.
    let mut hug = blocked.hug.clone();
    for _ in 0..HUGS {
        if hug.is_empty() || web_time::Instant::now() > deadline {
            break;
        }
        let round = lay(project, copper, layer, width, net, points, true, &hug);
        match attempt(&round.points) {
            Ok(shoved) if round.reached => return Routed { shoved, ..round },
            Ok(_) => break,
            Err(stuck) => {
                let new: Vec<CopperItem> = stuck.hug.into_iter().filter(|i| !hug.contains(i)).collect();
                if new.is_empty() {
                    break;
                }
                hug.extend(new);
            }
        }
    }
    let blocked = blocked.clash;
    // The longest start of the leg that pushes clear, to 20 µm.
    let (mut lo, mut hi) = (0.0, walk::length(&walked.points));
    let mut best = shove::Shoved::default();
    while hi - lo > 20_000.0 && web_time::Instant::now() < deadline {
        let mid = (lo + hi) / 2.0;
        match attempt(&prefix(&walked.points, mid)) {
            Ok(pushed) => {
                lo = mid;
                best = pushed;
            }
            Err(_) => hi = mid,
        }
    }
    let points = prefix(&walked.points, lo);
    let shoved = if points.len() < 2 { Default::default() } else { best };
    Routed { points, reached: false, blocked: Some(blocked), shoved }
}

/// The rule a via of `diameter` on `layers` at `pos` (the end of a track on `layer`, of
/// `net`) breaks; with `pushing`, copper that can be pushed aside doesn't count.
#[allow(clippy::too_many_arguments)]
pub fn check_via(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    net: Option<&str>,
    pos: Point,
    diameter: Coord,
    layers: LayerMask,
    pushing: bool,
) -> Option<Clash> {
    let probe = Probe::Via { pos, diameter, layers };
    route_check::check_with(project, copper, &[probe], net, &[(layer, pos)], &|c| pushing && movable(project, c))
}

/// What a via of `diameter` on `layers` at `pos` (the end of the track being routed, of
/// `net`, on `layer`) pushes aside; `Err`: what it can't.
pub fn shove_via(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    net: Option<&str>,
    pos: Point,
    diameter: Coord,
    layers: LayerMask,
) -> Result<shove::Shoved, Clash> {
    // Fixed copper, keepouts and the board edge; what can move is pushed aside below.
    if let Some(c) = check_via(project, copper, layer, net, pos, diameter, layers, true) {
        return Err(c);
    }
    let deadline = web_time::Instant::now() + SHOVE_TIME;
    let path = [pos];
    let head = shove::Head { layer, width: 0, net, path: &path, via: Some((diameter, layers)), before: None, deadline };
    shove::shove(project, copper, &head).map_err(|s| s.clash)
}

/// What tracks and vias just moved (by a drag, `moved`) push aside. `copper` is the board
/// from before the move (their old copper is no obstacle); `Err`: what they can't push.
pub fn shove_moved(project: &Project, copper: &BoardConnectivity, moved: &[ObjectId]) -> Result<shove::Shoved, Clash> {
    let board = &project.board;
    let mut shapes = Vec::new();
    let (mut islands, mut net) = (Vec::new(), None);
    for &id in moved {
        let (item, geo, layers) = match id {
            ObjectId::Track(t) => {
                let Some(t) = board.tracks.get(t) else { continue };
                (CopperItem::Track(t.id), crate::copper::track_geo(t), layer_bit(t.layer))
            }
            ObjectId::Via(v) => {
                let Some(v) = board.vias.get(v) else { continue };
                (CopperItem::Via(v.id), crate::copper::via_geo(v), crate::copper::via_layers(board, v))
            }
            _ => continue,
        };
        shapes.push((geo, layers));
        if let Some(c) = copper.get(item) {
            islands.push(c.island);
            net = net.or(copper.net_of(item));
        }
    }
    let deadline = web_time::Instant::now() + SHOVE_TIME;
    shove::shove_shapes(project, copper, shapes, net, islands, deadline).map_err(|s| s.clash)
}

/// The leg along `points` (its first point is where it starts, the last the pointer) of
/// a track `width` wide on `layer`, of `net` (`None`: not known yet), walked round the
/// copper of other nets and the keepouts that forbid tracks. A pointer too close to those
/// is followed beside them, at the closest place with room. Cut short where it would still
/// break a rule (the board edge; anything round which no way was found).
pub fn walkaround(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    points: &[Point],
) -> Routed {
    lay(project, copper, layer, width, net, points, false, &[])
}

/// [`walkaround`], ignoring copper for which `skip` returns true (used by local knot
/// unwinding in [`crate::straighten`] to ignore the chain's own tracks).
#[allow(clippy::too_many_arguments)]
pub(crate) fn walkaround_skip(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    points: &[Point],
    skip: &dyn Fn(&Copper) -> bool,
) -> Routed {
    lay_with_skip(project, copper, layer, width, net, points, skip)
}

/// Can the router push this copper aside (a straight, unlocked track; an unlocked via)?
fn movable(project: &Project, c: &Copper) -> bool {
    match c.item {
        CopperItem::Track(id) => project.board.tracks.get(id).is_some_and(|t| !t.locked && t.mid.is_none()),
        CopperItem::Via(id) => project.board.vias.get(id).is_some_and(|v| !v.locked),
        _ => false,
    }
}

/// [`walkaround`], round everything or (`fixed_only`) only what can't be pushed aside
/// and the copper to `hug`.
#[allow(clippy::too_many_arguments)]
fn lay(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    points: &[Point],
    fixed_only: bool,
    hug: &[CopperItem],
) -> Routed {
    let skip = |c: &Copper| fixed_only && movable(project, c) && !hug.contains(&c.item);
    lay_with_skip(project, copper, layer, width, net, points, &skip)
}

#[allow(clippy::too_many_arguments)]
fn lay_with_skip(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    points: &[Point],
    skip: &dyn Fn(&Copper) -> bool,
) -> Routed {
    let (Some(&start), Some(&target)) = (points.first(), points.last()) else {
        return Routed { points: Vec::new(), reached: false, blocked: None, shoved: Default::default() };
    };
    let ends = [(layer, start), (layer, target)];
    let obstacles = Obstacles::new(project, copper, layer, width, net, &ends, skip);

    // Hulls of what's near the leg; more if the walk goes further.
    let mut region = bounds(points).grow(DETOUR);
    let mut walks = Vec::new();
    let mut beside = Vec::new();
    for round in 0..3 {
        let hulls = obstacles.hulls(region);
        walks = [true, false].map(|ccw| walk::walk(points, &hulls, ccw)).to_vec();
        beside = walk_beside(points, &hulls, &walks);
        let reach = walks.iter().chain(&beside).map(|w| bounds(&w.path)).fold(bounds(points), Rect::union);
        let needed = reach.grow(obstacles.reach);
        if round == 2 || (region.contains(needed.min) && region.contains(needed.max)) {
            break;
        }
        region = region.union(needed.grow(DETOUR));
    }

    // A target too close to something: to the closest place beside it.
    for w in beside {
        let clear = &mut |way: &[Point]| check(project, copper, layer, width, net, start, way, skip).is_none();
        let path = smooth::smooth(w.path, clear);
        if clear(&path) {
            let blocked = check(project, copper, layer, width, net, start, points, skip);
            return Routed { points: path, reached: false, blocked, shoved: Default::default() };
        }
    }

    // Each way, checked exactly (hulls are a little larger than the copper, and the board
    // edge isn't one); the one getting furthest wins, then the shorter.
    let mut best: Option<(Vec<Point>, bool)> = None;
    let asked = walk::simplify(points.to_vec());
    for w in walks {
        // Without the outline's steps where nothing needs them. A leg the walk left as it
        // is keeps its corners (the Route tool's corner style, 90° ones included).
        let clear = &mut |way: &[Point]| check(project, copper, layer, width, net, start, way, skip).is_none();
        let path = if w.path == asked { w.path } else { smooth::smooth(w.path, clear) };
        let (path, ok) = checked(project, copper, layer, width, net, start, path, skip);
        let reached = w.reached && ok;
        let better = match &best {
            None => true,
            Some((b, b_reached)) => {
                let gap = |p: &[Point]| (*p.last().expect("a start") - target).length();
                match (reached, *b_reached) {
                    (true, false) => true,
                    (false, true) => false,
                    (true, true) => walk::length(&path) < walk::length(b),
                    (false, false) => gap(&path) < gap(b),
                }
            }
        };
        if better {
            best = Some((path, reached));
        }
    }
    let (points_out, reached) = best.expect("two walks");
    let blocked = (!reached).then(|| check(project, copper, layer, width, net, start, points, skip)).flatten();
    Routed { points: points_out, reached, blocked, shoved: Default::default() }
}

/// The leg along `points`, whose end lies in the hulls, walked on along their outline to
/// the places closest to that end, the best first: only those it gets to, and none further
/// from the end than where `stops` (the plain walks) stop. Empty when the end is free.
fn walk_beside(points: &[Point], hulls: &[Hull], stops: &[walk::Walk]) -> Vec<walk::Walk> {
    let Some(&target) = points.last() else { return Vec::new() };
    let gap = |p: Point| (p - target).length();
    let mut most = stops.iter().filter_map(|w| w.path.last()).map(|&p| gap(p)).fold(f64::INFINITY, f64::min) + 1.0;
    let mut walks: Vec<(f64, walk::Walk)> = Vec::new();
    for goal in goal::nearest_free(target, hulls).into_iter().take(GOALS) {
        if gap(goal) > most {
            break;
        }
        // From the target to the goal is all inside hulls: the walk replaces it by their
        // outline.
        let path: Vec<Point> = points.iter().copied().chain([goal]).collect();
        for ccw in [true, false] {
            let w = walk::walk(&path, hulls, ccw);
            if w.reached {
                most = most.min(gap(goal) + SIDES);
                walks.push((gap(goal) + walk::length(&w.path) * DETOUR_COST, w));
            }
        }
    }
    walks.sort_by(|a, b| a.0.total_cmp(&b.0));
    walks.into_iter().map(|(_, w)| w).collect()
}

/// Most places beside an obstacle tried for a target too close to it.
const GOALS: usize = 6;

/// How much further from the target than the closest place another one can be (the near
/// side of a track instead of the far one), if the way to it is shorter.
const SIDES: f64 = 1_000_000.0;

/// That much of a longer way counts like distance from the target.
const DETOUR_COST: f64 = 0.5;

/// Most rounds of hugging what a shove got stuck on.
const HUGS: usize = 4;

/// The longest a shove may take, stopping short included.
const SHOVE_TIME: std::time::Duration = std::time::Duration::from_millis(40);

/// How far round an obstacle a walk is expected to go (nm): hulls are gathered this far
/// around the leg at first.
const DETOUR: Coord = 5_000_000;

/// The copper (and keepouts) a leg must keep clear of.
struct Obstacles<'a> {
    skip: &'a dyn Fn(&Copper) -> bool,
    project: &'a Project,
    copper: &'a BoardConnectivity,
    layer: LayerId,
    half: Coord,
    net: Option<u32>,
    net_clearance: Coord,
    clearances: crate::copper::Clearances,
    /// Islands the leg connects to.
    islands: Vec<u32>,
    /// The furthest a hull reaches beyond its copper.
    reach: Coord,
}

impl<'a> Obstacles<'a> {
    fn new(
        project: &'a Project,
        copper: &'a BoardConnectivity,
        layer: LayerId,
        width: Coord,
        net: Option<&str>,
        ends: &[(LayerId, Point)],
        skip: &'a dyn Fn(&Copper) -> bool,
    ) -> Self {
        let rules = &project.board.rules;
        let clearances = copper.clearances(rules);
        let net_clearance = rules.for_net(net).clearance;
        let net = net.and_then(|n| copper.net_index(n));
        // As in `route_check`: the island at the start, and at the end while the net
        // isn't known (the end decides it).
        let islands = ends
            .iter()
            .enumerate()
            .filter(|(i, _)| *i == 0 || net.is_none())
            .filter_map(|(_, &(l, p))| copper.at(p, l))
            .filter(|c| c.item.connects())
            .map(|c| c.island)
            .collect();
        let half = width / 2;
        let reach = clearances.max.max(net_clearance) + half + SLACK;
        Obstacles { skip, project, copper, layer, half, net, net_clearance, clearances, islands, reach }
    }

    /// Hulls of everything whose copper is within `region`.
    fn hulls(&self, region: Rect) -> Vec<Hull> {
        let bit = layer_bit(self.layer);
        let mut out = Vec::new();
        for c in self.copper.query(region.grow(self.reach)) {
            if c.layers & bit == 0
                || matches!(c.item, CopperItem::Zone { .. })
                || self.islands.contains(&c.island)
                || (self.net.is_some() && c.net == self.net)
                || (self.skip)(c)
            {
                continue;
            }
            let clearance = self.net_clearance.max(self.clearances.of(c.net));
            out.extend(Hull::around(&c.geo, clearance + self.half + SLACK));
        }
        let hole_clearance = self.net_clearance.max(self.clearances.default);
        let hole_region = region.grow(hole_clearance + self.half + SLACK);
        for hole in self.copper.npth_holes.iter().map(|h| &h.geo) {
            if hole.bounds().intersects(&hole_region) {
                out.extend(Hull::around(hole, hole_clearance + self.half + SLACK));
            }
        }
        let board = &self.project.board;
        for k in board.keepouts.iter() {
            if k.no_tracks && k.outline.len() >= 3 && k.on_layer(self.layer) {
                let b = bounds(&k.outline);
                if b.intersects(&region.grow(self.reach)) {
                    out.push(Hull::grown(&k.outline, self.half + SLACK));
                }
            }
        }
        out
    }
}

/// The first rule the track along `path` breaks (`skip`: copper left out).
#[allow(clippy::too_many_arguments)]
fn check(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    start: Point,
    path: &[Point],
    skip: &dyn Fn(&Copper) -> bool,
) -> Option<Clash> {
    let probes: Vec<Probe> =
        path.windows(2).map(|w| Probe::Track { layer, a: w[0], b: w[1], mid: None, width }).collect();
    let end = *path.last()?;
    route_check::check_with(project, copper, &probes, net, &[(layer, start), (layer, end)], skip)
}

/// `path`, or the longest start of it that breaks no rule (and whether it's all of it).
#[allow(clippy::too_many_arguments)]
fn checked(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net: Option<&str>,
    start: Point,
    path: Vec<Point>,
    skip: &dyn Fn(&Copper) -> bool,
) -> (Vec<Point>, bool) {
    if check(project, copper, layer, width, net, start, &path, skip).is_none() {
        return (path, true);
    }
    // Binary search on the length, to a micrometre.
    let (mut lo, mut hi) = (0.0, walk::length(&path));
    while hi - lo > 1000.0 {
        let mid = (lo + hi) / 2.0;
        if check(project, copper, layer, width, net, start, &prefix(&path, mid), skip).is_none() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (prefix(&path, lo), false)
}

/// The first `len` nm of `path`.
fn prefix(path: &[Point], len: f64) -> Vec<Point> {
    let mut out = vec![path[0]];
    let mut left = len;
    for w in path.windows(2) {
        let l = (w[1] - w[0]).length();
        if l >= left {
            if l > 0.0 && left > 0.0 {
                out.push(Hull::at(w[0], w[1], left / l));
            }
            break;
        }
        left -= l;
        out.push(w[1]);
    }
    walk::simplify(out)
}

fn bounds(points: &[Point]) -> Rect {
    let first = points.first().copied().unwrap_or(Point::ZERO);
    points.iter().fold(Rect::around(first, 0), |r, &p| r.union(Rect::around(p, 0)))
}
