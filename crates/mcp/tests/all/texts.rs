//! Free texts and symbol fields through MCP: add_text on a sheet and on a board layer,
//! and the reference and value texts listed as symbol_field objects.

use mcp::headless::HeadlessHost;
use mcp::{Call, Reply, Request, handle};
use model::ObjectKind;
use serde_json::{Value, json};
use view::Document;

fn ask(host: &mut HeadlessHost, request: Request) -> Result<Value, String> {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    handle(Call::new(request, tx), host);
    match rx.try_recv().expect("answered at once")? {
        Reply::Json(v) => Ok(v),
        Reply::Png(_) => panic!("expected JSON"),
    }
}

fn execute(host: &mut HeadlessHost, command: Value) -> Result<Value, String> {
    ask(host, Request::Execute { commands: vec![command], verbose: false })
}

#[test]
fn texts_are_added_on_sheets_and_board_layers() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let sch = host.session.project.doc.project().schematic.texts.len();
    execute(&mut host, json!({"command": "add_text", "pos": [10_000_000, 20_000_000], "text": "Power\nsupply"}))
        .unwrap();
    let p = host.session.project.doc.project();
    assert_eq!(p.schematic.texts.len(), sch + 1);
    let t = p.schematic.texts.iter().last().unwrap();
    assert_eq!((t.text.text.as_str(), t.text.size), ("Power\nsupply", 1_270_000));

    execute(&mut host, json!({"command": "add_text", "layer": 100, "pos": [0, 0], "text": "v1.0", "rotation": 90}))
        .unwrap();
    let b = host.session.project.doc.project().board.texts.iter().last().unwrap();
    assert_eq!((b.text.size, b.text.bold, b.text.rotation.degrees()), (1_000_000, true, 90.0));

    let empty = execute(&mut host, json!({"command": "add_text", "pos": [0, 0], "text": " "}));
    assert!(empty.unwrap_err().contains("empty"));
}

#[test]
fn symbol_fields_are_listed() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let symbols = host.session.project.doc.project().schematic.symbols.len();
    let listed =
        ask(&mut host, Request::ListObjects { kind: Some(ObjectKind::SymbolField), offset: 0, limit: 1000 }).unwrap();
    let objects = listed["objects"].as_array().unwrap();
    // A reference and a value for every symbol.
    assert_eq!(objects.len(), 2 * symbols);
    assert!(objects.iter().any(|o| o["text"]["text"] == "${REF}"));
}

#[test]
fn images_are_added_on_board_layers_and_sheets() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10mm' height='5mm'><circle cx='5' cy='5' r='4'/></svg>";
    execute(
        &mut host,
        json!({"command": "add_image", "layer": 100, "pos": [20_000_000, 5_000_000], "svg": svg, "name": "logo.svg"}),
    )
    .unwrap();
    execute(&mut host, json!({"command": "add_image", "pos": [0, 0], "svg": svg, "width": 20_000_000})).unwrap();
    let p = host.session.project.doc.project();
    assert_eq!(p.images.len(), 1, "the same SVG is shared");
    let b = p.board.images.iter().next().unwrap();
    assert_eq!((b.at.size.w, b.at.size.h), (10_000_000, 5_000_000));
    let s = p.schematic.images.iter().next().unwrap();
    assert_eq!((s.at.size.w, s.at.size.h), (20_000_000, 10_000_000));
    let bad = execute(&mut host, json!({"command": "add_image", "pos": [0, 0], "svg": "no svg"}));
    assert!(bad.is_err());
    // Images are listed; their files (with the SVG) only when asked for.
    let all = ask(&mut host, Request::ListObjects { kind: None, offset: 0, limit: 1000 }).unwrap();
    let types: Vec<&str> = all["objects"].as_array().unwrap().iter().filter_map(|o| o["type"].as_str()).collect();
    assert!(types.contains(&"board_image") && types.contains(&"sch_image") && !types.contains(&"image"));
    let files = ask(&mut host, Request::ListObjects { kind: Some(ObjectKind::Image), offset: 0, limit: 10 }).unwrap();
    assert_eq!(files["objects"][0]["svg"], svg);
}
