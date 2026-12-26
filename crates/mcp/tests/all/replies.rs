//! What tools answer: short by default, nothing dropped silently.

use mcp::headless::HeadlessHost;
use mcp::host::{Host, NetlistRequest};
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

fn place(refdes: &str, x: i64) -> Value {
    json!({ "command": "place_part", "part": model::builtin::PART_RESISTOR, "pos": [x, 80_010_000], "refdes": refdes })
}

#[test]
fn execute_answers_in_short_and_everything_when_verbose() {
    let mut host = demo();
    let r = ask(&mut host, Request::Execute { commands: vec![place("R101", 0)], verbose: false }).unwrap();
    let p = host.document().project();
    let c = p.schematic.component_by_refdes("R101").unwrap();
    let symbols: Vec<_> = p.schematic.symbols_of(c.id).map(|s| s.id).collect();
    let footprint = p.board.footprint_of(c.id).unwrap().id;
    let component = json!({ "refdes": "R101", "id": c.id, "symbols": symbols, "footprint": footprint });
    assert_eq!(r["components"], json!([component]));
    assert_eq!((&r["executed"], &r["counts"]["inserted"]["symbol"]), (&json!(1), &json!(1)));
    assert!(r.get("created").is_none() && r.get("changes").is_none(), "{r}");

    // More than fit the old limit of 50 objects.
    let wires: Vec<Value> =
        (0..60).map(|i| json!({ "command": "add_wire", "points": [[0, i * 1000], [1000, i * 1000]] })).collect();
    let r = ask(&mut host, Request::Execute { commands: wires, verbose: true }).unwrap();
    assert_eq!(r["created"].as_array().unwrap().len(), 60);
    assert_eq!(r["changes"]["inserted"].as_array().unwrap().len(), 60);
    assert_eq!(r["labels"].as_array().unwrap().len(), 60);
    let r = ask(&mut host, Request::Undo).unwrap();
    assert_eq!(r["counts"]["removed"], json!({ "wire": 60 }));
}

#[test]
fn library_parts_are_listed_in_short_and_searched_in_full() {
    let mut host = demo();
    let list = |host: &mut HeadlessHost, query: Option<&str>| {
        let r = ask(host, Request::LibraryParts { query: query.map(str::to_string) }).unwrap();
        r["libraries"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|l| l["parts"].as_array().unwrap().clone())
            .collect::<Vec<_>>()
    };
    let all = list(&mut host, None);
    assert!(all.len() >= model::builtin::builtin_library().parts.len());
    assert!(all.iter().all(|p| p["id"].is_string() && p["name"].is_string() && p.get("variants").is_none()));
    let found = list(&mut host, Some("CONN 01x04"));
    assert!(!found.is_empty() && found.len() < all.len());
    for p in &found {
        assert!(p.to_string().to_lowercase().contains("01x04"), "{p}");
        assert!(p["units"][0]["pins"].is_array() && p["variants"].is_array(), "{p}");
    }
    assert!(list(&mut host, Some("no such part")).is_empty());
}

#[test]
fn the_netlist_can_be_narrowed() {
    let mut host = demo();
    let label = |pos: &str, name: &str| json!({ "command": "add_label", "pos": pos, "name": name });
    let commands =
        vec![place("R101", 0), place("R102", 50_800_000), label("R101.1", "NARROW"), label("R102.1", "NARROW")];
    ask(&mut host, Request::Execute { commands, verbose: false }).unwrap();
    let mut net = |request: NetlistRequest| ask(&mut host, Request::Netlist(request));

    let all = net(NetlistRequest::default()).unwrap();
    assert!(all["nets"].as_array().unwrap().len() > 1 && all["buses"].is_array());
    assert_eq!(all["unconnected_pins"], json!(["R101.2", "R102.2"]));
    for name in ["NARROW", "/NARROW"] {
        let one = net(NetlistRequest { nets: vec![name.into()], ..Default::default() }).unwrap();
        assert_eq!(one["nets"], json!([{ "name": "/NARROW", "pins": ["R101.1", "R102.1"] }]));
        assert_eq!(one["errors"], all["errors"]);
        assert!(one.get("problems").is_none());
    }
    let full = net(NetlistRequest { nets: vec!["NARROW".into()], positions: true, ..Default::default() }).unwrap();
    let pin = &full["nets"][0]["pins"][0];
    assert_eq!((&pin["ref"], &pin["pads"]), (&json!("R101"), &json!(["1"])));
    assert!(pin["pos"].is_array());
    let problems = net(NetlistRequest { problems_only: true, ..Default::default() }).unwrap();
    assert_eq!(problems["problems"], all["problems"]);
    assert!(problems.get("nets").is_none() && problems.get("buses").is_none());
    assert!(net(NetlistRequest { nets: vec!["NOPE".into()], ..Default::default() }).unwrap_err().contains("no net"));
}

/// What the netlist calls a pin, execute finds it by, also where units share pin names.
#[test]
fn netlist_pins_are_places() {
    let mut host = demo();
    let lib = model::builtin::builtin_library();
    let part = lib.parts.iter().find(|p| p.name == "LM358").unwrap().id;
    ask(&mut host, Request::ImportParts { parts: vec![part] }).unwrap();
    let amp = json!({ "command": "place_part", "part": part, "pos": [0, 160_020_000], "refdes": "U101" });
    let r = ask(&mut host, Request::Execute { commands: vec![amp], verbose: false }).unwrap();
    let id = &r["components"][0]["id"];
    let unit = json!({ "command": "place_unit", "component": id, "unit": 1, "pos": [50_800_000, 160_020_000] });
    let r = ask(&mut host, Request::Execute { commands: vec![unit], verbose: false }).unwrap();
    assert_eq!(r["components"][0]["symbols"].as_array().unwrap().len(), 2, "the unit's component: {r}");
    let n = ask(&mut host, Request::Netlist(NetlistRequest::default())).unwrap();
    let open: Vec<&str> = n["unconnected_pins"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
    assert!(open.contains(&"U101.7"), "unit B's output by its pad: {open:?}");
    let project = host.document().project();
    let places: std::collections::HashSet<_> =
        open.iter().map(|p| editor_core::query::find_pin(project, p, None).unwrap()).collect();
    assert_eq!(places.len(), open.len());
}
