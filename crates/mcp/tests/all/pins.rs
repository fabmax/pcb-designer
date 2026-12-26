//! Pins as places in execute's commands.

use mcp::headless::HeadlessHost;
use mcp::host::Host;
use mcp::{Call, Reply, Request, handle};
use model::builtin::PART_RESISTOR;
use model::{Id, Point};
use serde_json::{Value, json};
use view::Document;

fn execute(host: &mut HeadlessHost, commands: Value) -> Result<Value, String> {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    let commands = commands.as_array().unwrap().clone();
    handle(Call::new(Request::Execute { commands, verbose: false }, tx), host);
    match rx.try_recv().expect("answered at once")? {
        Reply::Json(v) => Ok(v),
        Reply::Png(_) => panic!("expected JSON"),
    }
}

/// A project with resistors R101 on the root sheet and R102 on /Sub.
fn host() -> HeadlessHost {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let commands = json!([
        { "command": "add_sheet", "name": "Sub", "pos": [100_000_000, 0] },
        { "command": "place_part", "part": PART_RESISTOR, "pos": [0, 80_010_000], "refdes": "R101" },
        { "command": "place_part", "part": PART_RESISTOR, "sheet": "Sub", "pos": [50_800_000, 50_800_000], "refdes": "R102" },
    ]);
    execute(&mut host, commands).unwrap();
    host
}

fn pin(host: &HeadlessHost, reference: &str) -> (Id, Point) {
    editor_core::query::find_pin(host.document().project(), reference, None).unwrap()
}

#[test]
fn places_can_be_pins() {
    let mut host = host();
    execute(
        &mut host,
        json!([
            { "command": "add_label", "pos": "R101.1", "name": "PIN_A" },
            { "command": "add_no_connect", "pos": "R101.2" },
            { "command": "add_wire", "points": ["R102.1", { "pin": "R102.1", "offset": [-5_080_000, 0] }] },
            { "command": "place_part", "part": PART_RESISTOR, "pos": [0, 100_330_000], "refdes": "R103" },
            { "command": "add_wire", "points": ["R103.1", [0, 120_650_000]] },
        ]),
    )
    .unwrap();
    let (root, a) = pin(&host, "R101.1");
    let (_, b) = pin(&host, "R101.2");
    let (sub, c) = pin(&host, "R102.1");
    let (_, d) = pin(&host, "R103.1");
    let s = &host.document().project().schematic;
    let label = s.labels.iter().find(|l| l.name == "PIN_A").unwrap();
    assert_eq!((label.sheet, label.pos), (root, a));
    assert!(s.no_connects.iter().any(|n| (n.sheet, n.pos) == (root, b)));
    let wire = s.wires.iter().find(|w| w.sheet == sub).expect("the wire is on its pins' sheet");
    assert_eq!((wire.a, wire.b), (c, c + Point::new(-5_080_000, 0)));
    assert!(s.wires.iter().any(|w| w.sheet == root && w.a == d), "a pin placed earlier in the batch");
}

#[test]
fn wrong_pins_are_errors_that_help() {
    let mut host = host();
    let mut fail = |command: Value| execute(&mut host, json!([command])).unwrap_err();
    let e = fail(json!({ "command": "add_no_connect", "pos": "R101.7" }));
    assert!(e.contains("no placed pin \"7\" (pins: 1, 2)"), "{e}");
    let e = fail(json!({ "command": "add_no_connect", "pos": "R999.1" }));
    assert!(e.contains("no component \"R999\""), "{e}");
    let e = fail(json!({ "command": "add_no_connect", "pos": "R101" }));
    assert!(e.contains("write reference.pin"), "{e}");
    let e = fail(json!({ "command": "add_wire", "points": ["R101.1", "R102.1"] }));
    assert!(e.contains("is on sheet /Sub, not /"), "{e}");
    let e = fail(json!({ "command": "add_label", "sheet": "/", "pos": "R102.1", "name": "A" }));
    assert!(e.contains("is on sheet /Sub, not /"), "{e}");
    let e = fail(json!({ "command": "add_wire", "points": ["R101.1", { "pin": "R101.1", "offst": [1, 0] }] }));
    assert!(e.contains("unknown field `offst`"), "{e}");
}

#[test]
fn a_name_several_units_have_needs_the_pad() {
    let mut host = host();
    let lib = model::builtin::builtin_library();
    let part = lib.parts.iter().find(|p| p.name == "LM358").unwrap().id;
    host.document_mut().execute(editor_core::Command::import_parts(&lib, &[part]).unwrap()).unwrap();
    let place = json!({ "command": "place_part", "part": part, "pos": [0, 160_020_000], "refdes": "U101" });
    execute(&mut host, json!([place])).unwrap();
    // Units that aren't placed don't count.
    let (_, out) = pin(&host, "U101.OUT");
    assert_eq!(pin(&host, "U101.1").1, out, "pad 1 is unit A's output");
    let component = host.document().project().schematic.component_by_refdes("U101").unwrap().id;
    let unit = json!({ "command": "place_unit", "component": component, "unit": 1, "pos": [50_800_000, 160_020_000] });
    execute(&mut host, json!([unit])).unwrap();
    let e = execute(&mut host, json!([{ "command": "add_no_connect", "pos": "U101.OUT" }])).unwrap_err();
    assert!(e.contains("fits several pins") && e.contains("pad 1 ") && e.contains("pad 7 "), "{e}");
    execute(&mut host, json!([{ "command": "add_no_connect", "pos": "U101.7" }])).unwrap();
}
