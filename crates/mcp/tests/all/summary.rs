//! What tool calls are about, in a few words.

use std::sync::{Arc, mpsc};

use mcp::server::PcbTools;
use mcp::summary::summary;
use rmcp::ServerHandler;
use serde_json::{Value, json};

const ID: &str = "0b9e3a52-6f3c-4a5e-9d53-0d5a3f1c2b11";

/// Calls of every tool with something to say. The names of tools and arguments are
/// checked against the tools' schemas, so a renamed one shows up here.
fn calls() -> Vec<(&'static str, Value, &'static str)> {
    let object = |kind: &str| json!({"type": kind, "id": ID});
    vec![
        ("get_component", json!({"refdes": "R1"}), "R1"),
        ("list_library_parts", json!({"query": "conn 01x04"}), "conn 01x04"),
        ("import_parts", json!({"parts": [ID, ID]}), "2 parts"),
        ("update_parts", json!({"parts": [ID]}), "1 part"),
        ("search_kicad", json!({"query": "lm358"}), "lm358"),
        ("search_kicad", json!({"query": "soic-8", "footprints": true}), "soic-8 (footprints)"),
        (
            "import_kicad",
            json!({"symbols": [{"symbol": "Device:R"}], "footprints": ["Package_SO:SOIC-8"]}),
            "Device:R, Package_SO:SOIC-8",
        ),
        ("search_lcsc", json!({"query": "ne555"}), "ne555"),
        ("search_lcsc", json!({"query": "ne555", "page": 2}), "ne555 (page 2)"),
        ("import_lcsc", json!({"parts": ["C25804", "C7593"]}), "C25804, C7593"),
        ("list_objects", json!({"kind": "sheet_symbol"}), "sheet symbol"),
        ("get_objects", json!({"ids": [object("track"), object("via"), object("track")]}), "2 tracks, 1 via"),
        ("get_netlist", json!({"nets": ["OUT", "/Power/IN"]}), "OUT, /Power/IN"),
        ("get_netlist", json!({"problems_only": true}), "problems"),
        ("exclude_findings", json!({"keys": ["a", "b"]}), "2 findings"),
        ("exclude_findings", json!({"keys": ["a"], "include": true}), "include 1 finding again"),
        ("tidy_up", json!({"view": "board"}), "board"),
        ("tidy_up", json!({"view": "schematic", "sheet": "/Power"}), "/Power"),
        ("tidy_up", json!({"ids": [object("wire")]}), "1 wire"),
        ("measure_clearance", json!({"a": object("pad_hole"), "b": object("track")}), "pad hole to track"),
        ("export_gerber", json!({"assembly": "jlcpcb"}), "jlcpcb"),
        ("execute", json!({"commands": [{"command": "place_part", "refdes": "U3"}]}), "place part U3"),
        ("execute", json!({"commands": [{"command": "add_junction"}]}), "add junction"),
        ("execute", json!({"commands": [{"command": "delete", "ids": [object("wire")]}]}), "delete 1 wire"),
        (
            "execute",
            json!({"commands": [{"command": "add_wire"}, {"command": "add_label", "name": "A"}, {"command": "add_wire"}]}),
            "add wire ×2, add label",
        ),
        ("get_selection", json!({"view": "board"}), "board"),
        ("set_selection", json!({"view": "board", "ids": []}), "nothing"),
        ("set_selection", json!({"view": "board", "ids": [object("footprint")]}), "1 footprint"),
        ("screenshot", json!({"target": "board"}), "board"),
        ("screenshot", json!({"target": "schematic", "parts": ["U3", "R1"]}), "schematic, U3, R1"),
        ("simulate", json!({"analysis": "Step", "signals": ["OUT", "I(D1.K)"]}), "Step, OUT, I(D1.K)"),
        ("get_spice_netlist", json!({"analysis": "Step"}), "Step"),
        ("create_library", json!({"name": "Sensors"}), "Sensors"),
        ("open_library", json!({"path": "/home/me/libs/Sensors.pcblib"}), "Sensors.pcblib"),
        ("remove_library", json!({"library": "Sensors"}), "Sensors"),
        ("get_library_items", json!({"library": "Sensors", "items": ["OpAmp"]}), "OpAmp"),
        (
            "edit_library",
            json!({"library": "Sensors", "upsert": [{"name": "BME280"}, {"name": "BME280"}], "delete": ["part:Old"]}),
            "BME280, delete part:Old",
        ),
        ("save_library", json!({"library": "Sensors"}), "Sensors"),
        ("render_library_item", json!({"library": "Sensors", "item": "symbol:BME280"}), "symbol:BME280"),
        ("import_kicad_project", json!({"path": "C:\\amp\\amp.kicad_pro"}), "amp.kicad_pro"),
        ("export_kicad_project", json!({"dir": "/tmp/amp/"}), "amp"),
        ("save_project", json!({"path": "/tmp/amp"}), "amp"),
    ]
}

/// Tools whose name says it all.
const PLAIN: &[&str] = &[
    "get_project",
    "download_kicad_libraries",
    "set_check_settings",
    "get_routing",
    "run_drc",
    "route",
    "export_schematic_pdf",
    "undo",
    "redo",
    "list_libraries",
];

#[test]
fn calls_say_what_they_are_about() {
    for (tool, args, expected) in calls() {
        assert_eq!(summary(tool, &args).as_deref(), Some(expected), "{tool} {args}");
    }
}

#[test]
fn every_tool_is_covered_with_its_real_arguments() {
    let tools = PcbTools::new(mpsc::channel().0, Arc::new(|| {}));
    for (tool, args, _) in calls() {
        let schema = tools.get_tool(tool).unwrap_or_else(|| panic!("no tool {tool}")).input_schema;
        for key in args.as_object().unwrap().keys() {
            assert!(schema["properties"].get(key).is_some(), "{tool} takes no {key}");
        }
    }
    let known = |name: &str| PLAIN.contains(&name) || calls().iter().any(|(t, ..)| *t == name);
    let all = PcbTools::tool_names();
    assert!(all.len() > 30);
    for name in all {
        assert!(known(&name), "{name}: give it a summary, or list it in PLAIN");
    }
}

#[test]
fn unfinished_long_and_odd_arguments_are_fine() {
    for (tool, ..) in calls() {
        for args in [json!({}), json!(null), json!({"commands": [{}], "ids": null, "query": ""})] {
            assert_eq!(summary(tool, &args).filter(|s| s.trim().is_empty()), None, "{tool} {args}");
        }
    }
    let parts: Vec<_> = (1..=8).map(|i| format!("C{i}")).collect();
    assert_eq!(summary("import_lcsc", &json!({"parts": parts})).unwrap(), "C1, C2, C3, C4, C5, C6 +2");
    let long = summary("search_kicad", &json!({"query": format!("a\nb {}", "ü".repeat(100))})).unwrap();
    assert!(long.starts_with("a b ü") && long.ends_with('…') && long.chars().count() == 61, "{long}");
}
