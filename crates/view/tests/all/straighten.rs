//! View-level tests for the Straighten tool (single click, drag box, crossing box,
//! options, cancel) and Document::straighten / straighten_with.

use editor_core::Command;
use editor_core::straighten::StraightenOptions;
use model::*;
use view::pcb_tools::{PcbPlacer, PcbTool};
use view::sch_tools::{SchPlacer, SchTool};
use view::straighten_tool::StraightenTool;
use view::{Document, Interaction, PointerInput, ViewId};

fn p(x: f64, y: f64) -> Point {
    Point::mm(x, y)
}

fn ptr(at: Option<Point>, pressed: bool, down: bool, released: bool, alt: bool) -> PointerInput {
    PointerInput {
        world: at,
        screen: None,
        nm_per_point: 0.0,
        pressed,
        released,
        down,
        shift: false,
        command: false,
        alt,
        tolerance: mm(1.0),
        drag_threshold: mm(0.5),
    }
}

fn pointer_in(
    tool: &mut StraightenTool,
    doc: &mut Document,
    view: ViewId,
    input: &PointerInput,
    options: StraightenOptions,
) -> Result<Option<editor_core::StraightenOutcome>, String> {
    let (core, views) = doc.parts();
    tool.pointer(core, views, view, input, options)
}

fn confirm_in(
    tool: &mut StraightenTool,
    doc: &mut Document,
    view: ViewId,
    options: StraightenOptions,
) -> Result<Option<editor_core::StraightenOutcome>, String> {
    let (core, views) = doc.parts();
    tool.confirm(core, views, view, options)
}

fn tool_click(
    tool: &mut StraightenTool,
    doc: &mut Document,
    view: ViewId,
    at: Point,
    options: StraightenOptions,
) -> Option<editor_core::StraightenOutcome> {
    pointer_in(tool, doc, view, &ptr(Some(at), false, false, false, false), options).unwrap();
    pointer_in(tool, doc, view, &ptr(Some(at), true, true, false, false), options).unwrap();
    pointer_in(tool, doc, view, &ptr(Some(at), false, false, true, false), options).unwrap()
}

fn tool_box(
    tool: &mut StraightenTool,
    doc: &mut Document,
    view: ViewId,
    from: Point,
    to: Point,
    crossing: bool,
    options: StraightenOptions,
) -> Option<editor_core::StraightenOutcome> {
    pointer_in(tool, doc, view, &ptr(Some(from), false, false, false, crossing), options).unwrap();
    pointer_in(tool, doc, view, &ptr(Some(from), true, true, false, crossing), options).unwrap();
    pointer_in(tool, doc, view, &ptr(Some(to), false, true, false, crossing), options).unwrap();
    assert!(tool.box_rect().is_some(), "expected active drag box");
    let out = pointer_in(tool, doc, view, &ptr(Some(to), false, false, true, crossing), options).unwrap();
    assert!(tool.box_rect().is_none(), "drag box should close on release");
    if tool.review().is_some() {
        assert!(out.is_none(), "the box proposes first");
        return confirm_in(tool, doc, view, options).unwrap();
    }
    out
}

#[test]
fn document_straightens_tracks_and_wires_with_single_undo() {
    let mut doc = Document::new(Project::new("t"));
    let cs = doc.execute(Command::AddWire { sheet: None, points: vec![p(0.0, 0.0), p(10.16, 5.08)] }).unwrap();
    let w = cs.ids().next().unwrap();
    assert!(doc.straighten(&[w]).unwrap());
    assert_eq!(doc.project().schematic.wires.len(), 2);
    for seg in doc.project().schematic.wires.iter() {
        assert!(seg.a.x == seg.b.x || seg.a.y == seg.b.y, "expected orthogonal: {seg:?}");
    }
    // Second straighten is a no-op (no extra undo step).
    let any_w = ObjectId::Wire(doc.project().schematic.wires.iter().next().unwrap().id);
    assert!(!doc.straighten(&[any_w]).unwrap());
    doc.undo().unwrap();
    assert_eq!(doc.project().schematic.wires.len(), 1);

    // Board track: slanted middle + 90° corner -> clean octilinear IPC path in 1 undo step.
    let cs = doc
        .execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![p(0.0, 0.0), p(0.0, 3.0), p(5.0, 2.7), p(7.0, 0.7)],
            width: Some(250_000),
            mids: Vec::new(),
        })
        .unwrap();
    let t = cs.ids().find(|id| matches!(id, ObjectId::Track(_))).unwrap();
    assert!(doc.straighten(&[t]).unwrap());
    for seg in doc.project().board.tracks.iter() {
        let (dx, dy) = ((seg.b.x - seg.a.x).abs(), (seg.b.y - seg.a.y).abs());
        assert!(dx == 0 || dy == 0 || dx.abs_diff(dy) <= 2, "not octilinear: {seg:?}");
    }
    doc.undo().unwrap();
    assert_eq!(doc.project().board.tracks.len(), 3);
}

#[test]
fn straighten_tool_single_click_straightens_track_and_wire() {
    let mut doc = Document::new(Project::new("t"));
    let root = doc.root();
    doc.execute(Command::AddWire { sheet: None, points: vec![p(0.0, 0.0), p(10.16, 5.08)] }).unwrap();
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 0.0), p(5.0, 1.2)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();

    // Schematic: hovering highlights the wire; single click straightens it.
    let mut sch = SchPlacer::default();
    sch.set_tool(SchTool::Straighten);
    pointer_in(
        &mut sch.straighten,
        &mut doc,
        root,
        &ptr(Some(p(5.08, 2.54)), false, false, false, false),
        sch.settings.straighten,
    )
    .unwrap();
    assert!(sch.straighten.is_hovering());
    let out = tool_click(&mut sch.straighten, &mut doc, root, p(5.08, 2.54), sch.settings.straighten).unwrap();
    assert!(out.changed());
    assert_eq!(out.rerouted_wires, 1);
    assert_eq!(doc.project().schematic.wires.len(), 2);
    for w in doc.project().schematic.wires.iter() {
        assert!(w.a.x == w.b.x || w.a.y == w.b.y);
    }

    // Board: single click straightens the slanted track.
    let mut pcb = PcbPlacer::default();
    pcb.set_tool(PcbTool::Straighten);
    let opts = pcb.settings.straighten;
    let out = tool_click(pcb.straighten().unwrap(), &mut doc, ViewId::Board, p(2.5, 0.6), opts).unwrap();
    assert!(out.changed());
    assert_eq!(out.rerouted_tracks, 1);
    assert_eq!(doc.project().board.tracks.len(), 2);
    for t in doc.project().board.tracks.iter() {
        let (dx, dy) = ((t.b.x - t.a.x).abs(), (t.b.y - t.a.y).abs());
        assert!(dx == 0 || dy == 0 || dx.abs_diff(dy) <= 2, "not octilinear: {t:?}");
    }
}

#[test]
fn straighten_tool_drag_box_straightens_all_inside_and_supports_crossing_and_cancel() {
    let mut doc = Document::new(Project::new("t"));
    // Two 90° tracks inside [0..10, 0..10], plus one outside at [20..30, 0..10].
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 8.0), p(8.0, 8.0), p(8.0, 0.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 9.0), p(9.0, 9.0), p(9.0, 0.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(20.0, 8.0), p(28.0, 8.0), p(28.0, 0.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();

    let mut pcb = PcbPlacer::default();
    pcb.set_tool(PcbTool::Straighten);
    let opts = pcb.settings.straighten;

    // Drag a box then cancel with Esc: nothing changes, tool stays active.
    pointer_in(
        pcb.straighten().unwrap(),
        &mut doc,
        ViewId::Board,
        &ptr(Some(p(-1.0, -1.0)), true, true, false, false),
        opts,
    )
    .unwrap();
    pointer_in(
        pcb.straighten().unwrap(),
        &mut doc,
        ViewId::Board,
        &ptr(Some(p(11.0, 11.0)), false, true, false, false),
        opts,
    )
    .unwrap();
    assert!(pcb.in_progress());
    assert!(!pcb.escape(), "Esc while boxing cancels the box first");
    assert_eq!(pcb.tool(), PcbTool::Straighten);
    assert_eq!(doc.project().board.tracks.len(), 6);

    // Drag an enclosing box around the first two tracks: both chamfered in one undo step,
    // third track untouched.
    let out = tool_box(pcb.straighten().unwrap(), &mut doc, ViewId::Board, p(-1.0, -1.0), p(11.0, 11.0), false, opts)
        .unwrap();
    assert!(out.changed());
    assert_eq!(out.rerouted_tracks, 2);
    // 2 straightened tracks (1 diagonal seg each) + 1 untouched 90° track (2 segs) = 4 tracks.
    assert_eq!(doc.project().board.tracks.len(), 4);
    doc.undo().unwrap();
    assert_eq!(doc.project().board.tracks.len(), 6);

    // Crossing box (Alt) touching only the third track's corner straightens just that track.
    let out =
        tool_box(pcb.straighten().unwrap(), &mut doc, ViewId::Board, p(27.0, 7.0), p(29.0, 9.0), true, opts).unwrap();
    assert!(out.changed());
    assert_eq!(out.rerouted_tracks, 1);
    assert_eq!(doc.project().board.tracks.len(), 5);
}

#[test]
fn straighten_tool_respects_options_for_stubs_loops_and_chamfers() {
    let mut doc = Document::new(Project::new("t"));
    // Main track + dangling stub + 90° corner.
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 5.0), p(5.0, 5.0), p(5.0, 0.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(5.0, 5.0), p(9.0, 5.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    let mut tool = StraightenTool::default();

    // Clicking the stub with remove_stubs = false keeps it intact.
    let opts = StraightenOptions { remove_stubs: false, remove_loops: false, chamfer_corners: false };
    let out = tool_click(&mut tool, &mut doc, ViewId::Board, p(7.0, 5.0), opts).unwrap();
    assert!(!out.changed());
    assert_eq!(doc.project().board.tracks.len(), 3);

    // Enabling remove_stubs trims the stub on click.
    let opts = StraightenOptions { remove_stubs: true, remove_loops: false, chamfer_corners: false };
    let out = tool_click(&mut tool, &mut doc, ViewId::Board, p(7.0, 5.0), opts).unwrap();
    assert!(out.changed());
    assert_eq!(out.trimmed.len(), 1);
    assert_eq!(doc.project().board.tracks.len(), 2);
}

#[test]
fn straighten_tool_live_preview_shows_paths_and_removals_and_stays_quiet_on_clean_tracks() {
    let mut doc = Document::new(Project::new("t"));
    // Track 1: already clean single straight segment at y = 0.
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 0.0), p(10.0, 0.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    // Track 2: 90° corner at (10, 10) with an overshoot stub (10,10)->(14,10).
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 10.0), p(10.0, 10.0), p(10.0, 5.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(10.0, 10.0), p(14.0, 10.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();

    let mut tool = StraightenTool::default();
    let def = StraightenOptions::ALL;

    // Hovering the already-clean straight track produces no preview and stays quiet.
    pointer_in(&mut tool, &mut doc, ViewId::Board, &ptr(Some(p(5.0, 0.0)), false, false, false, false), def).unwrap();
    assert!(!tool.preview().has_changes(), "clean track should produce no preview");
    assert!(!tool.is_hovering(), "clean track should not falsely highlight");

    // Hovering the overshoot stub shows it in preview.remove (red) when remove_stubs is on.
    pointer_in(&mut tool, &mut doc, ViewId::Board, &ptr(Some(p(12.0, 10.0)), false, false, false, false), def).unwrap();
    assert_eq!(tool.preview().remove.len(), 1);
    assert!(tool.is_hovering());

    // Toggling remove_stubs off updates the cached preview immediately.
    let no_stubs = StraightenOptions { remove_stubs: false, ..def };
    pointer_in(&mut tool, &mut doc, ViewId::Board, &ptr(Some(p(12.0, 10.0)), false, false, false, false), no_stubs)
        .unwrap();
    assert!(!tool.preview().has_changes(), "disabling remove_stubs clears stub deletion preview");

    // Dragging a box over the 90° corner + overshoot stub previews BOTH the stub deletion
    // AND the newly exposed corner chamfer at the same time!
    pointer_in(&mut tool, &mut doc, ViewId::Board, &ptr(Some(p(-1.0, 4.0)), true, true, false, false), def).unwrap();
    pointer_in(&mut tool, &mut doc, ViewId::Board, &ptr(Some(p(15.0, 12.0)), false, true, false, false), def).unwrap();
    assert_eq!(tool.preview().remove.len(), 1, "box preview should mark overshoot stub for deletion");
    assert_eq!(tool.preview().paths.len(), 1, "box preview should show exposed corner chamfer");
}

#[test]
fn double_click_in_select_still_selects_chain() {
    let mut doc = Document::new(Project::new("t"));
    let v = doc.root();
    let cs = doc
        .execute(Command::AddWire { sheet: None, points: vec![p(0.0, 0.0), p(10.16, 0.0), p(10.16, 10.16)] })
        .unwrap();
    let chain: Vec<ObjectId> = cs.ids().filter(|id| matches!(id, ObjectId::Wire(_))).collect();
    let mut it = Interaction::new(mm(1.27));
    let at = p(5.08, 0.0);
    it.pointer(&mut doc.target(v), &ptr(Some(at), false, false, false, false));
    it.pointer(&mut doc.target(v), &ptr(Some(at), true, true, false, false));
    it.pointer(&mut doc.target(v), &ptr(Some(at), false, false, true, false));
    it.pointer(&mut doc.target(v), &ptr(Some(at), true, true, false, false));
    it.double_click(&mut doc.target(v), false);
    assert_eq!(it.selection.len(), 2);
    for id in &chain {
        assert!(it.selection.contains(id));
    }
}

#[test]
fn document_straighten_trims_dangling_track_and_wire_stubs_with_undo() {
    let mut doc = Document::new(Project::new("t"));
    // Board: main 45° path + dead-end horizontal stub.
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 5.0), p(5.0, 5.0), p(10.0, 0.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    let cs = doc
        .execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![p(5.0, 5.0), p(9.5, 5.0)],
            width: Some(250_000),
            mids: Vec::new(),
        })
        .unwrap();
    let stub = cs.ids().find(|id| matches!(id, ObjectId::Track(_))).unwrap();
    assert_eq!(doc.project().board.tracks.len(), 3);
    assert!(doc.straighten_with(&[stub], StraightenOptions::ALL).unwrap().changed());
    assert_eq!(doc.project().board.tracks.len(), 2);
    doc.undo().unwrap();
    assert_eq!(doc.project().board.tracks.len(), 3);

    // Schematic: straight wire + dead-end T stub -> trimming merges the straight wire back to 1 segment.
    doc.execute(Command::AddWire { sheet: None, points: vec![p(0.0, 0.0), p(10.16, 0.0)] }).unwrap();
    let cs = doc.execute(Command::AddWire { sheet: None, points: vec![p(5.08, 0.0), p(5.08, 5.08)] }).unwrap();
    let wstub = cs.ids().find(|id| matches!(id, ObjectId::Wire(_))).unwrap();
    assert_eq!(doc.project().schematic.wires.len(), 3);
    assert!(doc.straighten_with(&[wstub], StraightenOptions::ALL).unwrap().changed());
    assert_eq!(doc.project().schematic.wires.len(), 1);
}

#[test]
fn document_straighten_removes_redundant_loop_and_straightens_bus_in_one_undo() {
    let mut doc = Document::new(Project::new("t"));
    // Inner track already has a 45° shortcut, with an old redundant 90° bypass loop left
    // behind, plus a parallel outer 90° track selected together in one batch.
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![p(0.0, 8.0), p(5.0, 8.0), p(8.0, 5.0), p(8.0, 0.0)],
        width: Some(250_000),
        mids: Vec::new(),
    })
    .unwrap();
    let cs_loop = doc
        .execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![p(5.0, 8.0), p(8.0, 8.0), p(8.0, 5.0)],
            width: Some(250_000),
            mids: Vec::new(),
        })
        .unwrap();
    let loop_id = cs_loop.ids().find(|id| matches!(id, ObjectId::Track(_))).unwrap();
    let cs_outer = doc
        .execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![p(0.0, 9.0), p(9.0, 9.0), p(9.0, 0.0)],
            width: Some(250_000),
            mids: Vec::new(),
        })
        .unwrap();
    let outer_id = cs_outer.ids().find(|id| matches!(id, ObjectId::Track(_))).unwrap();

    let before = doc.project().board.tracks.len();
    assert_eq!(before, 7);
    assert!(doc.straighten_with(&[outer_id, loop_id], StraightenOptions::ALL).unwrap().changed());
    // Redundant 2-segment loop removed; outer track chamfered to 3 segments -> 3 + 3 = 6 tracks total.
    assert_eq!(doc.project().board.tracks.len(), 6);
    // Single undo restores all 7 tracks cleanly.
    doc.undo().unwrap();
    assert_eq!(doc.project().board.tracks.len(), before);
}

fn two_runs(doc: &mut Document) {
    for (y, x) in [(8.0, 8.0), (20.0, 28.0)] {
        doc.execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![p(x - 8.0, y), p(x, y), p(x, y - 8.0)],
            width: Some(250_000),
            mids: Vec::new(),
        })
        .unwrap();
    }
}

#[test]
fn straighten_box_waits_for_review_and_skips_runs_clicked_out() {
    let mut doc = Document::new(Project::new("t"));
    two_runs(&mut doc);
    let mut pcb = PcbPlacer::default();
    pcb.set_tool(PcbTool::Straighten);
    let opts = pcb.settings.straighten;
    let t = pcb.straighten().unwrap();
    let v = ViewId::Board;

    // Release: nothing is applied, both runs are proposed.
    let (from, to) = (p(-1.0, -1.0), p(30.0, 22.0));
    pointer_in(t, &mut doc, v, &ptr(Some(from), true, true, false, false), opts).unwrap();
    pointer_in(t, &mut doc, v, &ptr(Some(to), false, true, false, false), opts).unwrap();
    let out = pointer_in(t, &mut doc, v, &ptr(Some(to), false, false, true, false), opts).unwrap();
    assert!(out.is_none());
    assert_eq!(doc.project().board.tracks.len(), 4);
    assert_eq!(t.review(), Some((2, 2)));
    assert_eq!(t.preview().paths.len(), 2);

    // A click on the first run's proposed path leaves it out; clicking again takes it in.
    let on_first = p(4.0, 8.0);
    pointer_in(t, &mut doc, v, &ptr(Some(on_first), true, true, false, false), opts).unwrap();
    pointer_in(t, &mut doc, v, &ptr(Some(on_first), false, false, true, false), opts).unwrap();
    assert_eq!(t.review(), Some((1, 2)));
    assert_eq!(t.preview().skipped.len(), 1);
    pointer_in(t, &mut doc, v, &ptr(Some(on_first), true, true, false, false), opts).unwrap();
    pointer_in(t, &mut doc, v, &ptr(Some(on_first), false, false, true, false), opts).unwrap();
    assert_eq!(t.review(), Some((2, 2)));
    pointer_in(t, &mut doc, v, &ptr(Some(on_first), true, true, false, false), opts).unwrap();
    pointer_in(t, &mut doc, v, &ptr(Some(on_first), false, false, true, false), opts).unwrap();

    // Enter straightens only the second run, in one undo step.
    let out = confirm_in(t, &mut doc, v, opts).unwrap().unwrap();
    assert_eq!(out.rerouted_tracks, 1);
    assert_eq!(doc.project().board.tracks.len(), 3);
    assert!(t.review().is_none());
    doc.undo().unwrap();
    assert_eq!(doc.project().board.tracks.len(), 4);
}

#[test]
fn straighten_review_cancels_with_esc_and_ends_on_a_press_elsewhere() {
    let mut doc = Document::new(Project::new("t"));
    two_runs(&mut doc);
    let mut pcb = PcbPlacer::default();
    pcb.set_tool(PcbTool::Straighten);
    let opts = pcb.settings.straighten;
    let v = ViewId::Board;
    let release = |pcb: &mut PcbPlacer, doc: &mut Document| {
        let t = pcb.straighten().unwrap();
        pointer_in(t, doc, v, &ptr(Some(p(-1.0, -1.0)), true, true, false, false), opts).unwrap();
        pointer_in(t, doc, v, &ptr(Some(p(30.0, 22.0)), false, true, false, false), opts).unwrap();
        pointer_in(t, doc, v, &ptr(Some(p(30.0, 22.0)), false, false, true, false), opts).unwrap();
    };
    release(&mut pcb, &mut doc);
    assert!(pcb.straighten().unwrap().review().is_some());
    assert!(pcb.in_progress());
    assert!(!pcb.escape(), "Esc cancels the review first");
    assert!(pcb.straighten().unwrap().review().is_none());
    assert_eq!(doc.project().board.tracks.len(), 4);
    assert_eq!(pcb.tool(), PcbTool::Straighten);

    // A press on empty canvas drops the review.
    release(&mut pcb, &mut doc);
    let empty = Some(p(15.0, 15.0));
    pointer_in(pcb.straighten().unwrap(), &mut doc, v, &ptr(empty, true, true, false, false), opts).unwrap();
    assert!(pcb.straighten().unwrap().review().is_none());
    pointer_in(pcb.straighten().unwrap(), &mut doc, v, &ptr(empty, false, false, true, false), opts).unwrap();
    assert_eq!(doc.project().board.tracks.len(), 4);
}

#[test]
fn straighten_every_track_of_the_amp_demo_applies() {
    // A 0.09 mm track whose ends snap to the same pad centre once collapsed to one point;
    // that made the command fail and the whole box do nothing.
    let mut doc = Document::new(view::demo::Example::Amp.project());
    let ids: Vec<ObjectId> = doc.project().board.tracks.iter().map(|t| ObjectId::Track(t.id)).collect();
    let out = doc.straighten_with(&ids, Default::default()).unwrap();
    assert!(out.changed());
}

#[test]
fn straighten_box_over_many_runs_waits_for_the_question() {
    let mut doc = Document::new(Project::new("t"));
    // 70 L-shaped runs of two tracks each: 140 seeds, over the preview's limit.
    for i in 0..70 {
        let x = i as f64 * 4.0;
        doc.execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![p(x, 0.0), p(x, 5.0), p(x + 2.0, 5.0)],
            width: Some(250_000),
            mids: Vec::new(),
        })
        .unwrap();
    }
    let tracks = doc.project().board.tracks.len();
    let mut pcb = PcbPlacer::default();
    pcb.set_tool(PcbTool::Straighten);
    let opts = pcb.settings.straighten;
    let v = ViewId::Board;
    let release = |pcb: &mut PcbPlacer, doc: &mut Document| {
        let t = pcb.straighten().unwrap();
        pointer_in(t, doc, v, &ptr(Some(p(-1.0, -1.0)), true, true, false, false), opts).unwrap();
        pointer_in(t, doc, v, &ptr(Some(p(300.0, 6.0)), false, true, false, false), opts).unwrap();
        pointer_in(t, doc, v, &ptr(Some(p(300.0, 6.0)), false, false, true, false), opts).unwrap()
    };

    // Letting go changes nothing and asks once; "no" drops the box.
    assert!(release(&mut pcb, &mut doc).is_none());
    let t = pcb.straighten().unwrap();
    assert_eq!(t.take_large(), Some(140));
    assert_eq!(t.take_large(), None);
    pointer_in(t, &mut doc, v, &ptr(Some(p(1.0, 1.0)), false, false, false, false), opts).unwrap();
    assert_eq!(doc.project().board.tracks.len(), tracks);
    assert!(t.cancel());
    assert!(!t.is_engaged());

    // "Yes" straightens them all in one undo step.
    release(&mut pcb, &mut doc);
    let t = pcb.straighten().unwrap();
    assert!(t.take_large().is_some());
    let out = confirm_in(t, &mut doc, v, opts).unwrap().unwrap();
    assert_eq!(out.rerouted_tracks, 70);
    doc.undo().unwrap();
    assert_eq!(doc.project().board.tracks.len(), tracks);
}
