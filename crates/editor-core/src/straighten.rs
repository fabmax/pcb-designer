//! Local straightening and cleanup for existing PCB track chains and schematic wire/bus
//! chains: removes knots, loops and unnecessary bends, aligns off-angle segments (45°/90°
//! on the board per IPC-2221, strictly orthogonal 90° on the schematic), and chamfers
//! square board corners to 45° where clearances allow.
//!
//! Pure: reads the project (and board connectivity) and returns the replacement paths to
//! commit via [`Command::SetTrackPaths`] or [`Command::SetWirePaths`].

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use model::*;

use crate::command::{TrackPath, WirePath};
use crate::connectivity::on_segment_inside;
use crate::copper::{BoardConnectivity, Copper, CopperItem, Geo};
use crate::query;
use crate::route_check::{self, Probe};
use crate::router::walk::{length, simplify};
use crate::router::{self, line};

/// Most corners a single shortcut pass replaces at once.
const WINDOW: usize = 16;

/// Most polishing passes over a path.
const PASSES: usize = 4;

/// Length saving (nm) required for a length-only shortcut.
const GAIN: f64 = 1000.0;

/// Grid clearance offset (2.54 mm) when routing schematic pin stubs and Z/U-bends around
/// a symbol body.
const SCH_STEP: Coord = 2_540_000;

/// Standard schematic fine grid (1.27 mm / 50 mil) for snapping generated wire corners.
const SCH_GRID: Coord = 1_270_000;

/// Minimum 45° chamfer leg (nm) on a board corner so tight SMD pads don't get invisible
/// nanometre bevels.
const MIN_CHAMFER: Coord = 10_000;

/// Step size (nm) when sweeping outward from a 90° corner to find the first obstacle.
const CHAMFER_SCAN: Coord = 400_000;

/// Precision (nm) for binary-searching the exact distance to the first obstacle.
const CHAMFER_STEP: Coord = 50_000;

/// Comfort-margin multiplier (× clearance) that shortcuts keep around non-endpoint pads,
/// vias and holes whenever the original track already had more room.
const SHORTCUT_COMFORT_MULT: Coord = 2;

/// Options controlling what straightening trims or changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct StraightenOptions {
    /// Remove dead-end branch stubs (a track or wire chain attached at one end and open at
    /// the other). Turn off to keep intentional stubs (e.g. reaching into a copper zone).
    pub remove_stubs: bool,
    /// Remove redundant parallel bypass tracks or wires when an alternate path already
    /// connects the same endpoints.
    pub remove_loops: bool,
    /// Chamfer 90° board corners to 45° where clearances allow (ignored on the schematic).
    pub chamfer_corners: bool,
}

impl StraightenOptions {
    /// Everything on, deleting stubs and loops included.
    pub const ALL: StraightenOptions =
        StraightenOptions { remove_stubs: true, remove_loops: true, chamfer_corners: true };
}

/// Nothing is deleted unless asked for: stubs and loops are kept, corners are chamfered.
impl Default for StraightenOptions {
    fn default() -> Self {
        StraightenOptions { remove_stubs: false, remove_loops: false, chamfer_corners: true }
    }
}

/// Changes to straighten PCB track chains: re-routed paths and dangling branch stubs or
/// redundant bypass loops to delete.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackPlan {
    pub paths: Vec<TrackPath>,
    pub remove: Vec<ObjectId>,
}

/// Changes to straighten schematic wire or bus chains: re-routed paths and dangling
/// branch stubs or redundant bypass loops to delete.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WirePlan {
    pub paths: Vec<WirePath>,
    pub remove: Vec<ObjectId>,
}

/// Maximum number of hops in an alternate track/wire path when checking for a redundant
/// bypass loop.
const MAX_LOOP_HOPS: usize = 8;

/// An already-straightened chain in the same batch, tracked so multi-chain straightening
/// sees the new geometry of earlier chains instead of their stale positions in `copper`.
struct PlacedChain {
    layer: LayerId,
    width: Coord,
    net: Option<u32>,
    path: Vec<Point>,
}

/// Compute straightened paths (and, as `options` ask, dangling branch stubs / redundant
/// bypass loops to trim) for the PCB track chains containing `ids`.
///
/// Locked chains, arc tracks, closed loops without joints, and chains that are already
/// clean (or where no rule-clean improvement exists) are omitted.
pub fn plan_tracks_with(
    project: &Project,
    copper: &BoardConnectivity,
    ids: &[Id],
    options: StraightenOptions,
) -> TrackPlan {
    let mut seen: HashSet<Id> = HashSet::new();
    let mut lines: Vec<line::Line> = Vec::new();
    for &id in ids {
        if seen.contains(&id) {
            continue;
        }
        let Some(line) = line::line_of(project, copper, id) else { continue };
        for &tid in &line.tracks {
            seen.insert(tid);
        }
        if line.fixed || line.path.len() < 2 || line.path.first() == line.path.last() {
            continue;
        }
        lines.push(line);
    }

    let mut out = TrackPlan::default();
    let mut removed: HashSet<Id> = HashSet::new();

    // Pass 0: peel dangling branch stubs and redundant parallel bypass loops one at a time
    // in strict shortest-first order, merging exposed degree-2 chains after each peel so
    // forked dead-end twigs collapse cleanly before longer main legs are ever considered.
    let mut keep = lines;
    loop {
        keep.sort_by(|a, b| length(&a.path).total_cmp(&length(&b.path)));
        let victim = keep.iter().position(|line| {
            (options.remove_stubs && is_dangling_track_stub(project, copper, line, &removed))
                || (options.remove_loops && is_redundant_track_loop(project, copper, line, &removed))
        });
        let Some(idx) = victim else { break };
        let line = keep.remove(idx);
        for &tid in &line.tracks {
            removed.insert(tid);
            out.remove.push(ObjectId::Track(tid));
        }
        if keep.len() >= 2 {
            keep = merge_exposed_track_lines(project, copper, keep, &removed);
        }
    }

    // Sort chains shortest-first (inside-out heuristic for concentric buses).
    keep.sort_by(|a, b| length(&a.path).total_cmp(&length(&b.path)));

    let clearances = copper.clearances(&project.board.rules);
    let originals: Vec<Vec<Point>> = keep.iter().map(|l| l.path.clone()).collect();
    let mut current: Vec<Vec<Point>> = originals.clone();
    // Run 2 batch passes when straightening multiple chains so outer bus tracks see inner
    // tracks' new 45° bevels regardless of selection order or path length.
    let batch_passes = if keep.len() >= 2 { 2 } else { 1 };

    for _pass in 0..batch_passes {
        let mut any_changed = false;
        for idx in 0..keep.len() {
            let line = &keep[idx];
            let own: HashSet<Id> = line.tracks.iter().copied().collect();
            let mut placed: Vec<PlacedChain> = Vec::new();
            let mut moved_tracks: HashSet<Id> = HashSet::new();
            for (j, other) in keep.iter().enumerate() {
                if j != idx && current[j] != originals[j] {
                    moved_tracks.extend(other.tracks.iter().copied());
                    placed.push(PlacedChain {
                        layer: other.layer,
                        width: other.width,
                        net: other.net,
                        path: current[j].clone(),
                    });
                }
            }
            let skip_tracks: HashSet<Id> = own.iter().chain(&removed).chain(&moved_tracks).copied().collect();
            let next = straighten_one_line(
                project,
                copper,
                &clearances,
                line,
                &current[idx],
                &skip_tracks,
                &placed,
                options.chamfer_corners,
            );
            if has_extent(&next) && next != current[idx] {
                current[idx] = next;
                any_changed = true;
            }
        }
        if !any_changed {
            break;
        }
    }

    for (line, (orig, next)) in keep.into_iter().zip(originals.into_iter().zip(current)) {
        // Ignore pure collinear segment merges (`next == simplify(orig)`): `segment_tidy`
        // already joins collinear segments left behind by deleted stubs.
        if has_extent(&next) && next != orig && next != simplify(orig) {
            out.paths.push(TrackPath { tracks: line.tracks, path: next });
        }
    }
    out
}

/// The path has at least two distinct points (a chain snapped to one point is no path
/// and the command would refuse it, failing the whole straightening).
fn has_extent(path: &[Point]) -> bool {
    path.windows(2).any(|w| w[0] != w[1])
}

/// Merge chains in `lines` that now share an exposed degree-2 endpoint (no pad, via or
/// other non-removed track touching that point) after Pass 0 deleted a stub or loop.
fn merge_exposed_track_lines(
    project: &Project,
    copper: &BoardConnectivity,
    mut lines: Vec<line::Line>,
    removed: &HashSet<Id>,
) -> Vec<line::Line> {
    let can_join = |a: &line::Line, b: &line::Line, pt: Point| -> bool {
        if a.layer != b.layer || a.width != b.width || a.fixed || b.fixed {
            return false;
        }
        let bit = crate::copper::layer_bit(a.layer);
        for c in copper.query(Rect::around(pt, 0)) {
            if c.layers & bit == 0 {
                continue;
            }
            match c.item {
                CopperItem::Pad { .. } | CopperItem::Via(_) if c.geo.contains(pt) => return false,
                CopperItem::Track(tid)
                    if !removed.contains(&tid) && !a.tracks.contains(&tid) && !b.tracks.contains(&tid) =>
                {
                    if let Some(t) = project.board.tracks.get(tid)
                        && (t.a == pt || t.b == pt || (t.mid.is_none() && on_segment_inside(pt, t.a, t.b)))
                    {
                        return false;
                    }
                }
                _ => {}
            }
        }
        true
    };

    'outer: loop {
        for i in 0..lines.len() {
            for j in (i + 1)..lines.len() {
                let (a0, a1) = (lines[i].path[0], *lines[i].path.last().expect("len >= 2"));
                let (b0, b1) = (lines[j].path[0], *lines[j].path.last().expect("len >= 2"));
                let shared = if a1 == b0 || a1 == b1 {
                    Some(a1)
                } else if a0 == b0 || a0 == b1 {
                    Some(a0)
                } else {
                    None
                };
                let Some(pt) = shared else { continue };
                if !can_join(&lines[i], &lines[j], pt) {
                    continue;
                }
                // Don't merge into a closed loop.
                let other_a = if a1 == pt { a0 } else { a1 };
                let other_b = if b0 == pt { b1 } else { b0 };
                if other_a == other_b {
                    continue;
                }
                let mut b = lines.remove(j);
                let a = &mut lines[i];
                if a.path[0] == pt {
                    a.path.reverse();
                    a.tracks.reverse();
                }
                if *b.path.last().expect("len >= 2") == pt {
                    b.path.reverse();
                    b.tracks.reverse();
                }
                a.tracks.extend(b.tracks);
                a.path.extend(b.path.into_iter().skip(1));
                continue 'outer;
            }
        }
        break;
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn straighten_one_line(
    project: &Project,
    copper: &BoardConnectivity,
    clearances: &crate::copper::Clearances,
    line: &line::Line,
    start_path: &[Point],
    skip_tracks: &HashSet<Id>,
    placed: &[PlacedChain],
    chamfer_corners: bool,
) -> Vec<Point> {
    let net_name = line.net.map(|n| copper.nets[n as usize].as_str());
    let net_clearance = project.board.rules.for_net(net_name).clearance;
    let end_a = start_path[0];
    let end_b = *start_path.last().expect("len >= 2");
    let ends = [(line.layer, end_a), (line.layer, end_b)];
    let bit = crate::copper::layer_bit(line.layer);
    let original = start_path.to_vec();
    let skip = |c: &Copper| matches!(c.item, CopperItem::Track(tid) if skip_tracks.contains(&tid));

    let half = line.width / 2;
    let mut clear = |way: &[Point]| -> bool {
        let probes: Vec<Probe> = way
            .windows(2)
            .filter(|w| w[0] != w[1])
            .map(|w| Probe::Track { layer: line.layer, a: w[0], b: w[1], mid: None, width: line.width })
            .collect();
        if probes.is_empty() {
            return true;
        }
        if route_check::check_with(project, copper, &probes, net_name, &ends, &skip).is_some() {
            return false;
        }
        // Also never pull a track across or closer to any non-endpoint pad or via on
        // the same net/island (which `route_check` skips as same-net copper).
        for w1 in way.windows(2) {
            if w1[0] == w1[1] {
                continue;
            }
            let g1 = Geo::Capsule { a: w1[0], b: w1[1], r: half };
            for c in copper.query(g1.bounds().grow(net_clearance)) {
                if c.layers & bit == 0
                    || !matches!(c.item, CopperItem::Pad { .. } | CopperItem::Via(_))
                    || c.geo.contains(end_a)
                    || c.geo.contains(end_b)
                {
                    continue;
                }
                let d = c.geo.distance(&g1);
                if d >= net_clearance as f64 {
                    continue;
                }
                let orig_dist = original
                    .windows(2)
                    .filter(|w| w[0] != w[1])
                    .map(|w| c.geo.distance(&Geo::Capsule { a: w[0], b: w[1], r: half }))
                    .fold(f64::INFINITY, f64::min);
                if orig_dist <= 0.0 {
                    continue;
                }
                let req =
                    if orig_dist >= net_clearance as f64 { net_clearance as f64 } else { (orig_dist - 10.0).max(1.0) };
                if d < req {
                    return false;
                }
            }
        }
        // Check against other chains moved earlier in this same batch.
        for pl in placed {
            if pl.layer != line.layer {
                continue;
            }
            if line.net.is_some() && pl.net == line.net {
                continue;
            }
            let req = net_clearance.max(clearances.of(pl.net)) as f64;
            let r2 = pl.width / 2;
            for w1 in way.windows(2) {
                if w1[0] == w1[1] {
                    continue;
                }
                let g1 = Geo::Capsule { a: w1[0], b: w1[1], r: half };
                for w2 in pl.path.windows(2) {
                    if w2[0] == w2[1] {
                        continue;
                    }
                    let g2 = Geo::Capsule { a: w2[0], b: w2[1], r: r2 };
                    if g1.distance(&g2) < req {
                        return false;
                    }
                }
            }
        }
        true
    };

    let comfort = (net_clearance * SHORTCUT_COMFORT_MULT).max(line.width * 3 / 4);
    let orig_for_comfort = original.clone();
    let mut comfort_ok = |way: &[Point]| -> bool {
        for w1 in way.windows(2) {
            if w1[0] == w1[1] {
                continue;
            }
            let g1 = Geo::Capsule { a: w1[0], b: w1[1], r: half };
            let reach = g1.bounds().grow(comfort);
            for c in copper.query(reach) {
                if c.layers & bit == 0
                    || !matches!(c.item, CopperItem::Pad { .. } | CopperItem::Via(_))
                    || c.geo.contains(end_a)
                    || c.geo.contains(end_b)
                {
                    continue;
                }
                let d = c.geo.distance(&g1);
                if d < comfort as f64 {
                    let d_orig = orig_for_comfort
                        .windows(2)
                        .filter(|w| w[0] != w[1])
                        .map(|w| c.geo.distance(&Geo::Capsule { a: w[0], b: w[1], r: half }))
                        .fold(f64::INFINITY, f64::min);
                    if d < d_orig.min(comfort as f64) - 100.0 {
                        return false;
                    }
                }
            }
            for hole in copper.npth_holes.iter().map(|h| &h.geo) {
                if !hole.bounds().intersects(&reach) {
                    continue;
                }
                let d = hole.distance(&g1);
                if d < comfort as f64 {
                    let d_orig = orig_for_comfort
                        .windows(2)
                        .filter(|w| w[0] != w[1])
                        .map(|w| hole.distance(&Geo::Capsule { a: w[0], b: w[1], r: half }))
                        .fold(f64::INFINITY, f64::min);
                    if d < d_orig.min(comfort as f64) - 100.0 {
                        return false;
                    }
                }
            }
        }
        true
    };
    let mut obstacle_margin = |way: &[Point]| -> Coord {
        let cap = comfort * 2;
        let mut min_d = cap as f64;
        for w1 in way.windows(2) {
            if w1[0] == w1[1] {
                continue;
            }
            let g1 = Geo::Capsule { a: w1[0], b: w1[1], r: half };
            let reach = g1.bounds().grow(cap);
            for c in copper.query(reach) {
                if c.layers & bit == 0 || matches!(c.item, CopperItem::Zone { .. }) {
                    continue;
                }
                match c.item {
                    CopperItem::Track(tid) if skip_tracks.contains(&tid) => continue,
                    CopperItem::Track(_) if line.net.is_some() && c.net == line.net => continue,
                    CopperItem::Pad { .. } | CopperItem::Via(_) if c.geo.contains(end_a) || c.geo.contains(end_b) => {
                        continue;
                    }
                    _ => {}
                }
                min_d = min_d.min(c.geo.distance(&g1));
            }
            for pl in placed {
                if pl.layer != line.layer || (line.net.is_some() && pl.net == line.net) {
                    continue;
                }
                let r2 = pl.width / 2;
                for w2 in pl.path.windows(2) {
                    if w2[0] != w2[1] {
                        min_d = min_d.min(Geo::Capsule { a: w2[0], b: w2[1], r: r2 }.distance(&g1));
                    }
                }
            }
            for hole in copper.npth_holes.iter().map(|h| &h.geo) {
                if hole.bounds().intersects(&reach) {
                    min_d = min_d.min(hole.distance(&g1));
                }
            }
        }
        min_d.max(0.0).round() as Coord
    };
    let mut parallel = |a, b, c, u, v, hi_k, lo_k| {
        parallel_track_chamfer(
            project,
            copper,
            line.layer,
            line.width,
            net_name,
            net_clearance,
            &ends,
            skip_tracks,
            placed,
            a,
            b,
            c,
            u,
            v,
            hi_k,
            lo_k,
        )
    };
    let mut walk_fallback = |from: Point, to: Point| -> Option<Vec<Point>> {
        let r = router::walkaround_skip(project, copper, line.layer, line.width, net_name, &[from, to], &skip);
        (r.reached && r.points.len() >= 2).then_some(r.points)
    };
    let end_a_dirs = junction_out_dirs(project, copper, line.layer, end_a, skip_tracks, placed);
    let end_b_dirs = junction_out_dirs(project, copper, line.layer, end_b, skip_tracks, placed);
    let junction_margin = line.width + net_clearance;
    let min_chamfer = (line.width / 4).max(MIN_CHAMFER);

    // Optional snap of off-center pad/via endpoints to their pad/via centre when it cleanly
    // aligns an entering leg without adding corners or breaking rules.
    let mut working = start_path.to_vec();
    if let Some(ca) = off_center_pad_target(project, copper, line.layer, end_a, skip_tracks, placed) {
        try_snap_endpoint(&mut working, true, ca, &mut clear);
    }
    if let Some(cb) = off_center_pad_target(project, copper, line.layer, end_b, skip_tracks, placed) {
        try_snap_endpoint(&mut working, false, cb, &mut clear);
    }
    let wn = working.len();
    let pad_a = smd_pad_exit(project, copper, line.layer, working[0], working[1] - working[0], min_chamfer);
    let pad_b =
        smd_pad_exit(project, copper, line.layer, working[wn - 1], working[wn - 2] - working[wn - 1], min_chamfer);

    straighten_track_path_with(
        working,
        line.width,
        &mut clear,
        &mut comfort_ok,
        &mut obstacle_margin,
        &mut parallel,
        &mut walk_fallback,
        &end_a_dirs,
        &end_b_dirs,
        junction_margin,
        pad_a,
        pad_b,
        chamfer_corners,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EndKind {
    Anchor,
    Branch,
    Open,
}

/// True when `line` is a dead-end stub branching off another track (a T-junction at one
/// end and completely open space—no pad, via or track—at the other end).
fn is_dangling_track_stub(
    project: &Project,
    copper: &BoardConnectivity,
    line: &line::Line,
    removed: &HashSet<Id>,
) -> bool {
    let own: HashSet<Id> = line.tracks.iter().copied().collect();
    let bit = crate::copper::layer_bit(line.layer);
    let classify = |pt: Point| -> EndKind {
        let mut touches = 0usize;
        for c in copper.query(Rect::around(pt, 0)) {
            if c.layers & bit == 0 {
                continue;
            }
            match c.item {
                CopperItem::Pad { .. } | CopperItem::Via(_) if c.geo.contains(pt) => return EndKind::Anchor,
                CopperItem::Track(tid) if !own.contains(&tid) && !removed.contains(&tid) => {
                    if let Some(t) = project.board.tracks.get(tid) {
                        if t.mid.is_none() && on_segment_inside(pt, t.a, t.b) {
                            touches += 2;
                        } else if t.a == pt || t.b == pt {
                            touches += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        if touches >= 2 {
            EndKind::Branch
        } else if touches == 1 {
            // Degree-2 continuation (only one other track meets here): not a T-junction.
            EndKind::Anchor
        } else {
            EndKind::Open
        }
    };
    let a_pt = line.path[0];
    let b_pt = *line.path.last().expect("len >= 2");
    let a = classify(a_pt);
    let b = classify(b_pt);
    let (branch_pt, open_pt) = match (a, b) {
        (EndKind::Branch, EndKind::Open) => (a_pt, b_pt),
        (EndKind::Open, EndKind::Branch) => (b_pt, a_pt),
        _ => return false,
    };
    // Keep intentional stubs that reach from outside a same-net copper zone into that zone.
    !reaches_into_same_net_zone(project, copper, line.layer, line.net, branch_pt, open_pt)
}

/// True when `open_pt` lies inside a copper zone (filled or outline) on `layer` belonging
/// to `net`, while `branch_pt` lies outside that zone — i.e. the stub connects into it.
fn reaches_into_same_net_zone(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    net: Option<u32>,
    branch_pt: Point,
    open_pt: Point,
) -> bool {
    let Some(net_idx) = net else { return false };
    let bit = crate::copper::layer_bit(layer);
    for c in copper.query(Rect::around(open_pt, 0)) {
        if c.layers & bit == 0 {
            continue;
        }
        if matches!(c.item, CopperItem::Zone { .. })
            && c.net == Some(net_idx)
            && c.geo.contains(open_pt)
            && !c.geo.contains(branch_pt)
        {
            return true;
        }
    }
    let net_name = copper.nets[net_idx as usize].as_str();
    let in_zone = |pt: Point, z: &Zone| {
        crate::copper::point_in_polygon(pt, &z.outline)
            && !z.holes.iter().any(|h| crate::copper::point_in_polygon(pt, h))
    };
    project
        .board
        .zones
        .iter()
        .any(|z| z.layer == layer && z.net == net_name && in_zone(open_pt, z) && !in_zone(branch_pt, z))
}

/// True when `line` is a redundant bypass loop (for example an old 90° corner left behind
/// after routing a shorter 45° shortcut across it): there is already a shorter or equal
/// same-layer track path (within `MAX_LOOP_HOPS` segments) between `line`'s endpoints
/// without using `line.tracks` or `removed`.
fn is_redundant_track_loop(
    project: &Project,
    copper: &BoardConnectivity,
    line: &line::Line,
    removed: &HashSet<Id>,
) -> bool {
    let end_a = line.path[0];
    let end_b = *line.path.last().expect("len >= 2");
    if end_a == end_b {
        return false;
    }
    let chain_len = length(&line.path);
    let max_dist = chain_len * 1.05 + 1000.0;
    let own: HashSet<Id> = line.tracks.iter().copied().collect();
    let bit = crate::copper::layer_bit(line.layer);
    let region = Rect::from_points(end_a, end_b).grow(max_dist.ceil() as Coord);

    let mut adj: HashMap<Point, Vec<(Point, f64)>> = HashMap::new();
    for c in copper.query(region) {
        if c.layers & bit == 0 {
            continue;
        }
        let CopperItem::Track(tid) = c.item else { continue };
        if own.contains(&tid) || removed.contains(&tid) {
            continue;
        }
        let Some(t) = project.board.tracks.get(tid) else { continue };
        add_edge_split(&mut adj, t.a, t.b, t.mid.is_none(), end_a, end_b);
    }
    if !adj.contains_key(&end_a) || !adj.contains_key(&end_b) {
        return false;
    }
    shortest_alt_path(&adj, end_a, end_b, max_dist, MAX_LOOP_HOPS).is_some()
}

/// Add undirected edge `a <-> b` to `adj`, splitting it at `end_a` / `end_b` if either
/// endpoint lands strictly inside the straight segment (unsplit T-junction).
fn add_edge_split(
    adj: &mut HashMap<Point, Vec<(Point, f64)>>,
    a: Point,
    b: Point,
    straight: bool,
    end_a: Point,
    end_b: Point,
) {
    let mut pts = Vec::with_capacity(4);
    pts.push(a);
    if straight {
        if on_segment_inside(end_a, a, b) {
            pts.push(end_a);
        }
        if end_b != end_a && on_segment_inside(end_b, a, b) {
            pts.push(end_b);
        }
        if pts.len() == 3 && (pts[1] - a).length() > (pts[2] - a).length() {
            pts.swap(1, 2);
        }
    }
    pts.push(b);
    for w in pts.windows(2) {
        let d = (w[1] - w[0]).length();
        adj.entry(w[0]).or_default().push((w[1], d));
        adj.entry(w[1]).or_default().push((w[0], d));
    }
}

/// Bounded Dijkstra between `start` and `goal` in an undirected point graph, returning
/// `Some(dist)` if a path with `<= max_hops` edges and total length `<= max_dist` exists.
fn shortest_alt_path(
    adj: &HashMap<Point, Vec<(Point, f64)>>,
    start: Point,
    goal: Point,
    max_dist: f64,
    max_hops: usize,
) -> Option<f64> {
    let mut best: HashMap<Point, f64> = HashMap::new();
    let mut heap: BinaryHeap<Reverse<(i64, usize, i64, i64)>> = BinaryHeap::new();
    best.insert(start, 0.0);
    heap.push(Reverse((0, 0, start.x, start.y)));
    while let Some(Reverse((d_nm, hops, px, py))) = heap.pop() {
        let p = Point::new(px, py);
        let d = d_nm as f64;
        if d > max_dist {
            return None;
        }
        if p == goal {
            return Some(d);
        }
        if best.get(&p).is_some_and(|&bd| d > bd + 1.0) || hops >= max_hops {
            continue;
        }
        let Some(nexts) = adj.get(&p) else { continue };
        for &(q, w) in nexts {
            let nd = d + w;
            if nd <= max_dist && best.get(&q).is_none_or(|&bd| nd < bd - 1.0) {
                best.insert(q, nd);
                heap.push(Reverse((nd.round() as i64, hops + 1, q.x, q.y)));
            }
        }
    }
    None
}

/// Orthogonal exit geometry for an axis-aligned rectangular or oval SMD pad (IPC-2221 /
/// DFM symmetric exit).
#[derive(Clone, Copy, Debug)]
struct SmdExit {
    /// Original orthogonal unit exit direction away from the pad endpoint.
    dir: Point,
    /// Distance from the endpoint to the pad's outer bounding box along +X, -X, +Y, -Y.
    pos_x: Coord,
    neg_x: Coord,
    pos_y: Coord,
    neg_y: Coord,
}

impl SmdExit {
    fn margin_along(&self, d: Point) -> Coord {
        if d.x > 0 {
            self.pos_x
        } else if d.x < 0 {
            self.neg_x
        } else if d.y > 0 {
            self.pos_y
        } else if d.y < 0 {
            self.neg_y
        } else {
            0
        }
    }

    fn orig_margin(&self) -> Coord {
        self.margin_along(self.dir)
    }

    fn ok(&self, d: Point) -> bool {
        if !is_orthogonal(Point::ZERO, d) {
            return false;
        }
        d.x.abs().max(d.y.abs()) >= self.margin_along(d) - 2
    }
}

/// Orthogonal exit envelope for an axis-aligned rectangular or oval SMD pad when the
/// original track actually exited cleanly past the pad edge (`orig_len > to_edge +
/// min_chamfer`). Returns `None` for round pads, through-hole pads, vias, free points,
/// angled exits, or short corners already sitting at the pad edge.
fn smd_pad_exit(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    pt: Point,
    exit_vec: Point,
    min_chamfer: Coord,
) -> Option<SmdExit> {
    if exit_vec == Point::ZERO || !is_orthogonal(Point::ZERO, exit_vec) {
        return None;
    }
    let dir = Point::new(exit_vec.x.signum(), exit_vec.y.signum());
    let orig_len = exit_vec.x.abs().max(exit_vec.y.abs());
    let bit = crate::copper::layer_bit(layer);
    for c in copper.query(Rect::around(pt, 0)) {
        if c.layers & bit == 0 || !c.geo.contains(pt) {
            continue;
        }
        let CopperItem::Pad { footprint, pad } = c.item else { continue };
        let Some(f) = project.board.footprints.get(footprint) else { continue };
        let Some(fp) = query::footprint_of_instance(project, f) else { continue };
        let Some(p) = fp.pads.get(pad) else { continue };
        if !matches!(p.kind, PadKind::Smd) || matches!(p.shape, PadShape::Circle) {
            continue;
        }
        let r = c.geo.bounds();
        let exit = SmdExit {
            dir,
            pos_x: (r.max.x - pt.x).max(0),
            neg_x: (pt.x - r.min.x).max(0),
            pos_y: (r.max.y - pt.y).max(0),
            neg_y: (pt.y - r.min.y).max(0),
        };
        let to_edge = exit.orig_margin();
        if to_edge > 0 && orig_len > to_edge + min_chamfer {
            return Some(exit);
        }
    }
    None
}

/// If `pt` lies inside a pad or via off-centre and no other track meets `pt`, return the
/// pad/via centre so the entering track can snap cleanly onto the pad axis.
fn off_center_pad_target(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    pt: Point,
    skip_tracks: &HashSet<Id>,
    placed: &[PlacedChain],
) -> Option<Point> {
    let bit = crate::copper::layer_bit(layer);
    let mut center: Option<Point> = None;
    for c in copper.query(Rect::around(pt, 0)) {
        if c.layers & bit == 0 {
            continue;
        }
        match c.item {
            CopperItem::Pad { .. } | CopperItem::Via(_) if c.geo.contains(pt) => {
                if let Some(&anchor) = c.anchors.first()
                    && anchor != pt
                {
                    center = Some(anchor);
                }
            }
            CopperItem::Track(tid) if !skip_tracks.contains(&tid) => {
                if let Some(t) = project.board.tracks.get(tid)
                    && (t.a == pt || t.b == pt || (t.mid.is_none() && on_segment_inside(pt, t.a, t.b)))
                {
                    return None;
                }
            }
            _ => {}
        }
    }
    let target = center?;
    for pl in placed {
        if pl.layer != layer {
            continue;
        }
        if pl.path.windows(2).any(|w| w[0] == pt || w[1] == pt || on_segment_inside(pt, w[0], w[1])) {
            return None;
        }
    }
    Some(target)
}

/// Try snapping an off-centre pad/via endpoint (`at_start`: `path[0]`, else `path[last]`)
/// to `center` if it keeps or reduces the corner count, stays octilinear and passes `clear`.
fn try_snap_endpoint(path: &mut Vec<Point>, at_start: bool, center: Point, clear: &mut dyn FnMut(&[Point]) -> bool) {
    if path.len() < 2 {
        return;
    }
    let old_off = off_angle_count(path);
    let old_len = length(path);
    let old_end = if at_start { path[0] } else { *path.last().expect("len >= 2") };
    let shift = (center - old_end).length();

    let mut candidates: Vec<Vec<Point>> = Vec::new();
    if path.len() == 2 {
        let other = if at_start { path[1] } else { path[0] };
        if is_octilinear(center, other) {
            candidates.push(if at_start { vec![center, other] } else { vec![other, center] });
        }
    } else if at_start {
        // 1. Drop a tiny micro-jog at path[1] directly to path[2].
        if is_octilinear(center, path[2]) {
            let mut c = vec![center];
            c.extend_from_slice(&path[2..]);
            candidates.push(simplify(c));
        }
        // 2. Slide path[1] along the ray from path[2] to meet the ray from `center`.
        let d_out = octilinear_dir(path[0], path[1]);
        let d_next = octilinear_dir(path[2], path[1]);
        if let Some(q) = intersect_octilinear(center, d_out, path[2], d_next) {
            let mut c = vec![center, q];
            c.extend_from_slice(&path[2..]);
            candidates.push(simplify(c));
        }
    } else {
        let n = path.len();
        if is_octilinear(path[n - 3], center) {
            let mut c = path[..n - 2].to_vec();
            c.push(center);
            candidates.push(simplify(c));
        }
        let d_in = octilinear_dir(path[n - 1], path[n - 2]);
        let d_prev = octilinear_dir(path[n - 3], path[n - 2]);
        if let Some(q) = intersect_octilinear(center, d_in, path[n - 3], d_prev) {
            let mut c = path[..n - 2].to_vec();
            c.extend([q, center]);
            candidates.push(simplify(c));
        }
    }

    let best = candidates
        .into_iter()
        .filter(|c| {
            c.len() >= 2
                && c.len() <= path.len()
                && off_angle_count(c) <= old_off
                && acute_count(c) <= acute_count(path)
                && length(c) <= old_len + shift * 1.5 + 1000.0
                && no_self_crossing(c)
        })
        .find(|c| {
            let changed: &[Point] = if at_start { &c[..c.len().min(3)] } else { &c[c.len().saturating_sub(3)..] };
            clear(changed)
        });
    if let Some(next) = best {
        *path = next;
    }
}

/// Outward direction vectors of all tracks (not in `own`) meeting a bare track-to-track
/// T-junction `pt` on `layer`. Returns empty when `pt` sits on a pad or via (solid copper
/// anchor, not a thin-track acid-trap fork).
fn junction_out_dirs(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    pt: Point,
    own: &HashSet<Id>,
    placed: &[PlacedChain],
) -> Vec<Point> {
    let bit = crate::copper::layer_bit(layer);
    let mut dirs = Vec::new();
    for c in copper.query(Rect::around(pt, 0)) {
        if c.layers & bit == 0 {
            continue;
        }
        if matches!(c.item, CopperItem::Pad { .. } | CopperItem::Via(_)) && c.geo.contains(pt) {
            return Vec::new();
        }
        let CopperItem::Track(tid) = c.item else { continue };
        if own.contains(&tid) {
            continue;
        }
        let Some(t) = project.board.tracks.get(tid) else { continue };
        if t.a == pt && t.b != pt {
            dirs.push(t.b - pt);
        } else if t.b == pt && t.a != pt {
            dirs.push(t.a - pt);
        } else if t.mid.is_none() && on_segment_inside(pt, t.a, t.b) {
            dirs.push(t.a - pt);
            dirs.push(t.b - pt);
        }
    }
    for pl in placed {
        if pl.layer != layer {
            continue;
        }
        for w in pl.path.windows(2) {
            if w[0] == pt && w[1] != pt {
                dirs.push(w[1] - pt);
            } else if w[1] == pt && w[0] != pt {
                dirs.push(w[0] - pt);
            } else if on_segment_inside(pt, w[0], w[1]) {
                dirs.push(w[0] - pt);
                dirs.push(w[1] - pt);
            }
        }
    }
    dirs
}

/// True if vector `d` (pointing away from a junction) forms an acute (< 90°) IPC acid-trap
/// angle with any other track leaving that junction.
fn acute_with_junction(d: Point, others: &[Point]) -> bool {
    others.iter().any(|&o| (d.x as i128 * o.x as i128 + d.y as i128 * o.y as i128) > 0)
}

/// True if `candidate` introduces no new acute (< 90°) angle against other tracks meeting
/// the chain's endpoints `candidate[0]` and `candidate[last]`, and doesn't turn acutely
/// within `junction_margin` of a T-junction.
fn junction_angles_ok(
    candidate: &[Point],
    original: &[Point],
    end_a_dirs: &[Point],
    end_b_dirs: &[Point],
    junction_margin: Coord,
) -> bool {
    if candidate.len() < 2 || original.len() < 2 {
        return false;
    }
    if !end_a_dirs.is_empty() {
        let old_d = original[1] - original[0];
        let new_d = candidate[1] - candidate[0];
        if !acute_with_junction(old_d, end_a_dirs) {
            if acute_with_junction(new_d, end_a_dirs) {
                return false;
            }
            if candidate.len() >= 3
                && (candidate[1] - candidate[0]).length() < junction_margin as f64
                && acute_with_junction(candidate[2] - candidate[1], end_a_dirs)
            {
                return false;
            }
        }
    }
    if !end_b_dirs.is_empty() {
        let on = original.len();
        let cn = candidate.len();
        let old_d = original[on - 2] - original[on - 1];
        let new_d = candidate[cn - 2] - candidate[cn - 1];
        if !acute_with_junction(old_d, end_b_dirs) {
            if acute_with_junction(new_d, end_b_dirs) {
                return false;
            }
            if cn >= 3
                && (candidate[cn - 2] - candidate[cn - 1]).length() < junction_margin as f64
                && acute_with_junction(candidate[cn - 3] - candidate[cn - 2], end_b_dirs)
            {
                return false;
            }
        }
    }
    true
}

/// Number of SMD pad endpoints whose orthogonal exit envelope is broken by `candidate`
/// (0, 1 or 2).
fn pad_exits_broken(candidate: &[Point], pad_a: Option<SmdExit>, pad_b: Option<SmdExit>) -> usize {
    if candidate.len() < 2 {
        return usize::from(pad_a.is_some()) + usize::from(pad_b.is_some());
    }
    let mut broken = 0;
    if let Some(pa) = pad_a
        && !pa.ok(candidate[1] - candidate[0])
    {
        broken += 1;
    }
    if let Some(pb) = pad_b {
        let n = candidate.len();
        if !pb.ok(candidate[n - 2] - candidate[n - 1]) {
            broken += 1;
        }
    }
    broken
}

/// Number of 90° (square) interior corners in `path`.
fn square_corner_count(path: &[Point]) -> usize {
    path.windows(3)
        .filter(|w| {
            let (u, v) = (w[1] - w[0], w[2] - w[1]);
            u != Point::ZERO && v != Point::ZERO && (u.x as i128 * v.x as i128 + u.y as i128 * v.y as i128) == 0
        })
        .count()
}

/// Pure PCB track-path straightener (IPC-2221 octilinear 0°/45°/90°).
///
/// Endpoints `path[0]` and `path[last]` never move. `clear(segments)` must return true
/// only when replacing a sub-run with `segments` breaks no design rule.
pub fn straighten_track_path(path: Vec<Point>, width: Coord, clear: &mut dyn FnMut(&[Point]) -> bool) -> Vec<Point> {
    straighten_track_path_with(
        path,
        width,
        clear,
        &mut |_| true,
        &mut |_| 0,
        &mut |_, _, _, _, _, _, _| None,
        &mut |_, _| None,
        &[],
        &[],
        0,
        None,
        None,
        true,
    )
}

/// Result of inspecting what stopped a corner bevel at `hi_k`:
/// - `Parallel(k)`: a parallel neighbour track running alongside the straight legs (exact
///   spacing `k` to match the straight section).
/// - `Track(lo_k)`: another track without a matching straight leg (conform to it at `lo_k`,
///   not halfway back to the old 90° corner).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrackBevel {
    Parallel(Coord),
    Track(Coord),
}

type ParallelChamferFn<'a> = &'a mut dyn FnMut(Point, Point, Point, Point, Point, Coord, Coord) -> Option<TrackBevel>;
type WalkFallbackFn<'a> = &'a mut dyn FnMut(Point, Point) -> Option<Vec<Point>>;

#[allow(clippy::too_many_arguments)]
fn straighten_track_path_with(
    path: Vec<Point>,
    width: Coord,
    clear: &mut dyn FnMut(&[Point]) -> bool,
    comfort_ok: &mut dyn FnMut(&[Point]) -> bool,
    margin: &mut dyn FnMut(&[Point]) -> Coord,
    parallel_k: ParallelChamferFn<'_>,
    walk_fallback: WalkFallbackFn<'_>,
    end_a_dirs: &[Point],
    end_b_dirs: &[Point],
    junction_margin: Coord,
    pad_a: Option<SmdExit>,
    pad_b: Option<SmdExit>,
    chamfer_corners: bool,
) -> Vec<Point> {
    let original = path.clone();
    let mut path = simplify(path);
    if path.len() < 2 {
        return original;
    }
    let j_ok = |cand: &[Point]| junction_angles_ok(cand, &original, end_a_dirs, end_b_dirs, junction_margin);
    // Only keep an initial simplify if it stayed clear (removing a collinear foldback).
    if path != original && (!clear(&path) || !j_ok(&path)) {
        path = original.clone();
    }
    let min_chamfer = (width / 4).max(MIN_CHAMFER);

    for _ in 0..PASSES {
        let before = path.clone();
        let a = unwind_track_knots(&mut path, clear, walk_fallback, &j_ok);
        let b = track_shortcuts(
            &mut path,
            &original,
            clear,
            comfort_ok,
            margin,
            end_a_dirs,
            end_b_dirs,
            junction_margin,
            pad_a,
            pad_b,
            chamfer_corners,
            &j_ok,
        );
        let c = rectify_track_off_angle(&mut path, &original, clear, pad_a, pad_b, &j_ok);
        let (d, e) = if chamfer_corners {
            let d = chamfer_track_corners(
                &mut path,
                min_chamfer,
                clear,
                parallel_k,
                end_a_dirs,
                end_b_dirs,
                junction_margin,
                pad_a,
                pad_b,
                &j_ok,
            );
            let e = align_parallel_bevels(&mut path, min_chamfer, clear, parallel_k, &j_ok);
            (d, e)
        } else {
            (false, false)
        };
        if !a && !b && !c && !d && !e && path == before {
            break;
        }
    }
    path
}

/// Remove self-crossings and acute-angle hairpins/knots on a track path, falling back to
/// local `walkaround` when a tangled knot wraps around an obstacle.
fn unwind_track_knots(
    path: &mut Vec<Point>,
    clear: &mut dyn FnMut(&[Point]) -> bool,
    walk_fallback: WalkFallbackFn<'_>,
    j_ok: &dyn Fn(&[Point]) -> bool,
) -> bool {
    let mut any = false;
    // 1. Literal self-intersections between non-adjacent segments.
    'cross: loop {
        if path.len() < 4 {
            break;
        }
        for i in 0..path.len() - 3 {
            for j in (i + 2..path.len() - 1).rev() {
                if let Some(x) = seg_intersection(path[i], path[i + 1], path[j], path[j + 1]) {
                    let mut candidates: Vec<Vec<Point>> = octilinear_connections(path[i], path[j + 1]);
                    candidates.push(simplify(vec![path[i], x, path[j + 1]]));
                    if let Some(w) = walk_fallback(path[i], path[j + 1]) {
                        candidates.push(w);
                    }
                    for way in candidates {
                        if way.len() >= 2 && clear(&way) {
                            let next = splice(path, i, j + 1, &way);
                            if next.len() >= 2 && next != *path && no_self_crossing(&next) && j_ok(&next) {
                                *path = next;
                                any = true;
                                continue 'cross;
                            }
                        }
                    }
                }
            }
        }
        break;
    }

    // 2. Acute turns (< 90°, IPC acid traps / hairpin kinks).
    let mut k = 1;
    while k + 1 < path.len() {
        if !is_acute(path[k - 1], path[k], path[k + 1]) {
            k += 1;
            continue;
        }
        let mut fixed = false;
        let max_span = WINDOW.min(path.len() - 1);
        'span: for span in 2..=max_span {
            let i_lo = k.saturating_sub(span - 1);
            let i_hi = (k - 1).min(path.len() - 1 - span);
            for i in i_lo..=i_hi {
                let j = i + span;
                if j >= path.len() {
                    continue;
                }
                let old_len = length(&path[i..=j]);
                let mut ways = octilinear_connections(path[i], path[j]);
                if let Some(w) = walk_fallback(path[i], path[j])
                    && length(&w) < old_len - GAIN
                {
                    ways.push(w);
                }
                for way in ways {
                    if !fits_relaxed(path, i, j, &way) {
                        continue;
                    }
                    let next = splice(path, i, j, &way);
                    if acute_count(&next) < acute_count(path) && no_self_crossing(&next) && j_ok(&next) && clear(&way) {
                        *path = next;
                        any = true;
                        fixed = true;
                        k = 1;
                        break 'span;
                    }
                }
            }
        }
        if !fixed {
            k += 1;
        }
    }
    any
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ShortcutKey {
    pad_exit_broken: usize,
    corners: usize,
    square_corners: usize,
    len_um: i64,
    neg_margin_10um: i64,
    deviation: i64,
}

/// Replace runs of corners with shorter or cleaner octilinear connections, also generating
/// stub-preserving 3-segment candidates when starting or ending at an SMD pad or T-junction.
#[allow(clippy::too_many_arguments)]
fn track_shortcuts(
    path: &mut Vec<Point>,
    original: &[Point],
    clear: &mut dyn FnMut(&[Point]) -> bool,
    comfort_ok: &mut dyn FnMut(&[Point]) -> bool,
    margin: &mut dyn FnMut(&[Point]) -> Coord,
    end_a_dirs: &[Point],
    end_b_dirs: &[Point],
    junction_margin: Coord,
    pad_a: Option<SmdExit>,
    pad_b: Option<SmdExit>,
    chamfer_corners: bool,
    j_ok: &dyn Fn(&[Point]) -> bool,
) -> bool {
    let mut any = false;
    let mut i = 0;
    while i + 2 < path.len() {
        let mut taken = false;
        let far = (i + WINDOW + 1).min(path.len() - 1);
        for j in (i + 2..=far).rev() {
            let sub = &path[i..=j];
            let old_len = length(sub);
            let old_corners = j - i - 1;
            let old_off = off_angle_count(sub);
            let old_acute = acute_count(sub);
            if !chamfer_corners && old_corners == 1 && old_off == 0 && old_acute == 0 && square_corner_count(sub) == 1 {
                continue;
            }
            let old_pad_broken = pad_exits_broken(path, pad_a, pad_b);

            let mut ways = octilinear_connections(path[i], path[j]);
            // When the sub-run starts or ends at an SMD pad or bare T-junction, also try
            // stub-preserving connections (orthogonal exit stub -> 45° -> orthogonal entry)
            // so Z-bends and staircases between SMD pads simplify cleanly in one step.
            let a_stub = if i == 0 {
                if let Some(pa) = pad_a {
                    let m = pa.orig_margin();
                    Some(path[0] + Point::new(pa.dir.x * m, pa.dir.y * m))
                } else if !end_a_dirs.is_empty() && is_orthogonal(path[0], path[1]) && junction_margin > 0 {
                    let d = octilinear_dir(path[0], path[1]);
                    Some(path[0] + Point::new(d.x * junction_margin, d.y * junction_margin))
                } else {
                    None
                }
            } else {
                None
            };
            let b_stub = if j + 1 == path.len() {
                if let Some(pb) = pad_b {
                    let m = pb.orig_margin();
                    Some(path[j] + Point::new(pb.dir.x * m, pb.dir.y * m))
                } else if !end_b_dirs.is_empty() && is_orthogonal(path[j], path[j - 1]) && junction_margin > 0 {
                    let d = octilinear_dir(path[j], path[j - 1]);
                    Some(path[j] + Point::new(d.x * junction_margin, d.y * junction_margin))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(sa) = a_stub
                && sa != path[j]
            {
                for mut w in octilinear_connections(sa, path[j]) {
                    w.insert(0, path[0]);
                    ways.push(simplify(w));
                }
            }
            if let Some(sb) = b_stub
                && path[i] != sb
            {
                for mut w in octilinear_connections(path[i], sb) {
                    w.push(path[j]);
                    ways.push(simplify(w));
                }
            }
            if let (Some(sa), Some(sb)) = (a_stub, b_stub)
                && sa != sb
            {
                for mut w in octilinear_connections(sa, sb) {
                    w.insert(0, path[0]);
                    w.push(path[j]);
                    ways.push(simplify(w));
                }
            }

            let mut best: Option<(Vec<Point>, ShortcutKey)> = None;
            for way in ways {
                if way.len() < 2 || way[0] != path[i] || *way.last().expect("len >= 2") != path[j] {
                    continue;
                }
                let corners = way.len().saturating_sub(2);
                // Leave single clean 90° corners (`old_corners == 1`) to `chamfer_track_corners`
                // so midpoint-to-obstacle and parallel-bus beveling still apply.
                if corners > old_corners && old_off == 0 && old_acute == 0 {
                    continue;
                }
                let new_len = length(&way);
                let saves_corner = corners < old_corners;
                let shorter = new_len < old_len - GAIN;
                let cleans_bad =
                    (old_off > 0 || old_acute > 0) && corners <= old_corners && new_len <= old_len * 1.15 + 100_000.0;
                if !(shorter || (saves_corner && new_len <= old_len + 1.0) || cleans_bad) {
                    continue;
                }
                if !fits_relaxed(path, i, j, &way) {
                    continue;
                }
                let candidate = splice(path, i, j, &way);
                if candidate == *path || !no_self_crossing(&candidate) || !j_ok(&candidate) {
                    continue;
                }
                let pad_broken = pad_exits_broken(&candidate, pad_a, pad_b);
                // Don't break an already-clean orthogonal SMD pad exit on an octilinear run;
                // stub-wrapped candidates and `chamfer_track_corners` preserve the exit cleanly.
                if pad_broken > old_pad_broken && old_off == 0 && old_acute == 0 {
                    continue;
                }
                if !clear(&way) {
                    continue;
                }
                // Don't pull an already-valid run tightly past a pad, via or hole when
                // the original route kept a wider comfort margin.
                if old_off == 0 && old_acute == 0 && !comfort_ok(&way) {
                    continue;
                }
                let dev = path_deviation(&way, original);
                let key = ShortcutKey {
                    pad_exit_broken: pad_broken,
                    corners,
                    square_corners: square_corner_count(&candidate),
                    len_um: (new_len / 1000.0).round() as i64,
                    neg_margin_10um: -(margin(&way) / 10_000),
                    deviation: dev,
                };
                if best.as_ref().is_none_or(|(_, bk)| key < *bk) {
                    best = Some((candidate, key));
                }
            }
            if let Some((next, _)) = best {
                *path = next;
                taken = true;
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

/// Align off-angle segments (not 0°/45°/90°) locally using neighbor rays or a clean
/// 2-segment octilinear dogleg.
fn rectify_track_off_angle(
    path: &mut Vec<Point>,
    original: &[Point],
    clear: &mut dyn FnMut(&[Point]) -> bool,
    pad_a: Option<SmdExit>,
    pad_b: Option<SmdExit>,
    j_ok: &dyn Fn(&[Point]) -> bool,
) -> bool {
    let mut any = false;
    let mut k = 0;
    while k + 1 < path.len() {
        if is_octilinear(path[k], path[k + 1]) {
            k += 1;
            continue;
        }
        let d = octilinear_dir(path[k], path[k + 1]);
        // Collect `(lo, hi, replacement)` candidates replacing `path[lo..=hi]`.
        let mut cands: Vec<(usize, usize, Vec<Point>)> = Vec::new();

        // 1. Slide path[k] along previous segment's direction to align (q -> path[k+1]) with `d`.
        if k > 0 {
            let d_prev = octilinear_dir(path[k - 1], path[k]);
            if let Some(q) = intersect_octilinear(path[k - 1], d_prev, path[k + 1], d) {
                cands.push((k - 1, k + 1, vec![path[k - 1], q, path[k + 1]]));
            }
            for way in octilinear_connections(path[k - 1], path[k + 1]) {
                cands.push((k - 1, k + 1, way));
            }
        }
        // 2. Slide path[k+1] along next segment's direction to align (path[k] -> q) with `d`.
        if k + 2 < path.len() {
            let d_next = octilinear_dir(path[k + 2], path[k + 1]);
            if let Some(q) = intersect_octilinear(path[k], d, path[k + 2], d_next) {
                cands.push((k, k + 2, vec![path[k], q, path[k + 2]]));
            }
            for way in octilinear_connections(path[k], path[k + 2]) {
                cands.push((k, k + 2, way));
            }
        }
        // 3. Slide BOTH path[k] and path[k+1] onto a common line in direction `d` through
        //    path[k], path[k+1], or their midpoint (fixes two adjacent crooked segments).
        if k > 0 && k + 2 < path.len() {
            let d_prev = octilinear_dir(path[k - 1], path[k]);
            let d_next = octilinear_dir(path[k + 2], path[k + 1]);
            let mid = Point::new((path[k].x + path[k + 1].x) / 2, (path[k].y + path[k + 1].y) / 2);
            for anchor in [path[k], path[k + 1], mid] {
                if let (Some(q1), Some(q2)) = (
                    intersect_octilinear(path[k - 1], d_prev, anchor, d),
                    intersect_octilinear(path[k + 2], d_next, anchor, d),
                ) {
                    cands.push((k - 1, k + 2, vec![path[k - 1], q1, q2, path[k + 2]]));
                }
            }
        }
        // 4. Direct 2-segment octilinear dogleg for the single off-angle segment.
        for way in octilinear_connections(path[k], path[k + 1]) {
            cands.push((k, k + 1, way));
        }

        let cur_off = off_angle_count(path);
        let cur_acute = acute_count(path);
        let mut best: Option<(Vec<Point>, TrackScore)> = None;

        for (lo, hi, raw_way) in cands {
            let way = simplify(raw_way);
            if way.len() < 2 || way[0] != path[lo] || *way.last().expect("len >= 2") != path[hi] {
                continue;
            }
            if off_angle_count(&way) > 0 {
                continue;
            }
            let next = splice(path, lo, hi, &way);
            if next == *path || next.len() < 2 {
                continue;
            }
            let next_off = off_angle_count(&next);
            let next_acute = acute_count(&next);
            if next_off >= cur_off || next_acute > cur_acute {
                continue;
            }
            if !no_self_crossing(&next) || !j_ok(&next) || !clear(&way) {
                continue;
            }
            let score = TrackScore {
                off_angle: next_off,
                acute: next_acute,
                pad_exit_broken: pad_exits_broken(&next, pad_a, pad_b),
                corners: next.len(),
                length: length(&next).round() as i64,
                deviation: path_deviation(&next, original),
            };
            if best.as_ref().is_none_or(|(_, bs)| score < *bs) {
                best = Some((next, score));
            }
        }

        if let Some((next, _)) = best {
            *path = next;
            any = true;
            k = k.saturating_sub(1);
        } else {
            k += 1;
        }
    }
    any
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct TrackScore {
    off_angle: usize,
    acute: usize,
    pad_exit_broken: usize,
    corners: usize,
    length: i64,
    deviation: i64,
}

/// Cut 90° board corners at 45° (IPC-2221).
///
/// Sweeps outward from the corner to find the first obstacle inside the bend (a hole,
/// pad, via, keepout or another track). If that obstacle is a parallel track running
/// alongside the straight legs (`parallel_k` returns `Some`), keeps the same spacing in
/// the 45° section as in the straight section; otherwise places the bevel midway between
/// the 90° corner and the obstacle (`k_max / 2`). When the entire bend is clear, takes
/// the full leg `most`.
#[allow(clippy::too_many_arguments)]
fn chamfer_track_corners(
    path: &mut Vec<Point>,
    min_step: Coord,
    clear: &mut dyn FnMut(&[Point]) -> bool,
    parallel_k: ParallelChamferFn<'_>,
    end_a_dirs: &[Point],
    end_b_dirs: &[Point],
    junction_margin: Coord,
    pad_a: Option<SmdExit>,
    pad_b: Option<SmdExit>,
    j_ok: &dyn Fn(&[Point]) -> bool,
) -> bool {
    let mut any = false;
    let mut i = 1;
    while i + 1 < path.len() {
        let (a, b, c) = (path[i - 1], path[i], path[i + 1]);
        if !is_octilinear(a, b) || !is_octilinear(b, c) {
            i += 1;
            continue;
        }
        let (u, v) = (octilinear_dir(a, b), octilinear_dir(b, c));
        if u.x * v.x + u.y * v.y != 0 {
            i += 1;
            continue;
        }
        // Keep a clean non-acute stub into any T-junction endpoint where the 45° bevel
        // direction `u + v` would form an acute (< 90°) fork with another branch, and keep
        // a clean orthogonal exit past rectangular/oval SMD pad edges when room exists.
        let mut most = steps(a, b).min(steps(b, c));
        let bevel_dir = u + v;
        if i == 1 && !end_a_dirs.is_empty() && acute_with_junction(bevel_dir, end_a_dirs) {
            most = most.min(steps(a, b).saturating_sub(junction_margin));
        }
        if i + 2 == path.len()
            && !end_b_dirs.is_empty()
            && acute_with_junction(Point::new(-bevel_dir.x, -bevel_dir.y), end_b_dirs)
        {
            most = most.min(steps(b, c).saturating_sub(junction_margin));
        }
        if i == 1
            && let Some(pa) = pad_a
        {
            let m = pa.margin_along(b - a);
            if steps(a, b) > m + min_step {
                most = most.min(steps(a, b) - m);
            }
        }
        if i + 2 == path.len()
            && let Some(pb) = pad_b
        {
            let m = pb.margin_along(b - c);
            if steps(b, c) > m + min_step {
                most = most.min(steps(b, c) - m);
            }
        }
        if most < min_step {
            i += 1;
            continue;
        }
        let try_k = |k: Coord, clear: &mut dyn FnMut(&[Point]) -> bool| -> Option<Vec<Point>> {
            let p = b - Point::new(u.x * k, u.y * k);
            let q = b + Point::new(v.x * k, v.y * k);
            // `a -> p` and `q -> c` are subsets of the existing legs `a -> b` and `b -> c`,
            // so `[p, q]` is the only new copper segment to check.
            if p == q || !clear(&[p, q]) {
                return None;
            }
            let piece = simplify(vec![a, p, q, c]);
            if piece.len() < 2 {
                return None;
            }
            let candidate = splice(path, i - 1, i + 1, &piece);
            (candidate != *path && no_self_crossing(&candidate) && j_ok(&candidate)).then_some(candidate)
        };
        let cut = if let Some(mut best) = try_k(min_step, clear) {
            // Sweep outward from the corner in steps small enough not to jump over a
            // hole, via or pad, stopping at the first obstacle hit.
            let mut lo = min_step;
            let mut hit_hi: Option<Coord> = None;
            let mut step = CHAMFER_SCAN;
            let mut steps_taken = 0usize;
            while lo < most {
                let probe = (lo + step).min(most);
                if let Some(cand) = try_k(probe, clear) {
                    lo = probe;
                    best = cand;
                    steps_taken += 1;
                    if steps_taken >= 64 {
                        step = (step * 2).min(most);
                    }
                } else {
                    hit_hi = Some(probe);
                    break;
                }
            }
            if let Some(mut hi) = hit_hi {
                // Refine the exact distance `lo` to the first obstacle.
                while hi - lo > CHAMFER_STEP {
                    let mid = lo + (hi - lo) / 2;
                    if let Some(cand) = try_k(mid, clear) {
                        lo = mid;
                        best = cand;
                    } else {
                        hi = mid;
                    }
                }
                // If a track limited the bevel, conform to it (matching straight-leg
                // spacing when parallel); for holes, pads, vias and keepouts sit halfway
                // between the 90° corner and the obstacle.
                let target = match parallel_k(a, b, c, u, v, hi, lo) {
                    Some(TrackBevel::Parallel(k)) | Some(TrackBevel::Track(k)) => k.clamp(min_step, lo),
                    None => (lo / 2).max(min_step),
                };
                Some(try_k(target, clear).unwrap_or(best))
            } else {
                // Entire bend is clear of obstacles: take the full leg.
                Some(best)
            }
        } else {
            None
        };
        if let Some(next) = cut {
            *path = next;
            any = true;
            i = 1;
        } else {
            i += 1;
        }
    }
    any
}

/// Adjust an already-beveled 45° corner `(a -> p -> q -> c)` when a parallel inner 45°
/// track sits inside it so the bevel matches the straight-leg spacing.
fn align_parallel_bevels(
    path: &mut Vec<Point>,
    min_step: Coord,
    clear: &mut dyn FnMut(&[Point]) -> bool,
    parallel_k: ParallelChamferFn<'_>,
    j_ok: &dyn Fn(&[Point]) -> bool,
) -> bool {
    let mut any = false;
    let mut i = 0;
    while i + 3 < path.len() {
        let (a, p_old, q_old, c) = (path[i], path[i + 1], path[i + 2], path[i + 3]);
        if !is_octilinear(a, p_old) || !is_octilinear(p_old, q_old) || !is_octilinear(q_old, c) {
            i += 1;
            continue;
        }
        let (u, v) = (octilinear_dir(a, p_old), octilinear_dir(q_old, c));
        if u.x * v.x + u.y * v.y != 0 {
            i += 1;
            continue;
        }
        let bevel_dir = u + v;
        if octilinear_dir(p_old, q_old) != Point::new(bevel_dir.x.signum(), bevel_dir.y.signum()) {
            i += 1;
            continue;
        }
        let Some(b) = intersect_octilinear(a, u, c, v) else {
            i += 1;
            continue;
        };
        let kp = steps(p_old, b);
        let kq = steps(b, q_old);
        if kp.abs_diff(kq) > 2 || kp < min_step {
            i += 1;
            continue;
        }
        let k_cur = (kp + kq) / 2;
        let most = steps(a, b).min(steps(b, c));
        if k_cur >= most {
            i += 1;
            continue;
        }
        let try_k = |k: Coord, clear: &mut dyn FnMut(&[Point]) -> bool| -> Option<Vec<Point>> {
            let p = b - Point::new(u.x * k, u.y * k);
            let q = b + Point::new(v.x * k, v.y * k);
            if p == q || !clear(&[p, q]) {
                return None;
            }
            let piece = simplify(vec![a, p, q, c]);
            if piece.len() < 2 {
                return None;
            }
            let candidate = splice(path, i, i + 3, &piece);
            (candidate != *path && no_self_crossing(&candidate) && j_ok(&candidate)).then_some(candidate)
        };
        // Sweep outward from the current bevel to find the first obstacle inside it.
        let mut lo = k_cur;
        let mut hit_hi: Option<Coord> = None;
        let mut step = CHAMFER_SCAN;
        let mut steps_taken = 0usize;
        while lo < most {
            let probe = (lo + step).min(most);
            if try_k(probe, clear).is_some() {
                lo = probe;
                steps_taken += 1;
                if steps_taken >= 64 {
                    step = (step * 2).min(most);
                }
            } else {
                hit_hi = Some(probe);
                break;
            }
        }
        let Some(mut hi) = hit_hi else {
            i += 1;
            continue;
        };
        while hi - lo > CHAMFER_STEP {
            let mid = lo + (hi - lo) / 2;
            if try_k(mid, clear).is_some() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        if let Some(TrackBevel::Parallel(k_par)) = parallel_k(a, b, c, u, v, hi, lo) {
            let target = k_par.clamp(min_step, lo);
            if (target - k_cur).abs() > CHAMFER_STEP
                && let Some(next) = try_k(target, clear)
            {
                let p_new = b - Point::new(u.x * target, u.y * target);
                let q_new = b + Point::new(v.x * target, v.y * target);
                let safe_outward = target >= k_cur || clear(&[p_old, p_new, q_new, q_old]);
                if safe_outward {
                    *path = next;
                    any = true;
                    i += 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    any
}

/// Inspect what obstacle stopped a corner bevel at `hi_k`.
///
/// - If a non-track obstacle (hole, pad, via, keepout, board edge) blocks `[p_hi, q_hi]`,
///   returns `None` so the caller uses the midpoint rule (`lo_k / 2`).
/// - If a parallel 45° track blocks `[p_hi, q_hi]` and has straight legs running parallel
///   alongside `(a -> b)` or `(b -> c)`, returns `TrackBevel::Parallel(k)` preserving the
///   exact straight-leg centreline spacing.
/// - If another track (without parallel straight legs) is the sole blocker, returns
///   `TrackBevel::Track(lo_k)` so the bevel conforms to that track instead of pulling
///   halfway back toward the 90° corner.
#[allow(clippy::too_many_arguments)]
fn parallel_track_chamfer(
    project: &Project,
    copper: &BoardConnectivity,
    layer: LayerId,
    width: Coord,
    net_name: Option<&str>,
    net_clearance: Coord,
    ends: &[(LayerId, Point)],
    skip_tracks: &HashSet<Id>,
    placed: &[PlacedChain],
    a: Point,
    b: Point,
    c: Point,
    u: Point,
    v: Point,
    hi_k: Coord,
    lo_k: Coord,
) -> Option<TrackBevel> {
    let p_hi = b - Point::new(u.x * hi_k, u.y * hi_k);
    let q_hi = b + Point::new(v.x * hi_k, v.y * hi_k);
    let probe = Probe::Track { layer, a: p_hi, b: q_hi, mid: None, width };
    // If anything OTHER than a track (a hole, pad, via, keepout, board edge or copper
    // drawing) clashes with the bevel at `hi_k`, keep the midpoint rule (`None`).
    let skip_all_tracks = |item: &Copper| matches!(item.item, CopperItem::Track(_));
    if route_check::check_with(project, copper, &[probe], net_name, ends, &skip_all_tracks).is_some() {
        return None;
    }

    let probe_geo = Geo::Capsule { a: p_hi, b: q_hi, r: width / 2 };
    let bevel_dir = u + v;
    let inward = v - u;
    let inward_len = ((inward.x as f64).hypot(inward.y as f64)).max(1.0);
    let bit = crate::copper::layer_bit(layer);
    let clearances = copper.clearances(&project.board.rules);

    let is_parallel_to = |p0: Point, p1: Point, dir: Point| -> bool {
        let d = p1 - p0;
        if d == Point::ZERO {
            return false;
        }
        let cross = (d.x as i128 * dir.y as i128 - d.y as i128 * dir.x as i128).abs();
        let span = (d.x.abs().max(d.y.abs()) as i128).max(1);
        cross <= span * 10
    };

    let parallel_leg_gap = |s0: Point, s1: Point, dir: Point, o0: Point, o1: Point| -> Option<f64> {
        if !is_parallel_to(o0, o1, dir) {
            return None;
        }
        let dlen = (dir.x as f64).hypot(dir.y as f64);
        let proj = |p: Point| (p.x as f64 * dir.x as f64 + p.y as f64 * dir.y as f64) / dlen;
        let (sa, sb) = (proj(s0).min(proj(s1)), proj(s0).max(proj(s1)));
        let (oa, ob) = (proj(o0).min(proj(o1)), proj(o0).max(proj(o1)));
        if sa.max(oa) >= sb.min(ob) {
            return None;
        }
        let cross = ((o0.x - s0.x) as f64 * dir.y as f64 - (o0.y - s0.y) as f64 * dir.x as f64).abs();
        let gap = cross / dlen;
        (gap > 1.0).then_some(gap)
    };

    let spacing_from_segments = |segs: &[(Point, Point)]| -> Option<f64> {
        let gap_u = segs.iter().filter_map(|&(o0, o1)| parallel_leg_gap(a, b, u, o0, o1)).fold(f64::INFINITY, f64::min);
        let gap_v = segs.iter().filter_map(|&(o0, o1)| parallel_leg_gap(b, c, v, o0, o1)).fold(f64::INFINITY, f64::min);
        match (gap_u.is_finite(), gap_v.is_finite()) {
            (true, true) => Some((gap_u + gap_v) / 2.0),
            (true, false) => Some(gap_u),
            (false, true) => Some(gap_v),
            (false, false) => None,
        }
    };

    let mut best_parallel: Option<(f64, Coord)> = None;
    let mut hit_any_track = false;
    let search_margin = net_clearance.max(clearances.max) + width;

    // 1. Existing tracks in `copper`.
    for item in copper.query(probe_geo.bounds().grow(search_margin)) {
        if item.layers & bit == 0 {
            continue;
        }
        let CopperItem::Track(tid) = item.item else { continue };
        if skip_tracks.contains(&tid) {
            continue;
        }
        let req = net_clearance.max(clearances.of(item.net)) as f64;
        if item.geo.distance(&probe_geo) >= req {
            continue;
        }
        hit_any_track = true;
        let Some(t) = project.board.tracks.get(tid) else { continue };
        if t.mid.is_some() || !is_parallel_to(t.a, t.b, bevel_dir) {
            continue;
        }
        let d_inner = ((t.a.x - b.x) as f64 * inward.x as f64 + (t.a.y - b.y) as f64 * inward.y as f64) / inward_len;
        if d_inner <= 0.0 {
            continue;
        }
        // Look across all connected tracks on this layer (not just one chain) so a via or
        // T-junction near the bend doesn't hide the parallel straight legs.
        let segs: Vec<(Point, Point)> = query::connected_tracks(project, tid)
            .into_iter()
            .filter_map(|id| project.board.tracks.get(id))
            .filter(|tr| tr.mid.is_none())
            .map(|tr| (tr.a, tr.b))
            .collect();
        let Some(straight_gap) = spacing_from_segments(&segs) else { continue };
        let bevel_dist = d_inner - straight_gap;
        if bevel_dist > 0.0 {
            let k = (bevel_dist * 2.0 / inward_len).round() as Coord;
            if best_parallel.is_none_or(|(bd, _)| d_inner < bd) {
                best_parallel = Some((d_inner, k));
            }
        }
    }

    // 2. Chains already straightened earlier in the same call.
    for pl in placed {
        if pl.layer != layer {
            continue;
        }
        let req = net_clearance.max(clearances.of(pl.net)) as f64;
        let segs: Vec<(Point, Point)> = pl.path.windows(2).map(|w| (w[0], w[1])).collect();
        for &(ta, tb) in &segs {
            let g = Geo::Capsule { a: ta, b: tb, r: pl.width / 2 };
            if g.distance(&probe_geo) >= req {
                continue;
            }
            hit_any_track = true;
            if !is_parallel_to(ta, tb, bevel_dir) {
                continue;
            }
            let Some(straight_gap) = spacing_from_segments(&segs) else { continue };
            let d_inner = ((ta.x - b.x) as f64 * inward.x as f64 + (ta.y - b.y) as f64 * inward.y as f64) / inward_len;
            let bevel_dist = d_inner - straight_gap;
            if bevel_dist > 0.0 {
                let k = (bevel_dist * 2.0 / inward_len).round() as Coord;
                if best_parallel.is_none_or(|(bd, _)| d_inner < bd) {
                    best_parallel = Some((d_inner, k));
                }
            }
        }
    }

    if let Some((_, k)) = best_parallel {
        Some(TrackBevel::Parallel(k))
    } else if hit_any_track {
        Some(TrackBevel::Track(lo_k))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Schematic wires and bus wires (strictly orthogonal 0° / 90°)
// ---------------------------------------------------------------------------

/// Compute straightened orthogonal paths (and, as `options` ask, dangling branch stubs /
/// redundant wire loops to trim) for the schematic wire or bus wire chains containing `ids`.
///
/// Chains stop at pins, sheet pins, bus entries, branches, tees, labels, power flags,
/// no-connect flags and junctions so nothing attached to a wire is ever disconnected.
pub fn plan_wires_with(project: &Project, ids: &[ObjectId], options: StraightenOptions) -> WirePlan {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut chains: Vec<WireChain> = Vec::new();
    for &id in ids {
        if seen.contains(&id) {
            continue;
        }
        let Some(chain) = wire_chain_for_straighten(project, id) else { continue };
        for &wid in &chain.wires {
            seen.insert(wid);
        }
        if chain.path.len() < 2 || chain.path.first() == chain.path.last() {
            continue;
        }
        chains.push(chain);
    }

    let mut removed: HashSet<ObjectId> = HashSet::new();
    let mut out = WirePlan::default();

    // Pass 0: peel dangling stubs and redundant parallel loops one at a time in strict
    // shortest-first order, merging exposed degree-2 chains after each peel.
    let mut keep = chains;
    loop {
        keep.sort_by(|a, b| length(&a.path).total_cmp(&length(&b.path)));
        let victim = keep.iter().position(|chain| {
            let env = SchEnv::new(project, chain.sheet, chain.is_bus, &chain.wires, &removed);
            (options.remove_stubs && is_dangling_wire_stub(chain, &env))
                || (options.remove_loops && is_redundant_wire_loop(chain, &env))
        });
        let Some(idx) = victim else { break };
        let chain = keep.remove(idx);
        for &wid in &chain.wires {
            removed.insert(wid);
            out.remove.push(wid);
        }
        if keep.len() >= 2 {
            keep = merge_exposed_wire_chains(project, keep, &removed);
        }
    }

    // Already-straightened segments on the same sheet/kind, so multi-chain straightening
    // never merges two different chains onto the same collinear segment.
    let mut extra_segs: HashMap<(Id, bool), Vec<(Point, Point)>> = HashMap::new();
    for chain in keep {
        let mut env = SchEnv::new(project, chain.sheet, chain.is_bus, &chain.wires, &removed);
        if let Some(extra) = extra_segs.get(&(chain.sheet, chain.is_bus)) {
            env.other_segs.extend_from_slice(extra);
        }

        let original = chain.path.clone();
        let next = straighten_wire_path(chain.path, &env);
        if has_extent(&next) && next != original && next != simplify(original) {
            let entry = extra_segs.entry((chain.sheet, chain.is_bus)).or_default();
            for w in next.windows(2) {
                entry.push((w[0], w[1]));
            }
            out.paths.push(WirePath { wires: chain.wires, path: next });
        }
    }
    out
}

/// Merge schematic wire/bus chains in `chains` that now meet cleanly at a former
/// T-junction (no anchor and no other non-removed wire touching the join point).
fn merge_exposed_wire_chains(
    project: &Project,
    mut chains: Vec<WireChain>,
    removed: &HashSet<ObjectId>,
) -> Vec<WireChain> {
    let can_join = |a: &WireChain, b: &WireChain, pt: Point| -> bool {
        if a.sheet != b.sheet || a.is_bus != b.is_bus {
            return false;
        }
        let mut own = a.wires.clone();
        own.extend_from_slice(&b.wires);
        let env = SchEnv::new(project, a.sheet, a.is_bus, &own, removed);
        if env.anchors.contains(&pt) {
            return false;
        }
        !env.other_segs.iter().any(|&(oa, ob)| oa == pt || ob == pt || on_segment_inside(pt, oa, ob))
    };

    'outer: loop {
        for i in 0..chains.len() {
            for j in (i + 1)..chains.len() {
                let (a0, a1) = (chains[i].path[0], *chains[i].path.last().expect("len >= 2"));
                let (b0, b1) = (chains[j].path[0], *chains[j].path.last().expect("len >= 2"));
                let shared = if a1 == b0 || a1 == b1 {
                    Some(a1)
                } else if a0 == b0 || a0 == b1 {
                    Some(a0)
                } else {
                    None
                };
                let Some(pt) = shared else { continue };
                if !can_join(&chains[i], &chains[j], pt) {
                    continue;
                }
                let other_a = if a1 == pt { a0 } else { a1 };
                let other_b = if b0 == pt { b1 } else { b0 };
                if other_a == other_b {
                    continue;
                }
                let mut b = chains.remove(j);
                let a = &mut chains[i];
                if a.path[0] == pt {
                    a.path.reverse();
                    a.wires.reverse();
                }
                if *b.path.last().expect("len >= 2") == pt {
                    b.path.reverse();
                    b.wires.reverse();
                }
                a.wires.extend(b.wires);
                a.path.extend(b.path.into_iter().skip(1));
                continue 'outer;
            }
        }
        break;
    }
    chains
}

/// True when `chain` is a dead-end wire/bus stub branching off another wire/bus (a tee
/// at one end and completely open space—no pin, label, junction or other wire—at the
/// other end).
fn is_dangling_wire_stub(chain: &WireChain, env: &SchEnv) -> bool {
    let classify = |pt: Point| -> EndKind {
        if env.anchors.contains(&pt) {
            return EndKind::Anchor;
        }
        let mut touches = 0usize;
        for &(oa, ob) in &env.other_segs {
            if on_segment_inside(pt, oa, ob) {
                touches += 2;
            } else if oa == pt || ob == pt {
                touches += 1;
            }
        }
        if touches >= 2 {
            EndKind::Branch
        } else if touches == 1 {
            EndKind::Anchor
        } else {
            EndKind::Open
        }
    };
    let a = classify(chain.path[0]);
    let b = classify(*chain.path.last().expect("len >= 2"));
    matches!((a, b), (EndKind::Branch, EndKind::Open) | (EndKind::Open, EndKind::Branch))
}

/// True when `chain` is a redundant wire/bus bypass loop (there is already a shorter or
/// equal wire path on the same sheet between `chain`'s endpoints without using `chain`).
fn is_redundant_wire_loop(chain: &WireChain, env: &SchEnv) -> bool {
    let end_a = chain.path[0];
    let end_b = *chain.path.last().expect("len >= 2");
    if end_a == end_b {
        return false;
    }
    let max_dist = length(&chain.path) * 1.05 + 1000.0;
    let mut adj: HashMap<Point, Vec<(Point, f64)>> = HashMap::new();
    for &(oa, ob) in &env.other_segs {
        add_edge_split(&mut adj, oa, ob, true, end_a, end_b);
    }
    if !adj.contains_key(&end_a) || !adj.contains_key(&end_b) {
        return false;
    }
    shortest_alt_path(&adj, end_a, end_b, max_dist, MAX_LOOP_HOPS).is_some()
}

struct WireChain {
    sheet: Id,
    is_bus: bool,
    wires: Vec<ObjectId>,
    path: Vec<Point>,
}

/// Ordered wire/bus chain through `id`, stopping at every electrical anchor (pins, sheet
/// pins, bus entries, branches, tees, labels, power flags, no-connects and junctions).
fn wire_chain_for_straighten(project: &Project, id: ObjectId) -> Option<WireChain> {
    let s = &project.schematic;
    let (is_bus, start_id, sheet) = match id {
        ObjectId::Wire(wid) => (false, wid, s.wires.get(wid)?.sheet),
        ObjectId::BusWire(bid) => (true, bid, s.bus_wires.get(bid)?.sheet),
        _ => return None,
    };

    let segs: Vec<(Id, Point, Point)> = if is_bus {
        s.bus_wires.iter().filter(|b| b.sheet == sheet).map(|b| (b.id, b.a, b.b)).collect()
    } else {
        s.wires.iter().filter(|w| w.sheet == sheet).map(|w| (w.id, w.a, w.b)).collect()
    };
    let start_idx = segs.iter().position(|&(sid, _, _)| sid == start_id)?;

    // Points where a chain must stop (so labels, junctions, pins, etc. stay connected).
    let mut stops: HashSet<Point> = HashSet::new();
    for l in s.labels.iter().filter(|l| l.sheet == sheet) {
        stops.insert(l.pos);
    }
    for j in s.junctions.iter().filter(|j| j.sheet == sheet) {
        stops.insert(j.pos);
    }
    if is_bus {
        for e in s.bus_entries.iter().filter(|e| e.sheet == sheet) {
            stops.insert(e.pos);
        }
    } else {
        for sym in s.symbols.iter().filter(|i| i.sheet == sheet) {
            stops.extend(query::pin_points(project, sym.id));
        }
        for e in s.bus_entries.iter().filter(|e| e.sheet == sheet) {
            stops.insert(e.wire_end());
        }
        for sub in s.sheets.iter().filter(|x| x.parent == Some(sheet)) {
            stops.extend(query::sheet_pin_points(project, sub.id));
        }
        for f in s.power_flags.iter().filter(|f| f.sheet == sheet) {
            stops.insert(f.pos);
        }
        for n in s.no_connects.iter().filter(|n| n.sheet == sheet) {
            stops.insert(n.pos);
        }
    }

    let mut ends: HashMap<Point, Vec<usize>> = HashMap::new();
    for (i, &(_, a, b)) in segs.iter().enumerate() {
        ends.entry(a).or_default().push(i);
        ends.entry(b).or_default().push(i);
    }

    // A segment that has a stop or another segment's endpoint strictly inside it is pinned:
    // moving it would detach that label/junction/tee.
    let seg_pinned = |idx: usize| -> bool {
        let (_, a, b) = segs[idx];
        stops.iter().any(|&q| on_segment_inside(q, a, b))
            || ends.keys().any(|&q| q != a && q != b && on_segment_inside(q, a, b))
    };
    if seg_pinned(start_idx) {
        return None;
    }

    let can_continue = |q: Point| -> bool {
        !stops.contains(&q)
            && ends.get(&q).is_some_and(|v| v.len() == 2)
            && !segs.iter().any(|&(_, a, b)| on_segment_inside(q, a, b))
    };

    let extend = |from_pt: Point| -> Vec<(usize, Point)> {
        let mut out = Vec::new();
        let (mut prev, mut at) = (start_idx, from_pt);
        while can_continue(at) {
            let Some(&next) = ends[&at].iter().find(|&&j| j != prev) else { break };
            if next == start_idx || out.iter().any(|&(j, _)| j == next) || seg_pinned(next) {
                break;
            }
            let (_, a, b) = segs[next];
            let far = if a == at { b } else { a };
            out.push((next, far));
            (prev, at) = (next, far);
        }
        out
    };

    let (_, sa, sb) = segs[start_idx];
    let back = extend(sa);
    let ahead = extend(sb);
    let make_id = |sid: Id| if is_bus { ObjectId::BusWire(sid) } else { ObjectId::Wire(sid) };
    let wires: Vec<ObjectId> = back
        .iter()
        .rev()
        .map(|&(idx, _)| make_id(segs[idx].0))
        .chain([make_id(start_id)])
        .chain(ahead.iter().map(|&(idx, _)| make_id(segs[idx].0)))
        .collect();
    let path: Vec<Point> =
        back.iter().rev().map(|&(_, p)| p).chain([sa, sb]).chain(ahead.iter().map(|&(_, p)| p)).collect();
    Some(WireChain { sheet, is_bus, wires, path })
}

/// Schematic obstacles and anchors on one sheet for validating and scoring wire paths.
struct SchEnv {
    other_segs: Vec<(Point, Point)>,
    foreign_segs: Vec<(Point, Point)>,
    anchors: Vec<Point>,
    symbol_boxes: Vec<Rect>,
    /// Outward unit direction (away from symbol body) at each pin position.
    pin_exits: HashMap<Point, Point>,
}

impl SchEnv {
    fn new(project: &Project, sheet: Id, is_bus: bool, own_wires: &[ObjectId], removed: &HashSet<ObjectId>) -> Self {
        let s = &project.schematic;
        let own: HashSet<ObjectId> = own_wires.iter().chain(removed).copied().collect();

        let (other_segs, foreign_segs) = if is_bus {
            let other = s
                .bus_wires
                .iter()
                .filter(|b| b.sheet == sheet && !own.contains(&ObjectId::BusWire(b.id)))
                .map(|b| (b.a, b.b))
                .collect();
            let foreign = s.wires.iter().filter(|w| w.sheet == sheet).map(|w| (w.a, w.b)).collect();
            (other, foreign)
        } else {
            let other = s
                .wires
                .iter()
                .filter(|w| w.sheet == sheet && !own.contains(&ObjectId::Wire(w.id)))
                .map(|w| (w.a, w.b))
                .collect();
            let foreign = s.bus_wires.iter().filter(|b| b.sheet == sheet).map(|b| (b.a, b.b)).collect();
            (other, foreign)
        };

        let mut anchors: Vec<Point> = Vec::new();
        let mut pin_exits: HashMap<Point, Point> = HashMap::new();
        let mut symbol_boxes: Vec<Rect> = Vec::new();

        for l in s.labels.iter().filter(|l| l.sheet == sheet) {
            anchors.push(l.pos);
        }
        for j in s.junctions.iter().filter(|j| j.sheet == sheet) {
            anchors.push(j.pos);
        }
        for f in s.power_flags.iter().filter(|f| f.sheet == sheet) {
            anchors.push(f.pos);
        }
        for n in s.no_connects.iter().filter(|n| n.sheet == sheet) {
            anchors.push(n.pos);
        }
        for e in s.bus_entries.iter().filter(|e| e.sheet == sheet) {
            anchors.push(e.pos);
            anchors.push(e.wire_end());
        }
        for sub in s.sheets.iter().filter(|x| x.parent == Some(sheet)) {
            anchors.extend(query::sheet_pin_points(project, sub.id));
            let r = sub.rect();
            // Shrink by 1 nm so wires touching the boundary at a sheet pin don't count as inside.
            if r.width() > 2 && r.height() > 2 {
                symbol_boxes.push(Rect::from_points(
                    Point::new(r.min.x + 1, r.min.y + 1),
                    Point::new(r.max.x - 1, r.max.y - 1),
                ));
            }
        }
        for inst in s.symbols.iter().filter(|i| i.sheet == sheet) {
            let Some(sym) = query::symbol_of_instance(project, inst) else { continue };
            let t = inst.transform();
            for pin in sym.pins.iter() {
                let outer = t.point(pin.pos);
                let inner = t.point(pin.inner_end());
                anchors.push(outer);
                let out_dir = Point::new((outer.x - inner.x).signum(), (outer.y - inner.y).signum());
                if out_dir != Point::ZERO {
                    pin_exits.insert(outer, out_dir);
                }
            }
            if let Some(body) = symbol_body_rect(sym, &t) {
                symbol_boxes.push(body);
            }
        }

        SchEnv { other_segs, foreign_segs, anchors, symbol_boxes, pin_exits }
    }

    /// True if `way` (with endpoints `way[0]` and `way[last]` fixed on the chain) is
    /// strictly orthogonal and introduces no unintended electrical connections or bus clashes.
    fn is_safe(&self, way: &[Point]) -> bool {
        if way.len() < 2 {
            return false;
        }
        for w in way.windows(2) {
            if w[0] == w[1] || !is_orthogonal(w[0], w[1]) {
                return false;
            }
        }
        if !no_self_crossing(way) {
            return false;
        }
        let start = way[0];
        let end = *way.last().expect("len >= 2");

        // No anchor (pin, label, junction, ...) other than the two fixed ends may lie on `way`.
        for &q in &self.anchors {
            if q == start || q == end {
                continue;
            }
            if point_on_polyline(q, way) {
                return false;
            }
        }

        // Other wires/buses of the same kind: no collinear overlap, no endpoint on `way`,
        // and no inner corner of `way` landing on another wire.
        for &(oa, ob) in &self.other_segs {
            if oa != start && oa != end && point_on_polyline(oa, way) {
                return false;
            }
            if ob != start && ob != end && point_on_polyline(ob, way) {
                return false;
            }
            for &v in &way[1..way.len() - 1] {
                if v == oa || v == ob || on_segment_inside(v, oa, ob) {
                    return false;
                }
            }
            for w in way.windows(2) {
                if collinear_overlap(w[0], w[1], oa, ob) {
                    return false;
                }
            }
        }

        // Foreign kind (wire vs bus): must never touch or cross anywhere.
        for &(fa, fb) in &self.foreign_segs {
            for w in way.windows(2) {
                if segments_touch(w[0], w[1], fa, fb) {
                    return false;
                }
            }
        }
        true
    }

    /// Soft aesthetic score for a schematic wire path (lower is better).
    fn score(&self, way: &[Point], original: &[Point]) -> SchScore {
        let mut body_hits = 0usize;
        let mut crossings = 0usize;
        for w in way.windows(2) {
            for r in &self.symbol_boxes {
                if seg_enters_rect(w[0], w[1], *r) {
                    body_hits += 1;
                }
            }
            for &(oa, ob) in &self.other_segs {
                if seg_intersection(w[0], w[1], oa, ob).is_some() {
                    crossings += 1;
                }
            }
        }
        let mut bad_pin_exit = 0usize;
        let mut non_axial_pin_exit = 0usize;
        if way.len() >= 2 {
            if let Some(&out) = self.pin_exits.get(&way[0]) {
                let d = Point::new((way[1].x - way[0].x).signum(), (way[1].y - way[0].y).signum());
                let dot = d.x * out.x + d.y * out.y;
                if dot < 0 {
                    bad_pin_exit += 1;
                } else if dot == 0 {
                    non_axial_pin_exit += 1;
                }
            }
            let n = way.len();
            if let Some(&out) = self.pin_exits.get(&way[n - 1]) {
                let d = Point::new((way[n - 2].x - way[n - 1].x).signum(), (way[n - 2].y - way[n - 1].y).signum());
                let dot = d.x * out.x + d.y * out.y;
                if dot < 0 {
                    bad_pin_exit += 1;
                } else if dot == 0 {
                    non_axial_pin_exit += 1;
                }
            }
        }
        let off_grid =
            way[1..way.len().saturating_sub(1)].iter().filter(|p| p.x % SCH_GRID != 0 || p.y % SCH_GRID != 0).count();
        SchScore {
            body_hits,
            bad_pin_exit,
            crossings,
            non_axial_pin_exit,
            corners: way.len().saturating_sub(2),
            off_grid,
            length: length(way).round() as i64,
            deviation: path_deviation(way, original),
        }
    }

    /// Clean orthogonal candidate paths from `a` to `b`: 1 straight, 2 L-bends, and (when
    /// needed to exit pins axially or route around a symbol) grid-snapped 3-segment
    /// Z/U-bends.
    fn candidates(&self, a: Point, b: Point, existing: &[Point]) -> Vec<Vec<Point>> {
        if a == b {
            return Vec::new();
        }
        let mut out = if is_orthogonal(a, b) {
            vec![vec![a, b]]
        } else {
            vec![vec![a, Point::new(b.x, a.y), b], vec![a, Point::new(a.x, b.y), b]]
        };

        // If no simple 1- or 2-segment path is completely clean (safe, 0 body hits, 0 bad
        // or non-axial pin exits), also generate grid-aligned 3-segment Z/U-bends using
        // pin axial stubs, snapped midpoints, existing vertices and symbol margins.
        let clean_simple = out.iter().any(|w| {
            self.is_safe(w) && {
                let sc = self.score(w, existing);
                sc.body_hits == 0 && sc.bad_pin_exit == 0 && sc.non_axial_pin_exit == 0
            }
        });
        if !clean_simple {
            let mut xs = vec![snap_sch_grid((a.x + b.x) / 2)];
            let mut ys = vec![snap_sch_grid((a.y + b.y) / 2)];
            // Axial 2.54 mm exit stubs from any pin at `a` or `b`.
            for pt in [a, b] {
                if let Some(&dir) = self.pin_exits.get(&pt) {
                    if dir.x != 0 {
                        xs.push(snap_sch_grid(pt.x + dir.x * SCH_STEP));
                    }
                    if dir.y != 0 {
                        ys.push(snap_sch_grid(pt.y + dir.y * SCH_STEP));
                    }
                }
            }
            for &p in existing {
                xs.push(p.x);
                ys.push(p.y);
            }
            let span = Rect::from_points(a, b).grow(SCH_STEP * 2);
            for r in &self.symbol_boxes {
                if r.intersects(&span) {
                    xs.push(floor_sch_grid(r.min.x - SCH_STEP));
                    xs.push(ceil_sch_grid(r.max.x + SCH_STEP));
                    ys.push(floor_sch_grid(r.min.y - SCH_STEP));
                    ys.push(ceil_sch_grid(r.max.y + SCH_STEP));
                }
            }
            xs.sort_unstable();
            xs.dedup();
            ys.sort_unstable();
            ys.dedup();
            for x in xs {
                if x != a.x && x != b.x {
                    out.push(vec![a, Point::new(x, a.y), Point::new(x, b.y), b]);
                }
            }
            for y in ys {
                if y != a.y && y != b.y {
                    out.push(vec![a, Point::new(a.x, y), Point::new(b.x, y), b]);
                }
            }
        }
        out
    }
}

fn snap_sch_grid(v: Coord) -> Coord {
    ((v as f64 / SCH_GRID as f64).round() as Coord) * SCH_GRID
}

fn floor_sch_grid(v: Coord) -> Coord {
    ((v as f64 / SCH_GRID as f64).floor() as Coord) * SCH_GRID
}

fn ceil_sch_grid(v: Coord) -> Coord {
    ((v as f64 / SCH_GRID as f64).ceil() as Coord) * SCH_GRID
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SchScore {
    body_hits: usize,
    bad_pin_exit: usize,
    crossings: usize,
    non_axial_pin_exit: usize,
    corners: usize,
    off_grid: usize,
    length: i64,
    deviation: i64,
}

fn straighten_wire_path(path: Vec<Point>, env: &SchEnv) -> Vec<Point> {
    let original = path.clone();
    let mut path = simplify(path);
    if path.len() < 2 {
        return original;
    }
    if path != original && !env.is_safe(&path) {
        path = original.clone();
    }

    for _ in 0..PASSES {
        let before = path.clone();
        let a = unwind_wire_knots(&mut path, &original, env);
        let b = rectify_wire_off_angle(&mut path, &original, env);
        let c = wire_shortcuts(&mut path, &original, env);
        if !a && !b && !c && path == before {
            break;
        }
    }
    path
}

fn unwind_wire_knots(path: &mut Vec<Point>, original: &[Point], env: &SchEnv) -> bool {
    let mut any = false;
    'cross: loop {
        if path.len() < 4 {
            break;
        }
        for i in 0..path.len() - 3 {
            for j in (i + 2..path.len() - 1).rev() {
                if let Some(x) = seg_intersection(path[i], path[i + 1], path[j], path[j + 1]) {
                    let mut cands = env.candidates(path[i], path[j + 1], path);
                    cands.push(simplify(vec![path[i], x, path[j + 1]]));
                    let best = cands
                        .into_iter()
                        .filter(|w| env.is_safe(w))
                        .map(|w| {
                            let next = splice(path, i, j + 1, &w);
                            let sc = env.score(&next, original);
                            (next, sc)
                        })
                        .filter(|(next, _)| next.len() >= 2 && *next != *path && no_self_crossing(next))
                        .min_by_key(|(_, sc)| *sc);
                    if let Some((next, _)) = best {
                        *path = next;
                        any = true;
                        continue 'cross;
                    }
                }
            }
        }
        break;
    }
    any
}

fn rectify_wire_off_angle(path: &mut Vec<Point>, original: &[Point], env: &SchEnv) -> bool {
    let mut any = false;
    let mut k = 0;
    while k + 1 < path.len() {
        if is_orthogonal(path[k], path[k + 1]) {
            k += 1;
            continue;
        }
        let mut cands: Vec<(usize, usize, Vec<Point>)> = Vec::new();
        // Slide path[k] along previous orthogonal segment.
        if k > 0 && is_orthogonal(path[k - 1], path[k]) {
            let q = if path[k - 1].x == path[k].x {
                Point::new(path[k - 1].x, path[k + 1].y)
            } else {
                Point::new(path[k + 1].x, path[k - 1].y)
            };
            cands.push((k - 1, k + 1, vec![path[k - 1], q, path[k + 1]]));
        }
        // Slide path[k+1] along next orthogonal segment.
        if k + 2 < path.len() && is_orthogonal(path[k + 1], path[k + 2]) {
            let q = if path[k + 1].x == path[k + 2].x {
                Point::new(path[k + 2].x, path[k].y)
            } else {
                Point::new(path[k].x, path[k + 2].y)
            };
            cands.push((k, k + 2, vec![path[k], q, path[k + 2]]));
        }
        // Direct orthogonal candidates (L-bends, and Z/U-bends if blocked).
        for way in env.candidates(path[k], path[k + 1], path) {
            cands.push((k, k + 1, way));
        }
        if k > 0 {
            for way in env.candidates(path[k - 1], path[k + 1], path) {
                cands.push((k - 1, k + 1, way));
            }
        }
        if k + 2 < path.len() {
            for way in env.candidates(path[k], path[k + 2], path) {
                cands.push((k, k + 2, way));
            }
        }

        let cur_non_orth = non_orthogonal_count(path);
        let best = cands
            .into_iter()
            .filter_map(|(lo, hi, raw)| {
                let way = simplify(raw);
                if !env.is_safe(&way) {
                    return None;
                }
                let next = splice(path, lo, hi, &way);
                if next == *path || non_orthogonal_count(&next) >= cur_non_orth || !no_self_crossing(&next) {
                    return None;
                }
                let sc = env.score(&next, original);
                let non_orth = non_orthogonal_count(&next);
                Some((next, (non_orth, sc)))
            })
            .min_by_key(|(_, key)| *key);

        if let Some((next, _)) = best {
            *path = next;
            any = true;
            k = k.saturating_sub(1);
        } else {
            k += 1;
        }
    }
    any
}

fn wire_shortcuts(path: &mut Vec<Point>, original: &[Point], env: &SchEnv) -> bool {
    let mut any = false;
    let mut i = 0;
    while i + 2 < path.len() {
        let mut taken = false;
        let far = (i + WINDOW + 1).min(path.len() - 1);
        for j in (i + 2..=far).rev() {
            let sub = &path[i..=j];
            let old_sc = env.score(sub, original);
            let old_non_orth = non_orthogonal_count(sub);
            let best = env
                .candidates(path[i], path[j], path)
                .into_iter()
                .filter_map(|raw| {
                    let way = simplify(raw);
                    if !env.is_safe(&way) {
                        return None;
                    }
                    let new_sc = env.score(&way, original);
                    let improves = old_non_orth > 0
                        || (new_sc.body_hits < old_sc.body_hits && new_sc.corners <= old_sc.corners)
                        || (new_sc.bad_pin_exit < old_sc.bad_pin_exit
                            && new_sc.body_hits <= old_sc.body_hits
                            && new_sc.corners <= old_sc.corners)
                        || (new_sc.non_axial_pin_exit < old_sc.non_axial_pin_exit
                            && new_sc.body_hits <= old_sc.body_hits
                            && new_sc.bad_pin_exit <= old_sc.bad_pin_exit
                            && new_sc.crossings <= old_sc.crossings
                            && new_sc.corners <= old_sc.corners)
                        || (new_sc.off_grid < old_sc.off_grid
                            && new_sc.body_hits <= old_sc.body_hits
                            && new_sc.bad_pin_exit <= old_sc.bad_pin_exit
                            && new_sc.crossings <= old_sc.crossings
                            && new_sc.non_axial_pin_exit <= old_sc.non_axial_pin_exit
                            && new_sc.corners <= old_sc.corners)
                        || (new_sc.body_hits <= old_sc.body_hits
                            && new_sc.bad_pin_exit <= old_sc.bad_pin_exit
                            && new_sc.crossings <= old_sc.crossings
                            && new_sc.non_axial_pin_exit <= old_sc.non_axial_pin_exit
                            && (new_sc.corners < old_sc.corners
                                || (new_sc.corners == old_sc.corners && new_sc.length < old_sc.length - GAIN as i64)));
                    if !improves {
                        return None;
                    }
                    let next = splice(path, i, j, &way);
                    if next == *path || !no_self_crossing(&next) {
                        return None;
                    }
                    Some((next, new_sc))
                })
                .min_by_key(|(_, sc)| *sc);

            if let Some((next, _)) = best {
                *path = next;
                taken = true;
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

/// Inner body bounding box of a symbol instance in world coordinates (from its graphics,
/// inset by 1 nm so wires terminating on its outline don't count as penetrating it).
fn symbol_body_rect(sym: &Symbol, t: &Transform) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    let mut add = |p: Point| {
        let wp = t.point(p);
        r = Some(match r {
            Some(acc) => acc.union(Rect::around(wp, 0)),
            None => Rect::around(wp, 0),
        });
    };
    for g in &sym.graphics {
        match &g.shape {
            Shape::Line { a, b, .. } => {
                add(*a);
                add(*b);
            }
            Shape::Rect { a, b, .. } => {
                add(*a);
                add(*b);
                add(Point::new(a.x, b.y));
                add(Point::new(b.x, a.y));
            }
            Shape::Circle { center, radius, .. } => {
                add(*center + Point::new(*radius, *radius));
                add(*center - Point::new(*radius, *radius));
            }
            Shape::Arc { center, radius, .. } => {
                add(*center + Point::new(*radius, *radius));
                add(*center - Point::new(*radius, *radius));
            }
            Shape::Polygon { points, .. } => {
                for &p in points {
                    add(p);
                }
            }
        }
    }
    r.filter(|b| b.width() > 2 && b.height() > 2)
        .map(|b| Rect::from_points(Point::new(b.min.x + 1, b.min.y + 1), Point::new(b.max.x - 1, b.max.y - 1)))
}

// ---------------------------------------------------------------------------
// Geometry helpers
// ---------------------------------------------------------------------------

fn is_orthogonal(a: Point, b: Point) -> bool {
    a.x == b.x || a.y == b.y
}

fn is_octilinear(a: Point, b: Point) -> bool {
    let dx = (b.x - a.x).abs();
    let dy = (b.y - a.y).abs();
    dx == 0 || dy == 0 || dx.abs_diff(dy) <= 2
}

/// Nearest of the 8 octilinear directions (`dx, dy in {-1, 0, 1}`).
fn octilinear_dir(a: Point, b: Point) -> Point {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (ax, ay) = (dx.abs() as f64, dy.abs() as f64);
    // tan(22.5°) = sqrt(2) - 1
    const TAN_22_5: f64 = 0.414_213_562_373_095_05;
    if ay < ax * TAN_22_5 {
        Point::new(dx.signum(), 0)
    } else if ax < ay * TAN_22_5 {
        Point::new(0, dy.signum())
    } else {
        Point::new(dx.signum(), dy.signum())
    }
}

/// Intersection of line `(p1, d1)` and line `(p2, d2)` for octilinear direction vectors.
fn intersect_octilinear(p1: Point, d1: Point, p2: Point, d2: Point) -> Option<Point> {
    let det = d1.x as i128 * d2.y as i128 - d1.y as i128 * d2.x as i128;
    if det == 0 {
        return None;
    }
    let rx = (p2.x - p1.x) as i128;
    let ry = (p2.y - p1.y) as i128;
    let num = rx * d2.y as i128 - ry * d2.x as i128;
    let t = num as f64 / det as f64;
    let q = Point::new(p1.x + (t * d1.x as f64).round() as Coord, p1.y + (t * d1.y as f64).round() as Coord);
    (is_octilinear(p1, q) && is_octilinear(q, p2)).then_some(q)
}

/// Octilinear ways from `a` to `b`: 1 segment if already a 45° multiple, else the two
/// 2-segment straight+diagonal doglegs.
fn octilinear_connections(a: Point, b: Point) -> Vec<Vec<Point>> {
    let d = b - a;
    let (dx, dy) = (d.x.abs(), d.y.abs());
    if dx == 0 || dy == 0 || dx.abs_diff(dy) <= 2 {
        return vec![vec![a, b]];
    }
    let m = dx.min(dy);
    let diag = Point::new(d.x.signum() * m, d.y.signum() * m);
    vec![vec![a, a + diag, b], vec![a, b - diag, b]]
}

fn is_acute(a: Point, b: Point, c: Point) -> bool {
    let (u, v) = (b - a, c - b);
    (u.x as i128 * v.x as i128 + u.y as i128 * v.y as i128) < 0
}

fn acute_count(path: &[Point]) -> usize {
    path.windows(3).filter(|w| is_acute(w[0], w[1], w[2])).count()
}

fn off_angle_count(path: &[Point]) -> usize {
    path.windows(2).filter(|w| !is_octilinear(w[0], w[1])).count()
}

fn non_orthogonal_count(path: &[Point]) -> usize {
    path.windows(2).filter(|w| !is_orthogonal(w[0], w[1])).count()
}

/// Boundary join check: neither join may become acute (unless it was already acute and
/// stays no worse).
fn fits_relaxed(path: &[Point], i: usize, j: usize, way: &[Point]) -> bool {
    if way.len() < 2 {
        return false;
    }
    let start_ok = i == 0 || !is_acute(path[i - 1], way[0], way[1]) || is_acute(path[i - 1], path[i], path[i + 1]);
    let end_ok = j + 1 == path.len()
        || !is_acute(way[way.len() - 2], way[way.len() - 1], path[j + 1])
        || is_acute(path[j - 1], path[j], path[j + 1]);
    start_ok && end_ok
}

fn splice(path: &[Point], lo: usize, hi: usize, way: &[Point]) -> Vec<Point> {
    let mut next = path[..lo].to_vec();
    next.extend_from_slice(way);
    next.extend_from_slice(&path[hi + 1..]);
    simplify(next)
}

fn steps(p: Point, q: Point) -> Coord {
    (q.x - p.x).abs().max((q.y - p.y).abs())
}

/// Sum of distances from `way`'s vertices to the `original` polyline (nm), used as a
/// tie-breaker so straightened paths stay close to where the user routed them.
fn path_deviation(way: &[Point], original: &[Point]) -> i64 {
    if original.len() < 2 {
        return 0;
    }
    way.iter()
        .map(|&p| {
            original
                .windows(2)
                .map(|w| crate::copper::point_seg_dist(p, w[0], w[1]))
                .fold(f64::INFINITY, f64::min)
                .round() as i64
        })
        .sum()
}

/// Strict interior intersection of two segments `(a, b)` and `(c, d)`, if any.
fn seg_intersection(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let r = b - a;
    let s = d - c;
    let denom = r.x as i128 * s.y as i128 - r.y as i128 * s.x as i128;
    if denom == 0 {
        return None;
    }
    let qp = c - a;
    let t_num = qp.x as i128 * s.y as i128 - qp.y as i128 * s.x as i128;
    let u_num = qp.x as i128 * r.y as i128 - qp.y as i128 * r.x as i128;
    let (lo, hi) = if denom > 0 { (0, denom) } else { (denom, 0) };
    if t_num > lo && t_num < hi && u_num > lo && u_num < hi {
        let t = t_num as f64 / denom as f64;
        Some(Point::new(a.x + (t * r.x as f64).round() as Coord, a.y + (t * r.y as f64).round() as Coord))
    } else {
        None
    }
}

/// True if no non-adjacent segments of `path` intersect or touch.
fn no_self_crossing(path: &[Point]) -> bool {
    if path.len() < 4 {
        return true;
    }
    for i in 0..path.len() - 3 {
        for j in i + 2..path.len() - 1 {
            if segments_touch(path[i], path[i + 1], path[j], path[j + 1]) {
                return false;
            }
        }
    }
    true
}

fn point_on_polyline(q: Point, path: &[Point]) -> bool {
    path.windows(2).any(|w| q == w[0] || q == w[1] || on_segment_inside(q, w[0], w[1]))
}

/// True if `(a, b)` and `(c, d)` are collinear and share a positive-length overlap.
fn collinear_overlap(a: Point, b: Point, c: Point, d: Point) -> bool {
    let cross = |p: Point, q: Point, r: Point| -> i128 {
        (q.x - p.x) as i128 * (r.y - p.y) as i128 - (q.y - p.y) as i128 * (r.x - p.x) as i128
    };
    if cross(a, b, c) != 0 || cross(a, b, d) != 0 {
        return false;
    }
    let (a0, a1, c0, c1) = if (b.x - a.x).abs() >= (b.y - a.y).abs() {
        (a.x.min(b.x), a.x.max(b.x), c.x.min(d.x), c.x.max(d.x))
    } else {
        (a.y.min(b.y), a.y.max(b.y), c.y.min(d.y), c.y.max(d.y))
    };
    a0.max(c0) < a1.min(c1)
}

/// True if segments `(a, b)` and `(c, d)` intersect or touch anywhere (including endpoints
/// and collinear overlap).
fn segments_touch(a: Point, b: Point, c: Point, d: Point) -> bool {
    if a == c || a == d || b == c || b == d {
        return true;
    }
    if on_segment_inside(a, c, d)
        || on_segment_inside(b, c, d)
        || on_segment_inside(c, a, b)
        || on_segment_inside(d, a, b)
    {
        return true;
    }
    collinear_overlap(a, b, c, d) || seg_intersection(a, b, c, d).is_some()
}

/// True if segment `(a, b)` passes through the interior of axis-aligned rectangle `r`.
fn seg_enters_rect(a: Point, b: Point, r: Rect) -> bool {
    if r.contains(a) || r.contains(b) {
        return true;
    }
    // Liang-Barsky clip against [r.min, r.max].
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, (a.x - r.min.x) as f64),
        (dx, (r.max.x - a.x) as f64),
        (-dy, (a.y - r.min.y) as f64),
        (dy, (r.max.y - a.y) as f64),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    t0 < t1
}
