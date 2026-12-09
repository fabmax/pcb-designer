//! Tests for local PCB track and schematic wire straightening.

use editor_core::command::{TrackPath, WirePath};
use editor_core::connectivity::Connectivity;
use editor_core::copper::BoardConnectivity;
use editor_core::drc;
use editor_core::straighten::{
    StraightenOptions, TrackPlan, WirePlan, plan_tracks_with, plan_wires_with, straighten_track_path,
};

// Everything on, deleting stubs and loops included (the tool's default deletes nothing).
fn plan_tracks(project: &Project, copper: &BoardConnectivity, ids: &[Id]) -> TrackPlan {
    plan_tracks_with(project, copper, ids, StraightenOptions::ALL)
}

fn straighten_tracks(project: &Project, copper: &BoardConnectivity, ids: &[Id]) -> Vec<TrackPath> {
    plan_tracks(project, copper, ids).paths
}

fn plan_wires(project: &Project, ids: &[ObjectId]) -> WirePlan {
    plan_wires_with(project, ids, StraightenOptions::ALL)
}

fn straighten_wires(project: &Project, ids: &[ObjectId]) -> Vec<WirePath> {
    plan_wires(project, ids).paths
}
use editor_core::{Command, Editor};
use model::*;

const W: Coord = 250_000;
const L: LayerId = LayerId::TOP_COPPER;

fn p(x: f64, y: f64) -> Point {
    Point::mm(x, y)
}

fn conn(project: &Project) -> BoardConnectivity {
    BoardConnectivity::build(project, &Connectivity::build(project))
}

fn assert_octilinear(path: &[Point]) {
    for w in path.windows(2) {
        let (dx, dy) = ((w[1].x - w[0].x).abs(), (w[1].y - w[0].y).abs());
        assert!(dx == 0 || dy == 0 || dx.abs_diff(dy) <= 2, "not octilinear: {path:?}");
    }
}

fn assert_no_acute_or_square(path: &[Point]) {
    for w in path.windows(3) {
        let (u, v) = (w[1] - w[0], w[2] - w[1]);
        let dot = u.x as i128 * v.x as i128 + u.y as i128 * v.y as i128;
        assert!(dot > 0, "corner sharper than or equal to 90°: {w:?} in {path:?}");
    }
}

fn assert_orthogonal(path: &[Point]) {
    for w in path.windows(2) {
        assert!(w[0].x == w[1].x || w[0].y == w[1].y, "not orthogonal: {path:?}");
    }
}

fn add_track(ed: &mut Editor, pts: &[Point]) -> Vec<Id> {
    let cs =
        ed.execute(Command::AddTrack { layer: L, points: pts.to_vec(), width: Some(W), mids: Vec::new() }).unwrap();
    cs.ids().filter_map(|id| if let ObjectId::Track(t) = id { Some(t) } else { None }).collect()
}

fn add_wire(ed: &mut Editor, pts: &[Point]) -> Vec<ObjectId> {
    let cs = ed.execute(Command::AddWire { sheet: None, points: pts.to_vec() }).unwrap();
    cs.ids().filter(|id| matches!(id, ObjectId::Wire(_))).collect()
}

/// Reproduces the user's R7 layout: vertical out of pad 1, 90° corner, slightly slanted
/// almost-horizontal middle run above an obstacle (pad 2 + via), then 45° down-right.
#[test]
fn track_slanted_middle_and_square_corner_above_obstacle() {
    let mut ed = Editor::new(Project::new("T"));
    // Obstacle representing R7 pad 2 + via below the horizontal run.
    ed.execute(Command::AddVia { pos: p(1.6, 0.0), diameter: Some(mm(1.0)), drill: Some(mm(0.5)), span: None })
        .unwrap();
    ed.execute(Command::AddVia { pos: p(3.0, 0.0), diameter: Some(mm(0.9)), drill: Some(mm(0.4)), span: None })
        .unwrap();
    // Slanted track going above the obstacles: vertical, slightly tilted, 45°.
    let tracks = add_track(&mut ed, &[p(0.0, 0.0), p(0.0, 2.2), p(4.8, 1.9), p(6.7, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[1]]);
    assert_eq!(paths.len(), 1, "expected chain to be straightened");
    let path = &paths[0].path;
    assert_eq!(path[0], p(0.0, 0.0));
    assert_eq!(*path.last().unwrap(), p(6.7, 0.0));
    assert_octilinear(path);
    assert_no_acute_or_square(path);

    ed.execute(Command::SetTrackPaths { paths }).unwrap();
    let report = drc::run(ed.project(), &conn(ed.project()));
    let clearance_errs: Vec<_> =
        report.iter().filter(|v| matches!(v.kind, ViolationKind::Short | ViolationKind::Clearance)).collect();
    assert!(clearance_errs.is_empty(), "straightening must not break DRC: {clearance_errs:?}");
}

#[test]
fn track_single_off_angle_segment_becomes_clean_dogleg() {
    let mut ed = Editor::new(Project::new("T"));
    let tracks = add_track(&mut ed, &[p(0.0, 0.0), p(5.0, 1.2)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    assert_eq!(paths.len(), 1);
    let path = &paths[0].path;
    assert_eq!(path.len(), 3, "single slanted track becomes 45°+straight dogleg: {path:?}");
    assert_eq!((path[0], path[2]), (p(0.0, 0.0), p(5.0, 1.2)));
    assert_octilinear(path);
    assert_no_acute_or_square(path);
}

#[test]
fn track_knot_self_crossing_and_staircase_unwound() {
    // A self-crossing loop ("vozel") in free space.
    let knot = vec![p(0.0, 0.0), p(4.0, 0.0), p(4.0, 2.0), p(2.0, 2.0), p(2.0, -2.0), p(6.0, -2.0), p(8.0, 0.0)];
    let clean = straighten_track_path(knot, W, &mut |_| true);
    assert_eq!(clean, vec![p(0.0, 0.0), p(8.0, 0.0)], "knot unwinds to direct straight line");

    // A staircase with an acute hairpin kink.
    let hairpin = vec![p(0.0, 0.0), p(5.0, 0.0), p(3.0, 1.0), p(6.0, 1.0), p(10.0, 1.0)];
    let clean = straighten_track_path(hairpin, W, &mut |_| true);
    assert_octilinear(&clean);
    assert_no_acute_or_square(&clean);
    assert_eq!(clean.len(), 3, "hairpin collapses to one 45°+straight dogleg: {clean:?}");
}

#[test]
fn track_already_clean_is_untouched() {
    let mut ed = Editor::new(Project::new("T"));
    let tracks = add_track(&mut ed, &[p(0.0, 0.0), p(3.0, 0.0), p(5.0, 2.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    assert!(paths.is_empty(), "already-clean 45° dogleg should not change: {paths:?}");
}

#[test]
fn track_locked_and_arc_are_untouched() {
    let mut ed = Editor::new(Project::new("T"));
    let tracks = add_track(&mut ed, &[p(0.0, 0.0), p(5.0, 1.2)]);
    let mut t = ed.project().board.tracks.get(tracks[0]).unwrap().clone();
    t.locked = true;
    ed.execute(Command::Update { objects: vec![Object::Track(t)] }).unwrap();
    let copper = conn(ed.project());
    assert!(straighten_tracks(ed.project(), &copper, &[tracks[0]]).is_empty());

    // Arc track stays untouched.
    let cs = ed
        .execute(Command::AddTrack {
            layer: L,
            points: vec![p(0.0, 5.0), p(4.0, 5.0)],
            width: Some(W),
            mids: vec![Some(p(2.0, 6.0))],
        })
        .unwrap();
    let arc_id = cs.ids().find_map(|id| if let ObjectId::Track(t) = id { Some(t) } else { None }).unwrap();
    let copper = conn(ed.project());
    assert!(straighten_tracks(ed.project(), &copper, &[arc_id]).is_empty());
}

#[test]
fn track_respects_keepout_and_other_net_clearance() {
    let mut ed = Editor::new(Project::new("T"));
    // Keepout right between (0,0) and (10,0): the track must keep going around it.
    let k = Keepout::new(Vec::new(), vec![p(4.0, -1.0), p(6.0, -1.0), p(6.0, 1.0), p(4.0, 1.0)]);
    ed.execute(Command::Insert { objects: vec![Object::Keepout(k)] }).unwrap();
    let tracks = add_track(&mut ed, &[p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.5), p(8.0, 2.5), p(8.0, 0.0), p(10.0, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    assert_eq!(paths.len(), 1);
    assert_octilinear(&paths[0].path);
    ed.execute(Command::SetTrackPaths { paths }).unwrap();
    let report = drc::run(ed.project(), &conn(ed.project()));
    let keepout_errs: Vec<_> = report.iter().filter(|v| matches!(v.kind, ViolationKind::Keepout)).collect();
    assert!(keepout_errs.is_empty(), "must stay outside keepout: {keepout_errs:?}");
}

#[test]
fn schematic_wire_slanted_and_knot_become_orthogonal() {
    let mut ed = Editor::new(Project::new("T"));
    // Slanted single wire -> clean 90° L-bend.
    let w = add_wire(&mut ed, &[p(0.0, 0.0), p(10.16, 5.08)]);
    let paths = straighten_wires(ed.project(), &w);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].path.len(), 3);
    assert_orthogonal(&paths[0].path);
    ed.execute(Command::SetWirePaths { paths }).unwrap();
    // Already clean L-bend should not change on a second pass.
    let after_id = ObjectId::Wire(ed.project().schematic.wires.iter().next().unwrap().id);
    assert!(straighten_wires(ed.project(), &[after_id]).is_empty());

    // Self-crossing wire knot -> straight horizontal wire.
    let mut ed2 = Editor::new(Project::new("T"));
    let w2 = add_wire(
        &mut ed2,
        &[p(0.0, 0.0), p(10.16, 0.0), p(10.16, 5.08), p(5.08, 5.08), p(5.08, -5.08), p(15.24, -5.08), p(15.24, 0.0)],
    );
    let paths = straighten_wires(ed2.project(), &[w2[2]]);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].path, vec![p(0.0, 0.0), p(15.24, 0.0)]);
    ed2.execute(Command::SetWirePaths { paths }).unwrap();
    assert_eq!(ed2.project().schematic.wires.len(), 1);
}

#[test]
fn schematic_wire_preserves_labels_and_avoids_other_net_short() {
    let mut ed = Editor::new(Project::new("T"));
    // Place a label on the corner of a 2-segment wire: the chain must stop at the label,
    // never moving the wire away from it!
    let w = add_wire(&mut ed, &[p(0.0, 0.0), p(5.08, 0.0), p(5.08, 5.08), p(10.16, 5.08)]);
    ed.execute(Command::AddLabel {
        sheet: None,
        pos: p(5.08, 0.0),
        name: "SIG".into(),
        kind: LabelKind::Local,
        shape: LabelShape::default(),
        style: None,
        rotation: Angle::ZERO,
    })
    .unwrap();
    let paths = straighten_wires(ed.project(), &[w[0]]);
    // Segment w[0] stops at the label (5.08, 0), already straight!
    assert!(paths.is_empty(), "label anchor must stop the chain: {paths:?}");

    // Another unrelated wire's end sits at (10.16, 0): straightening a slanted wire
    // (0, 0) -> (10.16, 5.08) must NOT pick the L-bend through (10.16, 0), it must pick
    // the safe L-bend through (0, 5.08) so it doesn't short!
    let mut ed2 = Editor::new(Project::new("T"));
    add_wire(&mut ed2, &[p(10.16, 0.0), p(20.32, 0.0)]);
    let slanted = add_wire(&mut ed2, &[p(0.0, 0.0), p(10.16, 5.08)]);
    let paths = straighten_wires(ed2.project(), &slanted);
    assert_eq!(paths.len(), 1);
    assert_eq!(
        paths[0].path,
        vec![p(0.0, 0.0), p(0.0, 5.08), p(10.16, 5.08)],
        "must avoid shorting onto the other wire's endpoint at (10.16, 0)"
    );
}

#[test]
fn schematic_wire_avoids_symbol_body() {
    let mut ed = Editor::new(Project::new("T"));
    ed.execute(Command::import_parts(&model::builtin::builtin_library(), &[model::builtin::PART_RESISTOR]).unwrap())
        .unwrap();
    ed.execute(Command::PlacePart {
        sheet: None,
        part: model::builtin::PART_RESISTOR,
        variant: None,
        pos: p(10.16, 0.0),
        rotation: Angle::ZERO,
        mirror: false,
        refdes: None,
        value: None,
    })
    .unwrap();

    // Diagonal wire from (0, 0) to (10.16, 5.08): L-bend via (10.16, 0) goes straight through
    // the resistor body, so straightening should pick the upper L-bend via (0, 5.08).
    let w = add_wire(&mut ed, &[p(0.0, 0.0), p(10.16, 5.08)]);
    let paths = straighten_wires(ed.project(), &w);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].path, vec![p(0.0, 0.0), p(0.0, 5.08), p(10.16, 5.08)]);
}

#[test]
fn track_never_crosses_non_plated_hole_or_same_net_via() {
    let mut ed = Editor::new(Project::new("T"));
    // Place a non-plated M3 mounting hole ("Plain hole" variant) at (5, 0) with Ø3.2 mm drill.
    let lib = model::builtin::builtin_library();
    let mh = lib.parts.get(model::builtin::PART_MOUNTING_HOLE).unwrap();
    let plain_variant = mh.variants.iter().find(|v| v.name == "Plain hole").unwrap().id;
    ed.execute(Command::import_parts(&lib, &[model::builtin::PART_MOUNTING_HOLE]).unwrap()).unwrap();
    ed.execute(Command::PlaceBoardPart {
        part: model::builtin::PART_MOUNTING_HOLE,
        variant: Some(plain_variant),
        pos: p(5.0, 0.0),
        rotation: Angle::ZERO,
        side: Side::Top,
        refdes: None,
        value: None,
    })
    .unwrap();

    // Track routed neatly around the mounting hole (above y = 2.5 mm): straightening may
    // chamfer the 90° corners to 45° where clear, but MUST stay outside the hole + clearance.
    let tracks = add_track(&mut ed, &[p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.5), p(8.0, 2.5), p(8.0, 0.0), p(10.0, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    if !paths.is_empty() {
        let hole_center = p(5.0, 0.0);
        let min_r = (mm(1.6) + W / 2 + ed.project().board.rules.clearance) as f64;
        for w in paths[0].path.windows(2) {
            let d = editor_core::copper::point_seg_dist(hole_center, w[0], w[1]);
            assert!(
                d >= min_r - 1.0,
                "track crossed non-plated mounting hole: dist={d}, min={min_r}, path={:?}",
                paths[0].path
            );
        }
    }

    // Same-net via sitting between two endpoints of a chain: must not be crossed either.
    let mut ed2 = Editor::new(Project::new("T"));
    // Put all copper on one net by connecting a single pad + via at (5, 0) via an upper bridge.
    ed2.execute(Command::AddVia { pos: p(0.0, 0.0), diameter: Some(mm(0.8)), drill: Some(mm(0.4)), span: None })
        .unwrap();
    ed2.execute(Command::AddVia { pos: p(5.0, 0.0), diameter: Some(mm(0.8)), drill: Some(mm(0.4)), span: None })
        .unwrap();
    ed2.execute(Command::AddVia { pos: p(10.0, 0.0), diameter: Some(mm(0.8)), drill: Some(mm(0.4)), span: None })
        .unwrap();
    // Connect the middle via to the same island via a separate track below, while our chain
    // goes around it above.
    add_track(&mut ed2, &[p(0.0, 0.0), p(0.0, -3.0), p(5.0, -3.0), p(5.0, 0.0)]);
    let chain = add_track(&mut ed2, &[p(0.0, 0.0), p(2.0, 0.0), p(2.0, 2.0), p(8.0, 2.0), p(8.0, 0.0), p(10.0, 0.0)]);
    let copper2 = conn(ed2.project());
    let paths2 = straighten_tracks(ed2.project(), &copper2, &[chain[2]]);
    if !paths2.is_empty() {
        let mid_via = p(5.0, 0.0);
        let min_r = (mm(0.4) + W / 2 + ed2.project().board.rules.clearance) as f64;
        for w in paths2[0].path.windows(2) {
            let d = editor_core::copper::point_seg_dist(mid_via, w[0], w[1]);
            assert!(
                d >= min_r - 1.0,
                "track crossed same-island via: dist={d}, min={min_r}, path={:?}",
                paths2[0].path
            );
        }
    }
}

#[test]
fn track_dangling_branch_stub_is_trimmed_but_pad_stub_is_kept() {
    let mut ed = Editor::new(Project::new("T"));
    // Main track with a 45° turn: (0, 5) -> (5, 5) -> (10, 0) -> (10, -5),
    // plus a dead-end horizontal stub sticking right from the T-junction at (5, 5) -> (9.5, 5).
    add_track(&mut ed, &[p(0.0, 5.0), p(5.0, 5.0), p(10.0, 0.0), p(10.0, -5.0)]);
    let stub = add_track(&mut ed, &[p(5.0, 5.0), p(9.5, 5.0)]);
    let copper = conn(ed.project());
    let plan = plan_tracks(ed.project(), &copper, &[stub[0]]);
    assert!(plan.paths.is_empty());
    assert_eq!(plan.remove, vec![ObjectId::Track(stub[0])]);

    // A half-routed track leaving a via into open space (no track branch) must NOT be deleted.
    let mut ed2 = Editor::new(Project::new("T"));
    ed2.execute(Command::AddVia { pos: p(0.0, 0.0), diameter: None, drill: None, span: None }).unwrap();
    let half = add_track(&mut ed2, &[p(0.0, 0.0), p(5.0, 0.0)]);
    let copper2 = conn(ed2.project());
    let plan2 = plan_tracks(ed2.project(), &copper2, &[half[0]]);
    assert!(plan2.remove.is_empty(), "via-attached open track must not be deleted");
}

#[test]
fn track_parallel_bus_corner_keeps_exact_straight_spacing_in_45_section() {
    let mut ed = Editor::new(Project::new("T"));
    // Inner track already mitered at 45° with 1.0 mm spacing from the outer 90° track:
    // horizontal y = 9.0, 45° bevel (5.0, 9.0) -> (9.0, 5.0), vertical x = 9.0.
    add_track(&mut ed, &[p(0.0, 9.0), p(5.0, 9.0), p(9.0, 5.0), p(9.0, 0.0)]);
    // Outer track with a 90° corner at (10.0, 10.0) (1.0 mm straight spacing on both legs).
    let outer = add_track(&mut ed, &[p(0.0, 10.0), p(10.0, 10.0), p(10.0, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[outer[0]]);
    assert_eq!(paths.len(), 1);
    let path = &paths[0].path;
    assert_eq!(path.len(), 4, "expected mitered parallel corner: {path:?}");
    assert_octilinear(path);
    assert_no_acute_or_square(path);
    // Perpendicular centreline distance between the two 45° segments must equal 1.0 mm!
    let mid = Point::new((path[1].x + path[2].x) / 2, (path[1].y + path[2].y) / 2);
    let d45 = editor_core::copper::point_seg_dist(mid, p(5.0, 9.0), p(9.0, 5.0));
    assert!(
        (d45 - mm(1.0) as f64).abs() < 10.0,
        "45° spacing ({:.6} mm) should match 1.0 mm straight spacing: {path:?}",
        d45 * 1e-6
    );
}

#[test]
fn track_smd_pad_keeps_orthogonal_exit_before_45_bevel() {
    let mut ed = Editor::new(Project::new("T"));
    let lib = model::builtin::builtin_library();
    ed.execute(Command::import_parts(&lib, &[model::builtin::PART_RESISTOR]).unwrap()).unwrap();
    ed.execute(Command::PlacePart {
        sheet: None,
        part: model::builtin::PART_RESISTOR,
        variant: None,
        pos: p(0.0, 0.0),
        rotation: Angle::ZERO,
        mirror: false,
        refdes: None,
        value: None,
    })
    .unwrap();
    // Find Pad 1's world centre and top edge on the board.
    let fp_inst = ed.project().board.footprints.iter().next().unwrap().clone();
    let fp = editor_core::query::footprint_of_instance(ed.project(), &fp_inst).unwrap();
    let pad1 = fp.pads.iter().next().unwrap();
    let t = fp_inst.transform();
    let pad1_center = t.point(pad1.pos);
    let pad1_top = pad1_center.y + pad1.size.h / 2;

    // Route straight up out of Pad 1, then 90° right into open space (no obstacle nearby).
    let tracks = add_track(
        &mut ed,
        &[
            pad1_center,
            Point::new(pad1_center.x, pad1_center.y + mm(3.0)),
            Point::new(pad1_center.x + mm(6.0), pad1_center.y + mm(3.0)),
        ],
    );
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    assert_eq!(paths.len(), 1);
    let path = &paths[0].path;
    assert_octilinear(path);
    assert_no_acute_or_square(path);
    // Must leave Pad 1 strictly vertically past its top edge before turning 45°.
    assert_eq!(path[0], pad1_center);
    assert_eq!(path[1].x, pad1_center.x, "must exit SMD pad vertically, not at 45°: {path:?}");
    assert!(path[1].y >= pad1_top, "vertical exit must clear SMD pad top edge: {path:?}");
}

#[test]
fn track_smd_to_smd_zbend_short_breakout_and_daisy_chained_via_all_straighten() {
    let mut ed = Editor::new(Project::new("T"));
    let lib = model::builtin::builtin_library();
    ed.execute(Command::import_parts(&lib, &[model::builtin::PART_RESISTOR]).unwrap()).unwrap();
    let place_r = |ed: &mut Editor, pos: Point| {
        let cs = ed
            .execute(Command::PlacePart {
                sheet: None,
                part: model::builtin::PART_RESISTOR,
                variant: None,
                pos,
                rotation: Angle::ZERO,
                mirror: false,
                refdes: None,
                value: None,
            })
            .unwrap();
        let fid = cs.ids().find_map(|id| if let ObjectId::Footprint(f) = id { Some(f) } else { None }).unwrap();
        ed.execute(Command::Move { ids: vec![ObjectId::Footprint(fid)], delta: pos, keep_connected: false }).unwrap();
        let f = ed.project().board.footprints.get(fid).unwrap();
        let fp = editor_core::query::footprint_of_instance(ed.project(), f).unwrap();
        let t = f.transform();
        let pad = fp.pads.iter().next().unwrap();
        (t.point(pad.pos), pad.size.h / 2)
    };
    let (pa, half_y) = place_r(&mut ed, p(0.0, 0.0));
    let (pb, _) = place_r(&mut ed, p(3.0, 6.0));
    // 1. Z-bend between two SMD pads must simplify to orthogonal exit -> 45° -> orthogonal entry.
    let mid_y = (pa.y + pb.y) / 2;
    let zbend = add_track(&mut ed, &[pa, Point::new(pa.x, mid_y), Point::new(pb.x, mid_y), pb]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[zbend[0]]);
    assert_eq!(paths.len(), 1, "SMD-to-SMD Z-bend must straighten");
    let zp = &paths[0].path;
    assert_octilinear(zp);
    assert_no_acute_or_square(zp);
    assert_eq!(zp[1].x, pa.x, "must keep orthogonal exit from Pad A: {zp:?}");
    let prev_b = zp[zp.len() - 2];
    assert!(prev_b.x == pb.x || prev_b.y == pb.y, "must keep orthogonal entry into Pad B: {zp:?}");

    // 2. Short 90° corner sitting right at the SMD pad edge must still chamfer (not freeze at 90°).
    let mut ed2 = Editor::new(Project::new("T"));
    ed2.execute(Command::import_parts(&lib, &[model::builtin::PART_RESISTOR]).unwrap()).unwrap();
    let (p2, hy2) = place_r(&mut ed2, p(0.0, 0.0));
    let short_corner = Point::new(p2.x, p2.y + hy2 + 10_000);
    let tr = add_track(&mut ed2, &[p2, short_corner, Point::new(p2.x - mm(3.0), short_corner.y)]);
    let copper2 = conn(ed2.project());
    let paths2 = straighten_tracks(ed2.project(), &copper2, &[tr[0]]);
    assert_eq!(paths2.len(), 1, "short corner at SMD pad edge must still chamfer");
    assert_no_acute_or_square(&paths2[0].path);

    // 3. Daisy-chained via (Track 1 arriving from left, Track 2 leaving up -> left) must straighten!
    let mut ed3 = Editor::new(Project::new("T"));
    ed3.execute(Command::AddVia { pos: p(0.0, 0.0), diameter: None, drill: None, span: None }).unwrap();
    add_track(&mut ed3, &[p(-5.0, 0.0), p(0.0, 0.0)]);
    let branch = add_track(&mut ed3, &[p(0.0, 0.0), p(0.0, 3.0), p(-4.0, 3.0)]);
    let copper3 = conn(ed3.project());
    let paths3 = straighten_tracks(ed3.project(), &copper3, &[branch[0]]);
    assert_eq!(paths3.len(), 1, "daisy-chained track out of a via must straighten");
    assert_octilinear(&paths3[0].path);
    assert_no_acute_or_square(&paths3[0].path);
    let _ = half_y;
}

#[test]
fn track_redundant_bypass_loop_is_removed_while_shorter_path_stays() {
    let mut ed = Editor::new(Project::new("T"));
    for pt in [p(0.0, 5.0), p(5.0, 0.0)] {
        ed.execute(Command::AddVia { pos: pt, diameter: None, drill: None, span: None }).unwrap();
    }
    // Old 90° corner (0,5) -> (5,5) -> (5,0), plus a shorter 45° shortcut (1,5) -> (5,1).
    add_track(&mut ed, &[p(0.0, 5.0), p(5.0, 5.0), p(5.0, 0.0)]);
    let shortcut = add_track(&mut ed, &[p(1.0, 5.0), p(5.0, 1.0)]);
    // Find one of the corner segments (1,5) -> (5,5).
    let corner_seg = ed
        .project()
        .board
        .tracks
        .iter()
        .find(|t| (t.a == p(1.0, 5.0) && t.b == p(5.0, 5.0)) || (t.b == p(1.0, 5.0) && t.a == p(5.0, 5.0)))
        .unwrap()
        .id;

    let copper = conn(ed.project());
    // Double-clicking the redundant old 90° corner removes both of its segments!
    let plan = plan_tracks(ed.project(), &copper, &[corner_seg]);
    assert_eq!(plan.remove.len(), 2, "old 90° loop corner should be removed: {plan:?}");
    // Double-clicking the shorter 45° shortcut must NOT remove it!
    let plan_short = plan_tracks(ed.project(), &copper, &[shortcut[0]]);
    assert!(plan_short.remove.is_empty(), "shorter bypass path must stay: {plan_short:?}");
    // Selecting BOTH sides of the loop removes only the redundant corner, never disconnecting.
    let plan_both = plan_tracks(ed.project(), &copper, &[corner_seg, shortcut[0]]);
    assert_eq!(plan_both.remove.len(), 2);
    assert!(!plan_both.remove.contains(&ObjectId::Track(shortcut[0])));
}

#[test]
fn track_off_center_pad_endpoint_snaps_to_pad_center() {
    let mut ed = Editor::new(Project::new("T"));
    ed.execute(Command::AddVia { pos: p(5.0, 0.0), diameter: Some(mm(1.6)), drill: Some(mm(0.8)), span: None })
        .unwrap();
    // Track enters the via slightly off-centre at (4.7, 0.0), going up then left.
    let tracks = add_track(&mut ed, &[p(0.0, 4.0), p(4.7, 4.0), p(4.7, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[1]]);
    assert_eq!(paths.len(), 1);
    let path = &paths[0].path;
    assert_eq!(*path.last().unwrap(), p(5.0, 0.0), "off-centre pad/via end should snap to centre: {path:?}");
    assert_octilinear(path);
    assert_no_acute_or_square(path);
}

#[test]
fn track_multi_select_bus_straightens_concentrically_regardless_of_order() {
    let mut ed = Editor::new(Project::new("T"));
    // Mounting hole inside the corner at (4.0, 4.0), Ø3.2 mm.
    let lib = model::builtin::builtin_library();
    let mh = lib.parts.get(model::builtin::PART_MOUNTING_HOLE).unwrap();
    let plain_variant = mh.variants.iter().find(|v| v.name == "Plain hole").unwrap().id;
    ed.execute(Command::import_parts(&lib, &[model::builtin::PART_MOUNTING_HOLE]).unwrap()).unwrap();
    ed.execute(Command::PlaceBoardPart {
        part: model::builtin::PART_MOUNTING_HOLE,
        variant: Some(plain_variant),
        pos: p(4.0, 4.0),
        rotation: Angle::ZERO,
        side: Side::Top,
        refdes: None,
        value: None,
    })
    .unwrap();
    // Three parallel 90° bus tracks spaced 1.0 mm apart around the hole.
    let inner = add_track(&mut ed, &[p(0.0, 9.0), p(9.0, 9.0), p(9.0, 0.0)]);
    let middle = add_track(&mut ed, &[p(0.0, 10.0), p(10.0, 10.0), p(10.0, 0.0)]);
    let outer = add_track(&mut ed, &[p(0.0, 11.0), p(11.0, 11.0), p(11.0, 0.0)]);

    // Pass them in REVERSE (outer-first) order!
    let copper = conn(ed.project());
    let plan = plan_tracks(ed.project(), &copper, &[outer[0], middle[0], inner[0]]);
    assert_eq!(plan.paths.len(), 3, "all three bus tracks should straighten in one batch");
    let path_of = |tid: Id| plan.paths.iter().find(|tp| tp.tracks.contains(&tid)).unwrap().path.clone();
    let pi = path_of(inner[0]);
    let pm = path_of(middle[0]);
    let po = path_of(outer[0]);
    assert_eq!(pi.len(), 4);
    assert_eq!(pm.len(), 4);
    assert_eq!(po.len(), 4);
    // Middle and outer 45° segments must keep 1.0 mm spacing from their inner neighbour!
    let mid_m = Point::new((pm[1].x + pm[2].x) / 2, (pm[1].y + pm[2].y) / 2);
    let d_im = editor_core::copper::point_seg_dist(mid_m, pi[1], pi[2]);
    assert!((d_im - mm(1.0) as f64).abs() < 2000.0, "inner-middle 45° gap {:.4} mm != 1.0 mm", d_im * 1e-6);
    let mid_o = Point::new((po[1].x + po[2].x) / 2, (po[1].y + po[2].y) / 2);
    let d_mo = editor_core::copper::point_seg_dist(mid_o, pm[1], pm[2]);
    assert!((d_mo - mm(1.0) as f64).abs() < 2000.0, "middle-outer 45° gap {:.4} mm != 1.0 mm", d_mo * 1e-6);
}

#[test]
fn track_knot_wrapped_around_obstacle_unwinds_via_walkaround() {
    let mut ed = Editor::new(Project::new("T"));
    // Obstacle right on the direct line between (0, 0) and (10, 0).
    ed.execute(Command::AddVia { pos: p(5.0, 0.0), diameter: Some(mm(1.2)), drill: Some(mm(0.6)), span: None })
        .unwrap();
    // Self-crossing knot wrapped around the obstacle.
    let tracks = add_track(&mut ed, &[p(0.0, 0.0), p(7.0, 3.0), p(3.0, 3.0), p(3.0, -3.0), p(7.0, -3.0), p(10.0, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    assert_eq!(paths.len(), 1, "knot around obstacle should unwind via walkaround");
    let path = &paths[0].path;
    assert_octilinear(path);
    assert_no_acute_or_square(path);
    ed.execute(Command::SetTrackPaths { paths }).unwrap();
    let report = drc::run(ed.project(), &conn(ed.project()));
    let errs: Vec<_> =
        report.iter().filter(|v| matches!(v.kind, ViolationKind::Short | ViolationKind::Clearance)).collect();
    assert!(errs.is_empty(), "unwound path must be DRC clean: {errs:?}");
}

#[test]
fn schematic_wire_exits_pins_axially_snaps_grid_and_removes_redundant_loop() {
    let mut ed = Editor::new(Project::new("T"));
    let lib = model::builtin::builtin_library();
    ed.execute(Command::import_parts(&lib, &[model::builtin::PART_RESISTOR]).unwrap()).unwrap();
    let cs1 = ed
        .execute(Command::PlacePart {
            sheet: None,
            part: model::builtin::PART_RESISTOR,
            variant: None,
            pos: p(0.0, 0.0),
            rotation: Angle::ZERO,
            mirror: false,
            refdes: None,
            value: None,
        })
        .unwrap();
    let cs2 = ed
        .execute(Command::PlacePart {
            sheet: None,
            part: model::builtin::PART_RESISTOR,
            variant: None,
            pos: p(0.0, 10.16),
            rotation: Angle::ZERO,
            mirror: false,
            refdes: None,
            value: None,
        })
        .unwrap();
    let s1 = cs1.ids().find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None }).unwrap();
    let s2 = cs2.ids().find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None }).unwrap();
    // Pick the right-pointing pin of both resistors (both at x = +3.81 mm or similar, pointing +x).
    let right_pin = |sym: Id| {
        editor_core::query::pin_positions(ed.project(), sym).into_iter().max_by_key(|(_, _, pt)| pt.x).unwrap().2
    };
    let pa = right_pin(s1);
    let pb = right_pin(s2);
    // Connect them with a messy diagonal wire via an off-grid intermediate point.
    let w = add_wire(&mut ed, &[pa, p(10.0, 3.0), pb]);
    let paths = straighten_wires(ed.project(), &[w[0]]);
    assert_eq!(paths.len(), 1);
    let path = &paths[0].path;
    assert_orthogonal(path);
    // Should exit both right-pointing pins horizontally to the right (axial stub!), not vertically!
    assert!(path[1].x > pa.x && path[1].y == pa.y, "must exit right-pointing pin axially: {path:?}");
    // All inner corners must sit on the 1.27 mm schematic grid.
    for &c in &path[1..path.len() - 1] {
        assert_eq!(c.x % 1_270_000, 0, "inner corner x off 1.27 mm grid: {path:?}");
        assert_eq!(c.y % 1_270_000, 0, "inner corner y off 1.27 mm grid: {path:?}");
    }

    // Redundant wire bypass loop: direct wire (0,0)-(10.16,0) plus a longer U-detour above
    // the middle span (2.54,0)-(7.62,0).
    let mut ed2 = Editor::new(Project::new("T"));
    add_wire(&mut ed2, &[p(0.0, 0.0), p(10.16, 0.0)]);
    let detour = add_wire(&mut ed2, &[p(2.54, 0.0), p(2.54, 5.08), p(7.62, 5.08), p(7.62, 0.0)]);
    let mid_id = ed2
        .project()
        .schematic
        .wires
        .iter()
        .find(|w| (w.a == p(2.54, 0.0) && w.b == p(7.62, 0.0)) || (w.a == p(7.62, 0.0) && w.b == p(2.54, 0.0)))
        .map(|w| ObjectId::Wire(w.id))
        .unwrap();
    let plan = plan_wires(ed2.project(), &[detour[1]]);
    assert_eq!(plan.remove.len(), 3, "redundant wire detour should be removed: {plan:?}");
    let plan_direct = plan_wires(ed2.project(), &[mid_id]);
    assert!(plan_direct.remove.is_empty(), "shorter direct wire must stay: {plan_direct:?}");
}

#[test]
fn track_t_junction_never_creates_acute_acid_trap_fork() {
    let mut ed = Editor::new(Project::new("T"));
    // Reproduces DRV_Q1: T-junction at J = (4, 3) connecting three anchored endpoints:
    // - left branch from Pad/Via 1 at (0, 0) -> (0, 3) -> J (4, 3)
    // - right branch from J (4, 3) -> (10, 3)
    // - bottom branch from J (4, 3) -> (4, 2) -> (5, 2) -> (5, 0)
    for pt in [p(0.0, 0.0), p(10.0, 3.0), p(5.0, 0.0)] {
        ed.execute(Command::AddVia { pos: pt, diameter: None, drill: None, span: None }).unwrap();
    }
    let left = add_track(&mut ed, &[p(0.0, 0.0), p(0.0, 3.0), p(4.0, 3.0)]);
    add_track(&mut ed, &[p(4.0, 3.0), p(10.0, 3.0)]);
    let bottom = add_track(&mut ed, &[p(4.0, 3.0), p(4.0, 2.0), p(5.0, 2.0), p(5.0, 0.0)]);

    // Straightening the left branch may bevel (0,3), but MUST arrive horizontally into J
    // (never at 45° SW which would form an acute 45° fork with the downward branch at J).
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[left[0]]);
    assert_eq!(paths.len(), 1);
    let lp = &paths[0].path;
    assert_eq!(*lp.last().unwrap(), p(4.0, 3.0));
    let arriving = lp[lp.len() - 2] - p(4.0, 3.0);
    assert_eq!(arriving.y, 0, "left branch must enter T-junction horizontally, not acutely: {lp:?}");
    assert!(arriving.x < 0, "left branch must approach J from the left: {lp:?}");

    // Straightening the bottom branch MUST leave J vertically down (never at 45° SE which
    // would form an acute 45° fork with the rightward branch at J).
    let paths_b = straighten_tracks(ed.project(), &copper, &[bottom[0]]);
    if !paths_b.is_empty() {
        let bp = &paths_b[0].path;
        assert_eq!(bp[0], p(4.0, 3.0));
        let leaving = bp[1] - bp[0];
        assert_eq!(leaving.x, 0, "bottom branch must leave T-junction vertically, not acutely: {bp:?}");
        assert!(leaving.y < 0, "bottom branch must go down from J: {bp:?}");
    }
}

#[test]
fn track_shortcut_keeps_comfort_margin_from_pads_and_prefers_wider_side() {
    let mut ed = Editor::new(Project::new("T"));
    // Reproduces the +12V thick trace passing above Pad 2 into Pad 1:
    // Pad 2 (obstacle) at (1.5, 0.0), diameter 1.6 mm.
    ed.execute(Command::AddVia { pos: p(1.5, 0.0), diameter: Some(mm(1.6)), drill: Some(mm(0.8)), span: None })
        .unwrap();
    // Thick 0.8 mm trace coming from (0, 4.5) -> (2.0, 2.5) -> (5.0, 2.5) -> (5.0, 0.0):
    // Direct 45°+horizontal shortcut (0,4.5)->(4.5,0)->(5,0) would pass ~0.35 mm from Pad 2
    // (above DRC clearance 0.2 mm, but below the 3× comfort margin). It must NOT squeeze
    // down past Pad 2 — it must take the upper side or keep the upper run with a clean 45° bevel.
    let cs = ed
        .execute(Command::AddTrack {
            layer: L,
            points: vec![p(0.0, 4.5), p(2.0, 2.5), p(5.0, 2.5), p(5.0, 0.0)],
            width: Some(mm(0.8)),
            mids: Vec::new(),
        })
        .unwrap();
    let tid = cs.ids().find_map(|id| if let ObjectId::Track(t) = id { Some(t) } else { None }).unwrap();
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tid]);
    assert_eq!(paths.len(), 1);
    let path = &paths[0].path;
    assert_octilinear(path);
    assert_no_acute_or_square(path);
    // Minimum copper-to-copper gap to Pad 2 (radius 0.8 mm + trace half 0.4 mm = 1.2 mm)
    // must stay well above 0.6 mm (3× clearance)!
    let pad2 = p(1.5, 0.0);
    let min_gap = path
        .windows(2)
        .map(|w| editor_core::copper::point_seg_dist(pad2, w[0], w[1]) - mm(1.2) as f64)
        .fold(f64::INFINITY, f64::min);
    assert!(
        min_gap >= mm(0.6) as f64 - 100.0,
        "shortcut squeezed too close to Pad 2: gap={:.3} mm, path={path:?}",
        min_gap * 1e-6
    );
}

#[test]
fn track_already_beveled_outer_track_aligns_to_inner_parallel_track() {
    let mut ed = Editor::new(Project::new("T"));
    // Inner track already mitered at 45°: (0,9) -> (5,9) -> (9,5) -> (9,0).
    add_track(&mut ed, &[p(0.0, 9.0), p(5.0, 9.0), p(9.0, 5.0), p(9.0, 0.0)]);
    // Outer track already has a too-small 45° bevel at k = 2.5 mm (wide gap in 45° corner).
    let outer = add_track(&mut ed, &[p(0.0, 10.0), p(7.5, 10.0), p(10.0, 7.5), p(10.0, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[outer[1]]);
    assert_eq!(paths.len(), 1, "already-beveled outer track should pull in to match straight spacing");
    let path = &paths[0].path;
    assert_eq!(path.len(), 4);
    let mid = Point::new((path[1].x + path[2].x) / 2, (path[1].y + path[2].y) / 2);
    let d45 = editor_core::copper::point_seg_dist(mid, p(5.0, 9.0), p(9.0, 5.0));
    assert!((d45 - mm(1.0) as f64).abs() < 10.0, "expected 1.0 mm spacing, got {:.6} mm", d45 * 1e-6);

    // Second straighten must be a no-op.
    ed.execute(Command::SetTrackPaths { paths }).unwrap();
    let copper2 = conn(ed.project());
    let any_outer = ed.project().board.tracks.iter().find(|t| t.a == p(0.0, 10.0) || t.b == p(0.0, 10.0)).unwrap().id;
    assert!(straighten_tracks(ed.project(), &copper2, &[any_outer]).is_empty());
}

#[test]
fn track_corner_chamfers_even_when_far_straight_leg_is_tight() {
    let mut ed = Editor::new(Project::new("T"));
    // Unrelated via violating clearance far down the horizontal leg at (1.0, 10.2).
    ed.execute(Command::AddVia { pos: p(1.0, 10.2), diameter: Some(mm(0.8)), drill: Some(mm(0.4)), span: None })
        .unwrap();
    // Obstacle inside the corner at (94, 94) so corner chamfers midway.
    let k = Keepout::new(Vec::new(), vec![p(0.0, 0.0), p(94.0, 0.0), p(94.0, 94.0), p(0.0, 94.0)]);
    ed.execute(Command::Insert { objects: vec![Object::Keepout(k)] }).unwrap();
    let tracks = add_track(&mut ed, &[p(0.0, 100.0), p(100.0, 100.0), p(100.0, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    assert_eq!(paths.len(), 1, "tight spot far down a straight leg must not block chamfering the corner");
    assert_eq!(paths[0].path.len(), 4);
}

#[test]
fn track_long_square_corner_chamfers_midway_to_first_obstacle() {
    let mut ed = Editor::new(Project::new("T"));
    // Outer 100mm × 100mm 90° corner at (100, 100) with a keepout filling the interior up
    // to (94, 94) (first obstacle ~6 mm from the corner along the 45° bisector).
    let k = Keepout::new(Vec::new(), vec![p(0.0, 0.0), p(94.0, 0.0), p(94.0, 94.0), p(0.0, 94.0)]);
    ed.execute(Command::Insert { objects: vec![Object::Keepout(k)] }).unwrap();
    let tracks = add_track(&mut ed, &[p(0.0, 100.0), p(100.0, 100.0), p(100.0, 0.0)]);
    let copper = conn(ed.project());
    let paths = straighten_tracks(ed.project(), &copper, &[tracks[0]]);
    assert_eq!(paths.len(), 1, "should chamfer around obstacle");
    let path = &paths[0].path;
    assert_eq!(path.len(), 4, "expected chamfered 3-segment corner: {path:?}");
    assert_octilinear(path);
    assert_no_acute_or_square(path);
    // The 45° bevel should sit roughly halfway between the 90° corner (100, 100) and the
    // keepout corner (94, 94) — leaving generous breathing room instead of hugging (94, 94).
    let chamfer_leg = (mm(100.0) - path[1].x) as f64 / 1e6;
    assert!(
        chamfer_leg > 4.0 && chamfer_leg < 8.0,
        "expected midpoint chamfer (~5.8 mm), got {chamfer_leg} mm: {path:?}"
    );

    // Applying it and straightening a second time must be stable (no creeping closer).
    ed.execute(Command::SetTrackPaths { paths }).unwrap();
    let any_id = ed.project().board.tracks.iter().next().unwrap().id;
    let copper2 = conn(ed.project());
    assert!(straighten_tracks(ed.project(), &copper2, &[any_id]).is_empty(), "second straighten must be a no-op");
}

#[test]
fn schematic_dangling_branch_stub_is_trimmed_unless_labeled() {
    let mut ed = Editor::new(Project::new("T"));
    add_wire(&mut ed, &[p(0.0, 0.0), p(10.16, 0.0)]);
    let stub = add_wire(&mut ed, &[p(5.08, 0.0), p(5.08, 5.08)]);
    let plan = plan_wires(ed.project(), &[stub[0]]);
    assert_eq!(plan.remove, vec![stub[0]]);

    // Put a label on the tip: now it's an intentional labeled stub and must NOT be deleted!
    ed.execute(Command::AddLabel {
        sheet: None,
        pos: p(5.08, 5.08),
        name: "TEST".into(),
        kind: LabelKind::Local,
        shape: LabelShape::default(),
        style: None,
        rotation: Angle::ZERO,
    })
    .unwrap();
    let plan2 = plan_wires(ed.project(), &[stub[0]]);
    assert!(plan2.remove.is_empty(), "labeled wire stub must not be deleted");
}

#[test]
fn set_wire_paths_undoes_cleanly() {
    let mut ed = Editor::new(Project::new("T"));
    let w = add_wire(&mut ed, &[p(0.0, 0.0), p(5.08, 2.54)]);
    let before = ed.project().clone();
    let paths = straighten_wires(ed.project(), &w);
    assert_eq!(paths.len(), 1);
    ed.execute(Command::SetWirePaths { paths }).unwrap();
    assert_eq!(ed.project().schematic.wires.len(), 2);
    ed.undo().unwrap();
    assert_eq!(ed.project().schematic.wires.len(), before.schematic.wires.len());
    let restored = ed.project().schematic.wires.iter().next().unwrap();
    assert_eq!((restored.a, restored.b), (p(0.0, 0.0), p(5.08, 2.54)));
}

#[test]
fn options_disable_stub_loop_and_chamfer_individually() {
    // Board: dangling stub is kept when remove_stubs = false, deleted when true.
    let mut ed = Editor::new(Project::new("T"));
    add_track(&mut ed, &[p(0.0, 5.0), p(5.0, 5.0), p(10.0, 0.0)]);
    let stub = add_track(&mut ed, &[p(5.0, 5.0), p(9.0, 5.0)]);
    let copper = conn(ed.project());
    let keep_stubs = StraightenOptions { remove_stubs: false, ..StraightenOptions::ALL };
    assert!(plan_tracks_with(ed.project(), &copper, &stub, keep_stubs).remove.is_empty());
    assert_eq!(plan_tracks_with(ed.project(), &copper, &stub, StraightenOptions::ALL).remove.len(), 1);

    // Board: redundant parallel bypass loop is kept when remove_loops = false.
    let mut ed = Editor::new(Project::new("T"));
    add_track(&mut ed, &[p(0.0, 8.0), p(5.0, 8.0), p(8.0, 5.0), p(8.0, 0.0)]);
    let loop_t = add_track(&mut ed, &[p(5.0, 8.0), p(8.0, 8.0), p(8.0, 5.0)]);
    let copper = conn(ed.project());
    let keep_loops = StraightenOptions { remove_loops: false, ..StraightenOptions::ALL };
    assert!(plan_tracks_with(ed.project(), &copper, &loop_t, keep_loops).remove.is_empty());
    assert_eq!(plan_tracks_with(ed.project(), &copper, &loop_t, StraightenOptions::ALL).remove.len(), 2);

    // Board: chamfer_corners = false leaves a clean 90° corner unchamfered.
    let mut ed = Editor::new(Project::new("T"));
    let corner = add_track(&mut ed, &[p(0.0, 10.0), p(10.0, 10.0), p(10.0, 0.0)]);
    let copper = conn(ed.project());
    let no_chamfer = StraightenOptions { chamfer_corners: false, ..StraightenOptions::ALL };
    assert!(plan_tracks_with(ed.project(), &copper, &corner, no_chamfer).paths.is_empty());
    assert_eq!(plan_tracks_with(ed.project(), &copper, &corner, StraightenOptions::ALL).paths.len(), 1);

    // Schematic: dangling stub and redundant loop respect remove_stubs / remove_loops.
    let mut ed = Editor::new(Project::new("T"));
    add_wire(&mut ed, &[p(0.0, 0.0), p(10.16, 0.0)]);
    let wstub = add_wire(&mut ed, &[p(5.08, 0.0), p(5.08, 5.08)]);
    assert!(plan_wires_with(ed.project(), &[wstub[0]], keep_stubs).remove.is_empty());
    assert_eq!(plan_wires_with(ed.project(), &[wstub[0]], StraightenOptions::ALL).remove, vec![wstub[0]]);

    let mut ed = Editor::new(Project::new("T"));
    add_wire(&mut ed, &[p(0.0, 0.0), p(10.16, 0.0)]);
    let wloop = add_wire(&mut ed, &[p(2.54, 0.0), p(2.54, 2.54), p(7.62, 2.54), p(7.62, 0.0)]);
    assert!(plan_wires_with(ed.project(), &[wloop[0]], keep_loops).remove.is_empty());
    assert_eq!(plan_wires_with(ed.project(), &[wloop[0]], StraightenOptions::ALL).remove.len(), 3);
}

#[test]
fn zone_stub_reaching_into_same_net_zone_is_protected() {
    let mut ed = Editor::new(Project::new("T"));
    let lib = model::builtin::builtin_library();
    ed.execute(Command::import_parts(&lib, &[model::builtin::PART_RESISTOR]).unwrap()).unwrap();
    let cs = ed
        .execute(Command::PlacePart {
            sheet: None,
            part: model::builtin::PART_RESISTOR,
            variant: None,
            pos: p(0.0, 0.0),
            rotation: Angle::ZERO,
            mirror: false,
            refdes: None,
            value: None,
        })
        .unwrap();
    let sym = cs.ids().find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None }).unwrap();
    let fp_id = cs.ids().find_map(|id| if let ObjectId::Footprint(f) = id { Some(f) } else { None }).unwrap();
    // Tie pin 1 to GND in the schematic so pad 1 and its tracks belong to net "GND".
    let (_, _, pin1_pos) = editor_core::query::pin_positions(ed.project(), sym).into_iter().next().unwrap();
    ed.execute(Command::AddLabel {
        sheet: None,
        pos: pin1_pos,
        name: "GND".into(),
        kind: LabelKind::Power,
        shape: LabelShape::default(),
        style: None,
        rotation: Angle::ZERO,
    })
    .unwrap();
    let pad1 = {
        let f = ed.project().board.footprints.get(fp_id).unwrap();
        let fp = editor_core::query::footprint_of_instance(ed.project(), f).unwrap();
        f.transform().point(fp.pads.iter().next().unwrap().pos)
    };
    // Main GND track leaving pad 1 along x for 20 mm.
    add_track(&mut ed, &[pad1, pad1 + p(20.0, 0.0)]);
    // Same-net GND copper zone sitting at y in [pad1.y + 4 .. pad1.y + 12].
    let zone = Zone::new(
        LayerId::TOP_COPPER,
        "GND",
        vec![pad1 + p(5.0, 4.0), pad1 + p(15.0, 4.0), pad1 + p(15.0, 12.0), pad1 + p(5.0, 12.0)],
    );
    ed.execute(Command::Insert { objects: vec![Object::Zone(zone)] }).unwrap();

    // Stub 1 branches from (pad1.x + 10, pad1.y) OUTSIDE the zone and reaches INTO the GND zone.
    let zone_stub = add_track(&mut ed, &[pad1 + p(10.0, 0.0), pad1 + p(10.0, 7.0)]);
    // Stub 2 branches into open space (no zone there).
    let open_stub = add_track(&mut ed, &[pad1 + p(16.0, 0.0), pad1 + p(16.0, -5.0)]);

    let copper = conn(ed.project());
    let plan = plan_tracks(ed.project(), &copper, &[zone_stub[0], open_stub[0]]);
    assert!(
        !plan.remove.contains(&ObjectId::Track(zone_stub[0])),
        "stub reaching into a same-net copper zone must be kept: {plan:?}"
    );
    assert!(
        plan.remove.contains(&ObjectId::Track(open_stub[0])),
        "ordinary open-space stub must still be trimmed: {plan:?}"
    );
}

#[test]
fn overshoot_stub_and_forked_twig_peel_and_chamfer_exposed_corner_in_one_pass() {
    let mut ed = Editor::new(Project::new("T"));
    // 90° corner at (10, 10) with an overshoot stub (10,10)->(14,10) AND a sub-twig
    // (12,10)->(12,13) branching off the overshoot stub.
    let main_h = add_track(&mut ed, &[p(0.0, 10.0), p(10.0, 10.0)]);
    let main_v = add_track(&mut ed, &[p(10.0, 10.0), p(10.0, 0.0)]);
    let overshoot = add_track(&mut ed, &[p(10.0, 10.0), p(14.0, 10.0)]);
    let twig = add_track(&mut ed, &[p(12.0, 10.0), p(12.0, 13.0)]);
    let all: Vec<Id> = ed.project().board.tracks.ids().collect();

    let copper = conn(ed.project());
    let plan = plan_tracks(ed.project(), &copper, &all);
    // Both the twig AND the overshoot stub (now 2 split pieces + twig = 3 tracks) are removed.
    assert_eq!(plan.remove.len(), 3, "expected entire forked overshoot removed: {plan:?}");
    assert!(!plan.remove.contains(&ObjectId::Track(main_h[0])));
    assert!(!plan.remove.contains(&ObjectId::Track(main_v[0])));
    // And the newly exposed 90° corner (0,10)->(10,10)->(10,0) is immediately straightened
    // in the very same pass!
    assert_eq!(plan.paths.len(), 1, "exposed 90° corner should straighten in the same pass: {plan:?}");
    assert_eq!(plan.paths[0].tracks.len(), 2);
    assert_no_acute_or_square(&plan.paths[0].path);
    let _ = (overshoot, twig);
}
