//! `export_gerber` on the headless host.

use mcp::headless::HeadlessHost;
use mcp::{Call, Reply, Request, handle};
use serde_json::Value;
use view::Document;

fn ask(host: &mut HeadlessHost, request: Request) -> Result<Value, String> {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    handle(Call::new(request, tx), host);
    match rx.try_recv().expect("answered at once")? {
        Reply::Json(v) => Ok(v),
        Reply::Png(_) => panic!("expected JSON"),
    }
}

#[test]
fn exports_into_the_project_folder() {
    let mut host = HeadlessHost::new(Document::new(view::demo::demo_project()));
    let err = ask(&mut host, Request::ExportGerber { assembly: None }).unwrap_err();
    assert!(err.contains("save the project"), "{err}");

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("demo");
    host.session.project.doc.save_as(&dir).unwrap();
    let v = ask(&mut host, Request::ExportGerber { assembly: None }).unwrap();
    let files = v["files"].as_array().unwrap();
    assert!(files.iter().any(|f| f["label"] == "Top Copper"), "{v}");
    for f in files {
        assert!(dir.join("output/gerber").join(f["name"].as_str().unwrap()).is_file());
    }
    assert!(std::path::Path::new(v["zip"].as_str().unwrap()).is_file());
    assert!(files.iter().any(|f| f["label"] == "Job File"), "{v}");
    let assembly = v["assembly"].as_array().unwrap();
    assert_eq!(assembly.len(), 2, "{v}");
    for f in assembly {
        assert!(dir.join("output/assembly").join(f["name"].as_str().unwrap()).is_file());
    }
    assert!(v["drc_violations"].as_u64().unwrap() > 0, "the demo has unrouted connections");
    assert_eq!(v["assembly_preset"], "Generic");
    // A preset given is kept (one undo step).
    let v = ask(&mut host, Request::ExportGerber { assembly: Some(model::AssemblyPreset::Jlcpcb) }).unwrap();
    assert_eq!(v["assembly_preset"], "JLCPCB");
    assert_eq!(host.session.project.doc.project().board.assembly, model::AssemblyPreset::Jlcpcb);
    let bom = v["assembly"].as_array().unwrap().iter().find(|f| f["label"] == "Bill of Materials").unwrap();
    let text = std::fs::read_to_string(dir.join("output/assembly").join(bom["name"].as_str().unwrap())).unwrap();
    assert!(text.starts_with("Comment,Designator,Footprint,LCSC Part #"), "{text}");

    // The schematic as a PDF: a page per sheet.
    let v = ask(&mut host, Request::ExportSchematicPdf).unwrap();
    assert_eq!(v["pages"], serde_json::json!(["/", "/Indicator", "/Testbench"]), "{v}");
    let pdf = std::fs::read(v["file"].as_str().unwrap()).unwrap();
    assert!(pdf.starts_with(b"%PDF-") && pdf.ends_with(b"%%EOF\n"));
    assert_eq!(pdf.windows(10).filter(|w| w == b"/Type /Pag").count(), 4, "the tree and three pages");

    // The export, read back and rendered (all files, or some).
    let some = Some(vec!["Top Copper".to_string(), "Plated Drill".into()]);
    for (layers, board) in [(None, None), (some, None), (None, Some(mcp::host::BoardAngle::Bottom))] {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        handle(Call::new(Request::GerberScreenshot { layers, board, width: 200, height: 150 }, tx), &mut host);
        match rx.try_recv().unwrap() {
            Ok(Reply::Png(png)) => assert!(png.starts_with(b"\x89PNG")),
            Ok(Reply::Json(v)) => panic!("expected a PNG: {v}"),
            Err(e) => panic!("{e}"),
        }
    }
    let err = ask(
        &mut host,
        Request::GerberScreenshot { layers: Some(vec!["nope".into()]), board: None, width: 64, height: 64 },
    );
    assert!(err.unwrap_err().contains("Top Copper"));
}
