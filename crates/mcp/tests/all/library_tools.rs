//! The library tools on the headless host: a part from a "datasheet", start to finish.

use mcp::headless::HeadlessHost;
use mcp::host::Host;
use mcp::library::LibraryRequest;
use mcp::{Call, Reply, Request, handle};
use model::Id;
use serde_json::{Value, json};
use view::Document;

fn ask(host: &mut HeadlessHost, request: Request) -> Result<Reply, String> {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    handle(Call::new(request, tx), host);
    rx.try_recv().expect("answered at once")
}

fn lib(host: &mut HeadlessHost, request: LibraryRequest) -> Result<Value, String> {
    match ask(host, Request::Library(request))? {
        Reply::Json(v) => Ok(v),
        Reply::Png(_) => panic!("expected JSON"),
    }
}

fn edit(host: &mut HeadlessHost, upsert: Value, delete: &[&str]) -> Result<Value, String> {
    let upsert = upsert.as_array().cloned().unwrap_or_default();
    let delete = delete.iter().map(|s| s.to_string()).collect();
    lib(host, LibraryRequest::Edit { library: "Driver".into(), upsert, delete })
}

fn get(host: &mut HeadlessHost, item: &str) -> Value {
    let v = lib(host, LibraryRequest::Get { library: "Driver".into(), items: vec![item.into()] }).unwrap();
    v["items"][0].clone()
}

const MM: i64 = 1_000_000;

/// A three pin driver: symbol, SOT-23 footprint and the part, written the way an agent
/// would (no ids, references by name).
/// The driver's SOT-23 pinout: pad 1 IN, 2 GND, 3 OUT.
fn sot_pinout() -> Value {
    json!([{ "pad": "1", "pin": "IN" }, { "pad": "2", "pin": "GND" }, { "pad": "3", "pin": "OUT" }])
}

fn driver() -> Value {
    json!([
        {
            "type": "lib_part",
            "name": "DRV1",
            "description": "Low side driver",
            "units": [{ "symbol": "DRV" }],
            "variants": [{ "footprint": "SOT-23", "name": "DRV1-SOT", "connections": sot_pinout() }]
        },
        {
            "type": "lib_symbol",
            "name": "DRV",
            "graphics": [{ "type": "rect", "a": [-3 * MM, -3 * MM], "b": [3 * MM, 3 * MM], "width": 254000, "fill": true }],
            "texts": [{ "text": "${REF}", "pos": [0, 4 * MM], "size": 1270000 }],
            "pins": [
                { "name": "IN", "pos": [-5_080_000, 0], "direction": 0, "kind": "input" },
                { "name": "OUT", "pos": [5_080_000, 0], "direction": 180, "kind": "open_collector" },
                { "name": "GND", "pos": [0, -5_080_000], "direction": 90, "kind": "power_in" }
            ]
        },
        {
            "type": "lib_footprint",
            "name": "SOT-23",
            "pads": [
                { "name": "1", "pos": [-950_000, -MM], "size": [600_000, 700_000], "shape": { "type": "rect" }, "kind": { "type": "smd" } },
                { "name": "2", "pos": [950_000, -MM], "size": [600_000, 700_000], "shape": { "type": "rect" }, "kind": { "type": "smd" } },
                { "name": "3", "pos": [0, MM], "size": [600_000, 700_000], "shape": { "type": "rect" }, "kind": { "type": "smd" } }
            ]
        }
    ])
}

#[test]
fn part_from_a_datasheet() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Driver.pcblib");
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));

    let created = lib(&mut host, LibraryRequest::Create { name: "Driver".into(), path: Some(file.clone()) }).unwrap();
    assert_eq!(created["name"], "Driver");
    assert!(file.exists(), "saved right away");
    let again = lib(&mut host, LibraryRequest::Create { name: "Driver".into(), path: None });
    assert!(again.unwrap_err().contains("already open"));

    // Parts come after what they use, whatever the order given.
    let reply = edit(&mut host, driver(), &[]).unwrap();
    assert_eq!(reply["added"], json!(["symbol:DRV", "footprint:SOT-23", "part:DRV1"]), "{reply}");
    let variant = &reply["parts"][0]["variants"][0];
    assert_eq!(variant["connected_pads"], "3 of 3", "{reply}");
    assert_eq!(variant["pins_without_pad"], json!([]));

    let part = get(&mut host, "part:DRV1");
    assert_eq!(part["type"], "lib_part");
    assert_eq!(part["default_value"], "DRV1", "defaults to the name");
    assert_eq!(part["prefix"], "U");
    let symbol = get(&mut host, "symbol:DRV");
    assert_eq!(symbol["pins"][0]["length"], 2_540_000, "default pin length");
    assert_eq!(symbol["texts"][0]["text"].get("bold"), None, "symbol texts are regular");

    // Updating by name keeps pad and pin ids, so the part's mapping stays valid.
    let pad_ids = |fp: &Value| fp["pads"].as_array().unwrap().iter().map(|p| p["id"].clone()).collect::<Vec<_>>();
    let before = pad_ids(&get(&mut host, "footprint:SOT-23"));
    let mut bigger = driver()[2].clone();
    for pad in bigger["pads"].as_array_mut().unwrap() {
        pad["size"] = json!([700_000, 900_000]);
    }
    let reply = edit(&mut host, json!([bigger]), &[]).unwrap();
    assert_eq!(reply["updated"], json!(["footprint:SOT-23"]));
    let fp = get(&mut host, "footprint:SOT-23");
    assert_eq!(pad_ids(&fp), before);
    assert_eq!(fp["pads"][0]["size"], json!([700_000, 900_000]));
    // Fields left out keep their value.
    edit(&mut host, json!([{ "type": "lib_part", "name": "DRV1", "description": "Sink driver" }]), &[]).unwrap();
    let part = get(&mut host, "part:DRV1");
    assert_eq!(part["description"], "Sink driver");
    assert_eq!(part["variants"][0]["connections"].as_array().unwrap().len(), 3);

    // Explicit connections by pad name and pin name; a second package.
    let sot_variant = part["variants"][0]["id"].clone();
    let reply = edit(
        &mut host,
        json!([
            { "type": "lib_footprint", "name": "TO-92", "pads": [
                { "name": "1", "pos": [-1_270_000, 0], "size": [1_300_000, 1_300_000], "shape": { "type": "rect" }, "kind": { "type": "through_hole", "drill": [750_000, 750_000] } },
                { "name": "2", "pos": [0, 0], "size": [1_300_000, 1_300_000], "shape": { "type": "oval" }, "kind": { "type": "through_hole", "drill": [750_000, 750_000] } },
                { "name": "3", "pos": [1_270_000, 0], "size": [1_300_000, 1_300_000], "shape": { "type": "oval" }, "kind": { "type": "through_hole", "drill": [750_000, 750_000] } }
            ] },
            { "type": "lib_part", "name": "DRV1", "variants": [
                { "footprint": "SOT-23", "name": "DRV1-SOT", "connections": sot_pinout() },
                { "footprint": "TO-92", "connections": [
                    { "pad": "1", "pin": "OUT" }, { "pad": "2", "pin": "GND" }, { "pad": 3, "pin": "IN" }
                ] }
            ] }
        ]),
        &[],
    )
    .unwrap();
    let variants = &reply["parts"][0]["variants"];
    assert_eq!(variants[1]["name"], "TO-92", "named after the footprint");
    assert_eq!(variants[1]["connected_pads"], "3 of 3");
    let part = get(&mut host, "part:DRV1");
    assert_eq!(part["variants"][0]["id"], sot_variant, "variant id kept by name");

    // Refused, and nothing changes: unknown references, deleting what a part uses.
    let revision = host.session.libraries[1].doc.doc.revision;
    let err = edit(
        &mut host,
        json!([{ "type": "lib_part", "name": "DRV2", "units": [{ "symbol": "DRV" }], "variants": [{ "footprint": "SOT-99" }] }]),
        &[],
    )
    .unwrap_err();
    assert!(err.contains("no footprint \"SOT-99\""), "{err}");
    let err = edit(&mut host, json!([]), &["footprint:TO-92"]).unwrap_err();
    assert!(err.contains("nothing was changed") && err.contains("missing footprint"), "{err}");
    let err = edit(&mut host, json!([]), &["DRV"]).unwrap_err();
    assert!(err.contains("references missing symbol"), "the part uses it: {err}");
    let err =
        edit(&mut host, json!([{ "type": "lib_symbol", "name": "X", "pins": [{ "name": "A" }] }]), &[]).unwrap_err();
    assert!(err.contains("missing field"), "{err}");
    // Pins have unique names and no numbers.
    let pin = |name: &str| json!({ "name": name, "pos": [0, 0], "direction": 0 });
    let err =
        edit(&mut host, json!([{ "type": "lib_symbol", "name": "X", "pins": [pin("A"), pin("A")] }]), &[]).unwrap_err();
    assert!(err.contains("two pins named \"A\""), "{err}");
    let mut numbered = pin("A");
    numbered["number"] = json!("1");
    let err = edit(&mut host, json!([{ "type": "lib_symbol", "name": "X", "pins": [numbered] }]), &[]).unwrap_err();
    assert!(err.contains("no \"number\""), "{err}");
    assert_eq!(host.session.libraries[1].doc.doc.revision, revision);

    // Deleting a variant's footprint together with the variant works.
    let reply = edit(
        &mut host,
        json!([{ "type": "lib_part", "name": "DRV1", "variants": [{ "footprint": "SOT-23", "name": "DRV1-SOT" }] }]),
        &["footprint:TO-92"],
    )
    .unwrap();
    assert_eq!(reply["deleted"], json!(["footprint:TO-92"]));

    // Look at it.
    for item in ["DRV", "footprint:SOT-23", "part:DRV1"] {
        let png = ask(
            &mut host,
            Request::Library(LibraryRequest::Render {
                library: "Driver".into(),
                item: item.into(),
                width: 300,
                height: 300,
            }),
        );
        match png {
            Ok(Reply::Png(png)) => assert_eq!(&png[1..4], b"PNG"),
            other => panic!("{item}: expected a PNG, got {other:?}"),
        }
    }

    // Save, reload, use it in the project.
    let saved = lib(&mut host, LibraryRequest::Save { library: "Driver".into(), path: None }).unwrap();
    assert_eq!(saved["library"], "Driver");
    let reloaded = model::io::load_library(&file).unwrap();
    assert_eq!(reloaded.parts.len(), 1);
    assert_eq!(reloaded.validate(), Vec::<String>::new());
    let listed = lib(&mut host, LibraryRequest::List).unwrap();
    let names: Vec<&str> =
        listed["libraries"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Project Library", "Built-in", "Driver"]);
    assert_eq!(listed["libraries"][0]["kind"], "project");
    assert_eq!(listed["libraries"][2]["modified"], false);

    let part_id: Id = serde_json::from_value(get(&mut host, "part:DRV1")["id"].clone()).unwrap();
    ask(&mut host, Request::ImportParts { parts: vec![part_id] }).unwrap();
    assert!(host.session.project.doc.project().library.parts.contains(part_id), "ready to place");

    // Opening the open file again finds the same library; a copy of it is refused.
    let opened = lib(&mut host, LibraryRequest::Open { path: file.clone() }).unwrap();
    assert_eq!(opened["name"], "Driver");
    let copy = dir.path().join("Copy.pcblib");
    std::fs::copy(&file, &copy).unwrap();
    let err = lib(&mut host, LibraryRequest::Open { path: copy }).unwrap_err();
    assert!(err.contains("keeps its id"), "{err}");
    assert_eq!(host.session.libraries.len(), 2);
}

fn kinds(host: &mut HeadlessHost) -> Vec<(String, String)> {
    let listed = lib(host, LibraryRequest::List).unwrap();
    let name = |l: &Value| l["name"].as_str().or(l["path"].as_str()).unwrap_or_default().to_string();
    listed["libraries"].as_array().unwrap().iter().map(|l| (name(l), l["kind"].as_str().unwrap().to_string())).collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

#[test]
fn libraries_belong_to_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().join("amp");
    let mut doc = Document::new(model::Project::new("amp"));
    doc.save_as(&project_dir).unwrap();
    let mut host = HeadlessHost::new(doc);

    // Created next to the project and added to it, as an undoable edit.
    lib(&mut host, LibraryRequest::Create { name: "Mine".into(), path: None }).unwrap();
    let mine = project_dir.join("Mine.pcblib");
    assert!(mine.exists());
    assert_eq!(host.session.project.doc.project().libraries, std::slice::from_ref(&mine));
    assert_eq!(
        kinds(&mut host),
        pairs(&[("Project Library", "project"), ("Built-in", "built_in"), ("Mine", "external")])
    );
    assert!(host.session.project.doc.is_modified());

    // Undo drops it (the next request syncs), redo brings it back.
    ask(&mut host, Request::Undo).unwrap();
    assert_eq!(kinds(&mut host), pairs(&[("Project Library", "project"), ("Built-in", "built_in")]));
    ask(&mut host, Request::Redo).unwrap();
    assert_eq!(
        kinds(&mut host),
        pairs(&[("Project Library", "project"), ("Built-in", "built_in"), ("Mine", "external")])
    );

    // Save as: the project follows the file.
    let other = dir.path().join("libs").join("Other.pcblib");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    lib(&mut host, LibraryRequest::Save { library: "Mine".into(), path: Some(other.clone()) }).unwrap();
    assert_eq!(host.session.project.doc.project().libraries, std::slice::from_ref(&other));
    host.session.project.doc.save().unwrap();
    let text = std::fs::read_to_string(project_dir.join("project.pcbproj")).unwrap();
    assert!(text.contains(r#""libraries": ["../libs/Other.pcblib"]"#), "{text}");

    // Unsaved edits block removal unless discarded.
    lib(
        &mut host,
        LibraryRequest::Edit { library: "Other".into(), upsert: driver().as_array().unwrap().clone(), delete: vec![] },
    )
    .unwrap();
    let err = lib(&mut host, LibraryRequest::Remove { library: "Other".into(), discard: false }).unwrap_err();
    assert!(err.contains("unsaved changes"), "{err}");
    lib(&mut host, LibraryRequest::Remove { library: "Other".into(), discard: true }).unwrap();
    assert!(host.session.project.doc.project().libraries.is_empty());
    assert!(lib(&mut host, LibraryRequest::Remove { library: "Built-in".into(), discard: false }).is_err());

    // A listed file that is gone: the project still opens, the library is reported missing.
    lib(&mut host, LibraryRequest::Open { path: "../libs/Other.pcblib".into() }).unwrap();
    host.session.project.doc.save().unwrap();
    std::fs::remove_file(&other).unwrap();
    let mut host = HeadlessHost::new(Document::open(&project_dir).unwrap());
    assert_eq!(
        kinds(&mut host),
        pairs(&[("Project Library", "project"), ("Built-in", "built_in"), (other.to_str().unwrap(), "missing")])
    );
}

#[test]
fn without_a_project_folder_new_libraries_wait_for_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = HeadlessHost::new(Document::new(model::Project::new("untitled")));
    lib(&mut host, LibraryRequest::Create { name: "Scratch".into(), path: None }).unwrap();
    assert_eq!(
        kinds(&mut host),
        pairs(&[("Project Library", "project"), ("Built-in", "built_in"), ("Scratch", "unsaved")])
    );
    assert!(host.session.project.doc.project().libraries.is_empty());
    let file = dir.path().join("Scratch.pcblib");
    lib(&mut host, LibraryRequest::Save { library: "Scratch".into(), path: Some(file.clone()) }).unwrap();
    assert_eq!(host.session.project.doc.project().libraries, [file]);
    assert_eq!(
        kinds(&mut host),
        pairs(&[("Project Library", "project"), ("Built-in", "built_in"), ("Scratch", "external")])
    );
}

#[test]
fn the_builtin_library_is_read_only() {
    let mut host = HeadlessHost::new(Document::new(model::Project::new("p")));
    let upsert = driver().as_array().unwrap().clone();
    let err = lib(&mut host, LibraryRequest::Edit { library: "Built-in".into(), upsert, delete: vec![] }).unwrap_err();
    assert!(err.contains("read-only"), "{err}");
    let err = lib(&mut host, LibraryRequest::Save { library: "Built-in".into(), path: None }).unwrap_err();
    assert!(err.contains("can't be changed"), "{err}");
    // Its parts can still be read and used.
    let items =
        lib(&mut host, LibraryRequest::Get { library: "Built-in".into(), items: vec!["OpAmp".into()] }).unwrap();
    assert!(!items["items"].as_array().unwrap().is_empty());
}

#[test]
fn no_footprint_variants() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    lib(&mut host, LibraryRequest::Create { name: "Driver".into(), path: None }).unwrap();
    edit(&mut host, driver(), &[]).unwrap();

    // A variant without footprint keeps components off the board; it has no connections.
    let logo = |variants: Value| json!([{ "type": "lib_part", "name": "Logo", "units": [{ "symbol": "DRV" }], "variants": variants }]);
    let err = edit(&mut host, logo(json!([])), &[]).unwrap_err();
    assert!(err.contains("No footprint"), "{err}");
    let err = edit(&mut host, logo(json!([{ "connections": "in_order" }])), &[]).unwrap_err();
    assert!(err.contains("no connections"), "{err}");
    let reply = edit(&mut host, logo(json!([{}])), &[]).unwrap();
    assert_eq!(reply["parts"][0]["variants"][0], json!({ "name": "No footprint", "footprint": null }), "{reply}");
    let part = get(&mut host, "part:Logo");
    assert_eq!(part["variants"][0]["name"], "No footprint");
    assert!(part["variants"][0].get("footprint").is_none(), "{part}");
}

#[test]
fn board_parts() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    lib(&mut host, LibraryRequest::Create { name: "Driver".into(), path: None }).unwrap();
    edit(&mut host, driver(), &[]).unwrap();

    // A new part without units is refused unless `units: []` says so.
    let hole = |units: Option<Value>| {
        let mut p =
            json!({ "type": "lib_part", "name": "Hole", "prefix": "H", "variants": [{ "footprint": "SOT-23" }] });
        if let Some(u) = units {
            p["units"] = u;
        }
        json!([p])
    };
    let err = edit(&mut host, hole(None), &[]).unwrap_err();
    assert!(err.contains("units: []"), "{err}");
    edit(&mut host, hole(Some(json!([]))), &[]).unwrap();
    let part = get(&mut host, "part:Hole");
    assert_eq!(part["units"], json!([]));
    // It renders as its footprint.
    let render = LibraryRequest::Render { library: "Driver".into(), item: "part:Hole".into(), width: 200, height: 200 };
    let png = ask(&mut host, Request::Library(render));
    assert!(matches!(png, Ok(Reply::Png(_))), "{png:?}");

    // Import it, place it on the board, look at it, delete it there.
    let id: Id = part["id"].as_str().unwrap().parse().unwrap();
    ask(&mut host, Request::ImportParts { parts: vec![id] }).unwrap();
    let place = json!({ "command": "place_board_part", "part": id, "pos": [5_000_000, 5_000_000], "side": "bottom" });
    ask(&mut host, Request::Execute { commands: vec![place], verbose: false }).unwrap();
    let Reply::Json(c) = ask(&mut host, Request::Component { refdes: "H1".into() }).unwrap() else { panic!() };
    assert_eq!(c["part"]["board_part"], true, "{c}");
    assert_eq!(c["symbols"], json!([]));
    let fp = c["footprint"]["footprint"]["id"].clone();
    let delete = json!({ "command": "delete", "ids": [{ "type": "footprint", "id": fp }] });
    ask(&mut host, Request::Execute { commands: vec![delete], verbose: false }).unwrap();
    assert!(host.document().project().schematic.component_by_refdes("H1").is_none());
}

#[test]
fn categories() {
    let mut host = HeadlessHost::new(Document::new(model::Project::new("p")));
    lib(&mut host, LibraryRequest::Create { name: "Driver".into(), path: None }).unwrap();
    let mut items = driver();
    items[0]["category"] = json!("Power ");
    items[2]["category"] = json!("SMD");
    edit(&mut host, items, &[]).unwrap();
    // The listing shows them.
    let list = lib(&mut host, LibraryRequest::List).unwrap();
    let driver = list["libraries"].as_array().unwrap().iter().find(|l| l["name"] == "Driver").unwrap();
    assert_eq!(driver["parts"][0]["category"], "Power", "{driver}");
    assert!(driver["symbols"][0].get("category").is_none());
    assert_eq!(get(&mut host, "part:DRV1")["category"], "Power");
    assert_eq!(get(&mut host, "footprint:SOT-23")["category"], "SMD");
    assert!(get(&mut host, "symbol:DRV").get("category").is_none(), "empty: not written");
    // The Built-in library's parts have theirs.
    let items =
        lib(&mut host, LibraryRequest::Get { library: "Built-in".into(), items: vec!["part:LM358".into()] }).unwrap();
    assert_eq!(items["items"][0]["category"], "Analog");
}
