//! Real MCP client ↔ HTTP server ↔ headless host round trips.

use std::sync::Arc;

use base64::Engine;
use mcp::headless::HeadlessHost;
use mcp::{McpServer, handle};
use model::Project;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult, ClientConfig, ContentBlock};
use rmcp::transport::StreamableHttpClientTransport;
use serde_json::{Value, json};
use view::Document;

fn args(v: Value) -> serde_json::Map<String, Value> {
    v.as_object().cloned().expect("object")
}

fn text(r: &CallToolResult) -> String {
    match r.content.first() {
        Some(ContentBlock::Text(t)) => t.text.clone(),
        other => panic!("expected text content, got {other:?}"),
    }
}

fn ok_json(r: CallToolResult) -> Value {
    assert_ne!(r.is_error, Some(true), "tool failed: {}", text(&r));
    serde_json::from_str(&text(&r)).expect("json result")
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_session() {
    let (mut server, calls) = McpServer::start(0, "", Arc::new(|| {})).expect("server starts");
    // The "application": owns the document and answers calls on its own thread.
    let app = std::thread::spawn(move || {
        let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
        host.kicad.use_installed = false;
        while let Ok(call) = calls.recv() {
            handle(call, &mut host);
        }
        host.session.project.doc.project().clone()
    });

    let transport = StreamableHttpClientTransport::from_uri(server.url());
    let client = ClientConfig::default().serve(transport).await.expect("client connects");
    let call = |name: &'static str, a: Value| {
        let client = &client;
        async move {
            let mut p = CallToolRequestParams::new(name);
            if !a.is_null() {
                p = p.with_arguments(args(a));
            }
            client.call_tool(p).await.expect("call succeeds at protocol level")
        }
    };

    // Tools and their schemas.
    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    // Places on the schematic can be pins; the board's are points.
    let execute = tools.iter().find(|t| t.name == "execute").unwrap();
    let schema = serde_json::to_value(&execute.input_schema).unwrap();
    let variants = schema["$defs"]["Command"]["oneOf"].as_array().expect("commands with their schemas");
    let props = |c: &str| &variants.iter().find(|v| v["properties"]["command"]["const"] == c).unwrap()["properties"];
    let place = json!({ "$ref": "#/$defs/SchematicPlace" });
    assert!(schema["$defs"]["SchematicPlace"]["anyOf"].is_array());
    assert_eq!(props("add_label")["pos"], place);
    assert_eq!(props("add_wire")["points"]["items"], place);
    assert_ne!(props("add_via")["pos"], place);
    // Every tool is in the documentation's list, by name.
    let docs = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/agents.md")).unwrap();
    let undocumented: Vec<&&str> = names.iter().filter(|n| !docs.contains(&format!("`{n}`"))).collect();
    assert!(undocumented.is_empty(), "tools missing from docs/agents.md: {undocumented:?}");
    for expected in [
        "get_project",
        "execute",
        "screenshot",
        "undo",
        "get_component",
        "set_selection",
        "search_kicad",
        "import_kicad",
        "get_netlist",
        "get_routing",
        "run_drc",
        "export_gerber",
        "create_library",
        "edit_library",
        "render_library_item",
        "save_library",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}: {names:?}");
    }
    let execute = tools.iter().find(|t| t.name == "execute").unwrap();
    let schema = serde_json::to_string(&execute.input_schema).unwrap();
    assert!(schema.contains("place_part") && schema.contains("add_wire"), "command schema is exposed");

    // Inspect.
    let project = ok_json(call("get_project", Value::Null).await);
    assert_eq!(project["name"], "Demo");
    assert_eq!(project["counts"]["component"], 6, "five parts and the test bench source");
    // J1's pin 3 is open on purpose.
    let j1 = ok_json(call("get_component", json!({ "refdes": "J1" })).await);
    let flagged: Vec<&Value> =
        j1["symbols"][0]["pins"].as_array().unwrap().iter().filter(|p| p["no_connect"] == true).collect();
    assert_eq!(flagged.len(), 1, "{j1}");
    assert_eq!(flagged[0]["name"], "3");

    // Libraries and project part states.
    let libs = ok_json(call("list_library_parts", Value::Null).await);
    assert_eq!(libs["libraries"][0]["library"], "Built-in");
    let states = libs["project_parts"].as_array().unwrap();
    assert!(!states.is_empty() && states.iter().all(|p| p["state"] == "UpToDate"), "{states:?}");
    // The headless host has no KiCad libraries: a clear error, not a hang.
    let r = call("search_kicad", json!({ "query": "lm358" })).await;
    assert_eq!(r.is_error, Some(true));
    assert!(text(&r).contains("KiCad"), "{}", text(&r));
    let r = call("import_kicad", json!({ "symbols": [{ "symbol": "Device:R" }] })).await;
    assert_eq!(r.is_error, Some(true));
    let r = ok_json(call("update_parts", json!({})).await);
    assert_eq!(r["updated"], 0, "nothing changed");

    // Place a resistor; its footprint follows.
    let r = ok_json(
        call(
            "execute",
            json!({ "commands": [
                { "command": "place_part", "part": model::builtin::PART_RESISTOR, "pos": [0, 50_000_000], "value": "4k7" }
            ]}),
        )
        .await,
    );
    let component = &r["components"][0];
    let refdes = component["refdes"].as_str().expect("component created").to_string();
    assert!(component["footprint"].is_string(), "footprint created by live sync");

    let info = ok_json(call("get_component", json!({ "refdes": refdes })).await);
    assert_eq!(info["symbols"][0]["pins"].as_array().unwrap().len(), 2);
    assert_eq!(info["footprint"]["pads"].as_array().unwrap().len(), 2);

    // Wire it up with labels; the netlist follows.
    let pins = info["symbols"][0]["pins"].as_array().unwrap().clone();
    let r = ok_json(
        call(
            "execute",
            json!({ "commands": [
                { "command": "add_label", "pos": pins[0]["pos"], "name": "TEST_A" },
                { "command": "add_label", "pos": pins[1]["pos"], "name": "+5V", "kind": "power" }
            ]}),
        )
        .await,
    );
    assert_eq!(r["counts"]["inserted"], json!({ "label": 2 }));
    let netlist = ok_json(call("get_netlist", Value::Null).await);
    let nets = netlist["nets"].as_array().unwrap();
    let net = |name: &str| nets.iter().find(|n| n["name"] == name).cloned();
    let a = net("/TEST_A").expect("labelled net (local labels are named by the sheet path)");
    assert_eq!(a["pins"].as_array().unwrap().len(), 1);
    assert!(a["pins"][0].as_str().unwrap().starts_with(&format!("{refdes}.")), "{a}");
    assert!(net("+5V").unwrap()["pins"].as_array().unwrap().iter().any(|p| p == &format!("{refdes}.2")));
    assert!(netlist["unconnected_pins"].is_array());
    ok_json(call("undo", Value::Null).await);

    // A bus named D[0..1]; pin 1 leaves it through an entry on a wire labelled D0.
    let pin = pins[0]["pos"].as_array().unwrap();
    let (x, y) = (pin[0].as_i64().unwrap(), pin[1].as_i64().unwrap());
    let bus_x = x - 20_320_000;
    let r = ok_json(
        call(
            "execute",
            json!({ "commands": [
                { "command": "add_bus", "points": [[bus_x, y - 10_160_000], [bus_x, y + 10_160_000]] },
                { "command": "add_label", "pos": [bus_x, y + 5_080_000], "name": "D[0..1]" },
                { "command": "add_bus_entry", "pos": [bus_x, y - 2_540_000], "dir": "up_right" },
                { "command": "add_wire", "points": [[bus_x + 2_540_000, y], [x, y]] },
                { "command": "add_label", "pos": [x, y], "name": "D0" }
            ]}),
        )
        .await,
    );
    assert_eq!(r["counts"]["inserted"], json!({ "bus_wire": 1, "label": 2, "bus_entry": 1, "wire": 1 }));
    let netlist = ok_json(call("get_netlist", Value::Null).await);
    let bus = &netlist["buses"][0];
    assert_eq!(bus["name"], "D[0..1]", "{netlist}");
    assert_eq!(bus["members"][0]["net"], "/D0");
    assert_eq!(bus["members"][0]["pins"][0], format!("{refdes}.1"));
    assert_eq!(bus["members"][1]["net"], Value::Null);
    // Only the new resistor's other end is open.
    let problems: Vec<&str> =
        netlist["problems"].as_array().unwrap().iter().map(|p| p["message"].as_str().unwrap()).collect();
    assert_eq!(problems, [format!("Unconnected pin {refdes}-2")], "{netlist}");
    ok_json(call("undo", Value::Null).await);

    // The demo board is partly routed; route one ratsnest line with a track.
    let routing = ok_json(call("get_routing", Value::Null).await);
    let lines = routing["unrouted"].as_array().unwrap().clone();
    assert!(!lines.is_empty() && routing["fully_routed"] == false);
    let len = |l: &Value| {
        let (a, b) = (&l["from"], &l["to"]);
        let d = |i: usize| a[i].as_f64().unwrap() - b[i].as_f64().unwrap();
        (d(0).powi(2) + d(1).powi(2)).sqrt()
    };
    let line = lines.iter().filter(|l| l["net"] == "GND").min_by(|a, b| len(a).total_cmp(&len(b))).unwrap();
    ok_json(
        call(
            "execute",
            json!({ "commands": [{ "command": "add_track", "layer": 0, "points": [line["from"], line["to"]] }] }),
        )
        .await,
    );
    let after = ok_json(call("get_routing", Value::Null).await);
    assert_eq!(after["unrouted"].as_array().unwrap().len(), lines.len() - 1, "{after}");
    assert!(after["shorts"].as_array().unwrap().is_empty());
    let drc = ok_json(call("run_drc", json!({ "limit": 3 })).await);
    assert_eq!(drc["by_kind"]["Unrouted"], lines.len() - 1, "{drc}");
    assert!(drc["violations"].as_array().unwrap().len() <= 3 && drc["clean"] == false);
    ok_json(call("undo", Value::Null).await);

    // Arc segments, rounded corners and a blind via (rejected on two layers).
    let r = ok_json(
        call(
            "execute",
            json!({ "commands": [
                { "command": "add_track", "layer": 0, "points": [[0, 0], [5_000_000, 0], [7_000_000, 2_000_000]],
                  "mids": [null, [6_200_000, 600_000]] },
                { "command": "add_track", "layer": 0, "points": [[0, 10_000_000], [10_000_000, 10_000_000], [10_000_000, 20_000_000]] }
            ], "verbose": true }),
        )
        .await,
    );
    let tracks: Vec<Value> = r["created"].as_array().unwrap().iter().skip(2).cloned().collect();
    let ids: Vec<Value> = tracks.iter().map(|t| t["id"].clone()).collect();
    let r = ok_json(
        call("execute", json!({ "commands": [{ "command": "round_corners", "tracks": ids, "radius": 1_000_000 }] }))
            .await,
    );
    assert_eq!(r["executed"], 1, "{r}");
    let r = call("execute", json!({ "commands": [{ "command": "add_via", "pos": [0, 0], "span": [0, 1] }] })).await;
    assert_eq!(r.is_error, Some(true), "no inner layer 1 on the demo board");
    for _ in 0..2 {
        ok_json(call("undo", Value::Null).await);
    }

    // A failing batch changes nothing.
    let r = call(
        "execute",
        json!({ "commands": [
            { "command": "add_wire", "points": [[0, 0], [10_000_000, 0]] },
            { "command": "delete", "ids": [{ "type": "wire", "id": "00000000-0000-0000-0000-000000000001" }] }
        ]}),
    )
    .await;
    assert_eq!(r.is_error, Some(true));
    assert!(text(&r).contains("command 2 of 2 failed"), "{}", text(&r));
    let project = ok_json(call("get_project", Value::Null).await);
    assert_eq!(project["counts"]["wire"], 13, "first command was rolled back");

    // Select, screenshot, undo.
    let sym = info["symbols"][0]["symbol"]["id"].clone();
    let sel =
        ok_json(call("set_selection", json!({ "view": "schematic", "ids": [{ "type": "symbol", "id": sym }] })).await);
    assert_eq!(sel["selected"], 1);
    let shot = call("screenshot", json!({ "target": "schematic", "width": 400, "height": 300 })).await;
    match shot.content.first() {
        Some(ContentBlock::Image(img)) => {
            let png = base64::engine::general_purpose::STANDARD.decode(&img.data).unwrap();
            assert_eq!(&png[1..4], b"PNG");
        }
        _ => panic!("expected an image: {shot:?}"),
    }
    let window = call("screenshot", json!({ "target": "window" })).await;
    assert_eq!(window.is_error, Some(true), "headless host has no window");

    // Sheets: add one by parent path, draw on it by name, address it by path.
    let r = ok_json(
        call(
            "execute",
            json!({ "commands": [
                { "command": "add_sheet", "parent": "/", "name": "Power", "pos": [100_000_000, 0] },
                { "command": "add_wire", "sheet": "Power", "points": [[0, 0], [5_080_000, 0]] }
            ], "verbose": true }),
        )
        .await,
    );
    let wire = r["changes"]["inserted"].as_array().unwrap().iter().find(|i| i["type"] == "wire").unwrap().clone();
    let project = ok_json(call("get_project", Value::Null).await);
    let paths: Vec<&str> = project["sheets"].as_array().unwrap().iter().map(|s| s["path"].as_str().unwrap()).collect();
    assert!(paths.contains(&"/Power"), "{paths:?}");
    let r = call("set_selection", json!({ "view": "schematic", "ids": [wire] })).await;
    assert_eq!(r.is_error, Some(true), "the wire is not on the root sheet");
    assert!(text(&r).contains("/Power"), "{}", text(&r));
    let sel = ok_json(call("set_selection", json!({ "view": "schematic", "sheet": "/Power", "ids": [wire] })).await);
    assert_eq!(sel["selected"], 1);
    let got = ok_json(call("get_selection", json!({ "view": "schematic", "sheet": "Power" })).await);
    assert_eq!(got.as_array().unwrap().len(), 1);
    let shot =
        call("screenshot", json!({ "target": "schematic", "sheet": "/Power", "width": 200, "height": 200 })).await;
    assert!(matches!(shot.content.first(), Some(ContentBlock::Image(_))), "{shot:?}");
    let r = call("screenshot", json!({ "target": "schematic", "sheet": "Nope" })).await;
    assert_eq!(r.is_error, Some(true));
    assert!(text(&r).contains("no sheet"), "{}", text(&r));
    ok_json(call("undo", Value::Null).await);

    let r = ok_json(call("undo", Value::Null).await);
    assert_eq!(r["undone"], "Place part");

    client.cancel().await.unwrap();
    server.stop();
    drop(server);
    let final_project: Project = app.join().unwrap();
    assert!(final_project.schematic.component_by_refdes(&refdes).is_none(), "undo removed the part");
    assert_eq!(final_project.schematic.components.len(), 6);
}

/// Status line of a raw MCP `initialize` POST with the given `Host` and optional `Origin`.
fn raw_initialize(port: u16, query: &str, host: &str, origin: Option<&str>) -> String {
    use std::io::{Read, Write};
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
    let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
    let request = format!(
        "POST /mcp{query} HTTP/1.1\r\nHost: {host}\r\n{origin}Content-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response.lines().next().unwrap_or_default().to_string()
}

#[test]
fn browser_origins_and_foreign_hosts_are_rejected() {
    let (server, _calls) = McpServer::start(0, "", Arc::new(|| {})).expect("server starts");
    let port = server.addr().port();
    let local = format!("127.0.0.1:{port}");
    let ok = raw_initialize(port, "", &local, None);
    assert!(ok.contains(" 200"), "local client accepted: {ok}");
    let web = raw_initialize(port, "", &local, Some("https://evil.example.com"));
    assert!(web.contains(" 403"), "web origin rejected: {web}");
    let rebinding = raw_initialize(port, "", "evil.example.com", None);
    assert!(rebinding.contains(" 403"), "foreign Host rejected: {rebinding}");
}

#[test]
fn requests_need_the_token() {
    let (server, _calls) = McpServer::start(0, "s3cret", Arc::new(|| {})).expect("server starts");
    let port = server.addr().port();
    let host = format!("127.0.0.1:{port}");
    assert!(server.url().ends_with("/mcp?token=s3cret"), "{}", server.url());
    for wrong in ["", "?token=", "?token=s3creT", "?token=s3cret1", "?x=s3cret"] {
        let r = raw_initialize(port, wrong, &host, None);
        assert!(r.contains(" 403"), "{wrong:?}: {r}");
    }
    for right in ["?token=s3cret", "?x=1&token=s3cret"] {
        let r = raw_initialize(port, right, &host, None);
        assert!(r.contains(" 200"), "{right:?}: {r}");
    }
}

/// A connection with the project header belongs to that project; the argument still says
/// more.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_can_belong_to_a_project() {
    use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
    let (mut server, calls) = McpServer::start(0, "abc", Arc::new(|| {})).expect("server starts");
    let app = std::thread::spawn(move || {
        let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
        let mut projects = Vec::new();
        while let Ok(call) = calls.recv() {
            projects.push((call.project.clone(), call.bound));
            handle(call, &mut host);
        }
        projects
    });
    let headers = [(mcp::PROJECT_HEADER.parse().unwrap(), "7".parse().unwrap())].into_iter().collect();
    let config = StreamableHttpClientTransportConfig::with_uri(server.url()).custom_headers(headers);
    let client = ClientConfig::default().serve(StreamableHttpClientTransport::from_config(config)).await.unwrap();
    for project in [json!({}), json!({"project": "amp"})] {
        let p = CallToolRequestParams::new("get_project").with_arguments(args(project));
        ok_json(client.call_tool(p).await.unwrap());
    }
    client.cancel().await.unwrap();
    server.stop();
    assert_eq!(app.join().unwrap(), [(None, Some(7)), (Some("amp".into()), Some(7))]);
}

/// A host without a window draws the views only when an agent asks for a picture.
#[test]
fn the_headless_host_draws_views_only_for_screenshots() {
    use mcp::Host;
    let mut host = mcp::headless::HeadlessHost::new(view::Document::new(view::demo::demo_project()));
    let pos = model::Point::mm(1.0, 0.0);
    host.document_mut().execute(editor_core::Command::AddJunction { sheet: None, pos }).unwrap();
    host.document_mut().update_connectivity(false);
    assert!(!host.views.is_drawn());
    if host.render_view(view::ViewId::Board, mcp::host::ViewArea::All, 64, 64).is_ok() {
        assert!(host.views.is_drawn());
    }
}

/// The app's server takes a `project` argument on every tool, and passes it on with the
/// call (the app routes it to that project's window).
#[tokio::test(flavor = "multi_thread")]
async fn calls_name_their_project() {
    let (mut server, calls) = McpServer::start(0, "", Arc::new(|| {})).expect("server starts");
    let app = std::thread::spawn(move || {
        let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
        let mut projects = Vec::new();
        while let Ok(call) = calls.recv() {
            projects.push(call.project.clone());
            handle(call, &mut host);
        }
        projects
    });

    let transport = StreamableHttpClientTransport::from_uri(server.url());
    let client = ClientConfig::default().serve(transport).await.expect("client connects");
    let tools = client.list_all_tools().await.unwrap();
    for tool in &tools {
        assert!(tool.input_schema["properties"].get("project").is_some(), "{} takes no project", tool.name);
    }
    for project in [json!({"project": "amp"}), json!({}), json!({"project": null})] {
        let p = CallToolRequestParams::new("get_project").with_arguments(args(project));
        let r = ok_json(client.call_tool(p).await.unwrap());
        assert!(r["name"].is_string());
    }
    // The argument is taken out before the tool sees it: tools denying unknown fields work.
    let p = CallToolRequestParams::new("get_component").with_arguments(args(json!({"project": "amp", "refdes": "R1"})));
    ok_json(client.call_tool(p).await.unwrap());

    client.cancel().await.unwrap();
    server.stop();
    assert_eq!(app.join().unwrap(), [Some("amp".into()), None, None, Some("amp".into())]);
}
