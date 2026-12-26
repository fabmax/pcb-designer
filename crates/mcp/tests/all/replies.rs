//! What tools answer: short by default, nothing dropped silently.

use mcp::headless::HeadlessHost;
use mcp::{Call, Reply, Request, handle};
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

fn demo() -> HeadlessHost {
    HeadlessHost::new(Document::new(view::demo::demo_project()))
}

#[test]
fn importing_parts_answers_what_placing_them_takes() {
    let mut host = demo();
    let lib = model::builtin::builtin_library();
    let known = &host.session.project.doc.project().library.parts;
    let new = lib.parts.iter().find(|p| !known.contains(p.id) && !p.variants.is_empty()).unwrap().clone();
    let parts = vec![new.id, model::builtin::PART_RESISTOR];
    let r = ask(&mut host, Request::ImportParts { parts }).unwrap();
    assert_eq!(r["imported"], 1, "the resistor is there already: {r}");
    let parts = r["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    let part = parts.iter().find(|p| p["id"] == json!(new.id)).unwrap();
    assert_eq!(part["variants"][0]["id"], json!(new.variants[0].id));
    assert!(!part["units"][0]["pins"].as_array().unwrap().is_empty(), "{part}");
    assert!(r.get("created").is_none() && !r.to_string().contains("\"pads\""), "no library objects: {r}");
}
