//! Cross-probing between schematic and board, and board view consistency after
//! schematic edits.

use editor_core::Command;
use model::*;
use view::demo::demo_project;
use view::probe::{cross_probe, synced_selection};
use view::{Document, ViewId, ViewKind};

fn component(doc: &Document, refdes: &str) -> Id {
    doc.project().schematic.component_by_refdes(refdes).unwrap().id
}

fn probe(doc: &mut Document, from: ViewKind, sel: &[ObjectId]) -> view::probe::Probe {
    doc.update_connectivity(false);
    cross_probe(doc.project(), doc.connectivity(), doc.copper(), from, sel)
}

#[test]
fn symbols_and_footprints_probe_each_other() {
    let mut doc = Document::new(demo_project());
    let r1 = component(&doc, "R1");
    let sym = doc.project().schematic.symbols_of(r1).next().unwrap().id;
    let fp = doc.project().board.footprint_of(r1).unwrap().id;
    let p = probe(&mut doc, ViewKind::Schematic, &[ObjectId::Symbol(sym)]);
    assert_eq!(p.objects, vec![ObjectId::Footprint(fp)]);
    let p = probe(&mut doc, ViewKind::Board, &[ObjectId::Footprint(fp)]);
    assert_eq!(p.objects, vec![ObjectId::Symbol(sym)]);
}

#[test]
fn nets_probe_between_wires_and_tracks() {
    let mut doc = Document::new(demo_project());
    // The R1–D1 wire's net is routed on the board.
    let wire = doc.project().schematic.wires.iter().next().unwrap().id;
    let p = probe(&mut doc, ViewKind::Schematic, &[ObjectId::Wire(wire)]);
    assert_eq!(p.nets.len(), 1);
    let net = p.nets[0].clone();
    let copper = doc.copper();
    let idx = copper.net_index(&net).expect("net is on the board");
    let track = copper
        .items_of_net(idx)
        .find_map(|c| if let editor_core::copper::CopperItem::Track(t) = c.item { Some(t) } else { None })
        .expect("routed");
    // The wire selects the net's tracks and vias on the board.
    let copper_ids: Vec<ObjectId> = doc
        .copper()
        .items_of_net(idx)
        .filter_map(|c| match c.item {
            editor_core::copper::CopperItem::Track(t) => Some(ObjectId::Track(t)),
            editor_core::copper::CopperItem::Via(v) => Some(ObjectId::Via(v)),
            _ => None,
        })
        .collect();
    let mut sorted = copper_ids.clone();
    sorted.sort();
    assert_eq!(p.objects, sorted);
    // And back: the track selects the net's wires in the schematic.
    let p = probe(&mut doc, ViewKind::Board, &[ObjectId::Track(track)]);
    assert_eq!(p.nets, vec![net]);
    assert!(p.objects.contains(&ObjectId::Wire(wire)));
    assert!(p.objects.iter().all(|o| matches!(o, ObjectId::Wire(_) | ObjectId::Label(_) | ObjectId::Junction(_))));
    // Highlights reach the board.
    doc.highlight_nets(&p.nets);
    assert_eq!(doc.view(ViewId::Board).highlighted_nets(), p.nets.as_slice());
}

#[test]
fn selections_sync_between_the_editors() {
    let mut doc = Document::new(demo_project());
    let r1 = component(&doc, "R1");
    let sym = doc.project().schematic.symbols_of(r1).next().unwrap();
    let (sym, sheet) = (sym.id, ViewId::Sheet(sym.sheet));
    let fp = doc.project().board.footprint_of(r1).unwrap().id;
    let other = doc.project().schematic.sheets.iter().map(|s| ViewId::Sheet(s.id)).find(|&v| v != sheet).unwrap();

    // A symbol: the board selects its footprint, other sheets drop theirs.
    let p = probe(&mut doc, ViewKind::Schematic, &[ObjectId::Symbol(sym)]);
    let project = doc.project();
    assert_eq!(synced_selection(project, sheet, &p, ViewId::Board), [ObjectId::Footprint(fp)]);
    assert_eq!(synced_selection(project, sheet, &p, other), []);
    // The footprint: its symbol on its sheet only.
    let p = probe(&mut doc, ViewKind::Board, &[ObjectId::Footprint(fp)]);
    let project = doc.project();
    assert_eq!(synced_selection(project, ViewId::Board, &p, sheet), [ObjectId::Symbol(sym)]);
    assert_eq!(synced_selection(project, ViewId::Board, &p, other), []);
    // Nothing selected clears the other side.
    let p = probe(&mut doc, ViewKind::Board, &[]);
    assert_eq!(synced_selection(doc.project(), ViewId::Board, &p, sheet), []);
}

#[test]
fn board_view_stays_consistent_through_schematic_edits() {
    let mut doc = Document::new(demo_project());
    let r1 = component(&doc, "R1");
    let r2 = component(&doc, "R2");
    let v0805 = doc.project().library.parts.get(builtin::PART_RESISTOR).unwrap().variants[1].id;
    doc.execute(Command::SetComponent { id: r1, refdes: Some("R7".into()), value: None, variant: Some(v0805) })
        .unwrap();
    let s2 = doc.project().schematic.symbols_of(r2).next().unwrap().id;
    doc.execute(Command::Delete { ids: vec![ObjectId::Symbol(s2)] }).unwrap();
    doc.execute(Command::SetCopperLayers { count: 4 }).unwrap();
    doc.undo();
    doc.undo();
    doc.redo();
    doc.update_connectivity(false);
    let mut fresh = view::View::new(ViewId::Board, doc.project());
    fresh.set_copper(doc.project(), doc.copper());
    assert_eq!(doc.view(ViewId::Board).scene.instance_count(), fresh.scene.instance_count());
    assert_eq!(doc.view(ViewId::Board).index.len(), fresh.index.len());
    // R2's routed copper is still there, flagged where it lost its pads.
    assert!(!doc.project().board.tracks.is_empty());
}
