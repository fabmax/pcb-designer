//! Views follow a document core by its change log; several sets follow the same core.

use editor_core::{Command, DocCore};
use model::*;
use view::document::ViewSet;
use view::{ViewId, demo};

fn counts(v: &ViewSet, id: ViewId) -> (usize, usize) {
    (v.view(id).scene.instance_count(), v.view(id).index.len())
}

#[test]
fn two_view_sets_follow_one_core() {
    let mut core = DocCore::new(demo::demo_project());
    let root = ViewId::Sheet(core.project().schematic.root_sheet().unwrap());
    let (mut a, mut b) = (ViewSet::new(&core), ViewSet::new(&core));
    assert_eq!(counts(&a, root), counts(&b, root));
    let before = counts(&a, root);

    let wire = Command::AddWire { sheet: None, points: vec![Point::mm(10.0, 10.0), Point::mm(20.0, 10.0)] };
    core.execute(wire).unwrap();
    // Each set catches up when it looks, on its own.
    assert!(a.sync(&core));
    assert_ne!(counts(&a, root), before);
    assert_eq!(counts(&b, root), before, "the other hasn't looked yet");
    assert!(b.sync(&core));
    assert_eq!(counts(&a, root), counts(&b, root));
    assert!(!a.sync(&core), "nothing new");

    // The board's copper and the ratsnest follow the core's recomputation.
    let board = counts(&a, ViewId::Board);
    let track = core.project().board.tracks.iter().next().unwrap().id;
    core.execute(Command::Delete { ids: vec![ObjectId::Track(track)] }).unwrap();
    core.update_connectivity(false);
    a.sync(&core);
    b.sync(&core);
    assert_ne!(counts(&a, ViewId::Board), board);
    assert_eq!(counts(&a, ViewId::Board), counts(&b, ViewId::Board));

    // A sheet added and removed again: its view comes and goes in both.
    core.execute(Command::AddSheet { parent: None, name: "Extra".into(), pos: Point::mm(50.0, 50.0), size: None })
        .unwrap();
    let extra = ViewId::Sheet(core.project().schematic.sheets.iter().last().unwrap().id);
    a.sync(&core);
    assert!(a.view(extra).id == extra);
    core.undo().unwrap();
    a.sync(&core);
    b.sync(&core);
    assert!(a.view(extra).id != extra && b.view(extra).id != extra, "the stand-in view");
}

#[test]
fn a_set_far_behind_starts_over() {
    let mut core = DocCore::new(demo::demo_project());
    let root = ViewId::Sheet(core.project().schematic.root_sheet().unwrap());
    let mut behind = ViewSet::new(&core);
    for i in 0..300 {
        let pos = Point::mm(5.0 + i as f64, 5.0);
        core.execute(Command::AddJunction { sheet: None, pos }).unwrap();
    }
    core.update_connectivity(false);
    assert!(behind.sync(&core));
    let fresh = ViewSet::new(&core);
    assert_eq!(counts(&behind, root), counts(&fresh, root));
    assert_eq!(counts(&behind, ViewId::Board), counts(&fresh, ViewId::Board));
}

/// A document draws its views when they are first looked at: until then edits cost no
/// drawing, and what is drawn late is what a fresh document shows.
#[test]
fn a_document_draws_its_views_on_demand() {
    let mut doc = view::Document::new(demo::demo_project());
    assert!(!doc.views.is_drawn());
    let wire = Command::AddWire { sheet: None, points: vec![Point::mm(10.0, 10.0), Point::mm(20.0, 10.0)] };
    doc.execute(wire).unwrap();
    doc.update_connectivity(false);
    doc.run_drc();
    assert!(!doc.views.is_drawn(), "editing and checking need no views");

    let root = doc.root();
    let late = (doc.view(root).scene.instance_count(), doc.view(ViewId::Board).scene.instance_count());
    assert!(doc.views.is_drawn());
    let mut fresh = view::Document::new(doc.project().clone());
    fresh.update_connectivity(false);
    fresh.run_drc();
    let now = (fresh.view(root).scene.instance_count(), fresh.view(ViewId::Board).scene.instance_count());
    assert_eq!(late, now);

    // A library's document is never looked at through sheet or board views.
    let mut lib = view::LibraryDoc::new(model::builtin::builtin_library());
    lib.new_symbol("S").unwrap();
    lib.doc.update_connectivity(false);
    assert!(!lib.doc.views.is_drawn());
}
