//! move_to_sheet, duplicate and add_cutout through MCP's execute; measure_clearance.

use mcp::headless::HeadlessHost;
use mcp::{Call, Reply, Request, handle};
use model::{ObjectId, Point};
use serde_json::{Value, json};
use view::Document;

fn ask(host: &mut HeadlessHost, request: Request) -> Result<Value, String> {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    handle(Call { request, reply: tx }, host);
    match rx.try_recv().expect("answered at once")? {
        Reply::Json(v) => Ok(v),
        Reply::Png(_) => panic!("expected JSON"),
    }
}

fn execute(host: &mut HeadlessHost, commands: Vec<Value>) -> Result<Value, String> {
    ask(host, Request::Execute { commands })
}

#[test]
fn objects_move_to_a_sheet_by_path() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    execute(&mut host, vec![json!({ "command": "add_sheet", "parent": "/", "name": "Power", "pos": [0, 0] })]).unwrap();
    let p = host.session.project.doc.project();
    let power = p.schematic.sheets.iter().find(|s| s.name == "Power").unwrap().id;
    let sym = p.schematic.symbols.iter().next().unwrap().id;
    execute(
        &mut host,
        vec![json!({ "command": "move_to_sheet", "ids": [{ "type": "symbol", "id": sym }], "sheet": "/Power" })],
    )
    .unwrap();
    let p = host.session.project.doc.project();
    assert_eq!(p.schematic.sheet_of(ObjectId::Symbol(sym)), Some(power), "same id, new sheet");

    let r = execute(
        &mut host,
        vec![json!({ "command": "move_to_sheet", "ids": [{ "type": "sheet", "id": power }], "sheet": "/Power" })],
    );
    assert!(r.is_err(), "a sheet can't move below itself");
}

#[test]
fn duplicate_copies_with_new_references() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let p = host.session.project.doc.project();
    let components = p.schematic.components.len();
    let sym = p.schematic.symbols.iter().next().unwrap();
    let (id, pos) = (sym.id, sym.pos);
    let r = execute(
        &mut host,
        vec![json!({ "command": "duplicate", "ids": [{ "type": "symbol", "id": id }], "delta": [10_160_000, 0] })],
    )
    .unwrap();
    let p = host.session.project.doc.project();
    assert_eq!(p.schematic.components.len(), components + 1);
    let copy = r["changes"]["inserted"].as_array().unwrap().iter().find(|i| i["type"] == "symbol").unwrap();
    let copy: ObjectId = serde_json::from_value(copy.clone()).unwrap();
    let ObjectId::Symbol(copy) = copy else { panic!() };
    let s = p.schematic.symbols.get(copy).unwrap();
    assert_eq!(s.pos, pos + Point::new(10_160_000, 0));
    let refs: std::collections::HashSet<&str> = p.schematic.components.iter().map(|c| c.refdes.as_str()).collect();
    assert_eq!(refs.len(), components + 1, "references stay unique");
}

#[test]
fn cutouts_and_clearances() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let sq = |a: i64, b: i64| json!([[a, a], [b, a], [b, b], [a, b]]);
    let r = execute(
        &mut host,
        vec![
            json!({ "command": "insert", "objects": [{ "type": "keepout", "id": model::Id::new(), "outline": sq(0, 10_000_000) }] }),
        ],
    );
    let keepout = match r {
        Ok(_) => host.session.project.doc.project().board.keepouts.iter().last().unwrap().id,
        Err(e) => panic!("{e}"),
    };
    execute(
        &mut host,
        vec![json!({ "command": "add_cutout", "id": { "type": "keepout", "id": keepout }, "outline": sq(2_000_000, 4_000_000) })],
    )
    .unwrap();
    assert_eq!(host.session.project.doc.project().board.keepouts.get(keepout).unwrap().holes.len(), 1);

    let a = host.session.project.doc.project().board.tracks.iter().next().unwrap().id;
    let gap = ask(
        &mut host,
        Request::MeasureClearance {
            a: editor_core::clearance::Feature::Track { id: a },
            b: editor_core::clearance::Feature::Edge,
        },
    )
    .unwrap();
    assert!(gap["distance"].as_i64().unwrap() > 0, "{gap}");
    assert_eq!(gap["b_name"], "board edge");
}

/// A failed batch leaves the history alone: no redo step of its first half, and the redo
/// steps there were stay.
#[test]
fn a_failed_batch_leaves_the_history() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let junction = |x: i64| json!({ "command": "add_junction", "pos": [x, 0] });
    execute(&mut host, vec![junction(1_000_000)]).unwrap();
    host.session.project.doc.undo().unwrap();
    let before = host.session.project.doc.project().clone();
    // The second command names a sheet that doesn't exist.
    let bad = json!({ "command": "add_junction", "sheet": "/Nowhere", "pos": [0, 0] });
    let err = execute(&mut host, vec![junction(2_000_000), bad]).unwrap_err();
    assert!(err.contains("command 2 of 2 failed") && err.contains("Nothing was changed"), "{err}");
    assert_eq!(host.session.project.doc.project(), &before);
    assert_eq!(host.session.project.doc.editor().history().redo_label(), Some("Add junction"));
    host.session.project.doc.redo().unwrap();
    assert_eq!(host.session.project.doc.project().schematic.junctions.iter().last().unwrap().pos.x, 1_000_000);
}
