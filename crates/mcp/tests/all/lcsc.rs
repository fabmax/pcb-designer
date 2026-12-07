//! Agents import LCSC parts: from the cache here (filled with hand-made documents), so
//! nothing goes online; the API address can't be reached.

use easyeda::cache::Cache;
use easyeda::samples;
use mcp::headless::HeadlessHost;
use mcp::host::{Host, LcscImport, Reply};
use model::Project;
use view::Document;

fn reply(f: impl FnOnce(mcp::host::Responder)) -> Result<serde_json::Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    f(tx);
    rx.blocking_recv().unwrap().map(|r| match r {
        Reply::Json(v) => v,
        Reply::Png(_) => panic!("json expected"),
    })
}

#[test]
fn cached_parts_import_into_the_project() {
    let dir = tempfile::tempdir().unwrap();
    Cache::new(dir.path()).put(&samples::fetched("C1")).unwrap();

    let mut host = HeadlessHost::new(Document::new(Project::new("Test")));
    let job = LcscImport { codes: vec!["C1".into()], library: None };
    // No cache folder: refused.
    assert!(reply(|r| host.lcsc_import(job.clone(), r)).unwrap_err().contains("no folder"));

    host.lcsc_cache = Some(dir.path().to_path_buf());
    host.lcsc_api = Some("http://127.0.0.1:9".into());
    let imported = reply(|r| host.lcsc_import(job, r)).unwrap();
    assert_eq!(imported["library"], "LCSC import", "{imported}");
    assert_eq!(imported["parts"][0]["lcsc"], "C1", "{imported}");
    assert_eq!(imported["parts"][0]["name"], "DUAL-1", "{imported}");
    assert_eq!(imported["parts"][0]["variants"][0]["footprint"], "TEST-FP", "{imported}");
    assert_eq!(imported["in_project"], true);
    let part = host.session.project.doc.project().library.parts.iter().next().expect("the part is ready to place");
    assert_eq!(part.properties["LCSC"], "C1");
    assert_eq!(part.attribution.as_ref().unwrap().notice, samples::NOTICE);

    // Again, with a part that isn't cached: it is fetched, which fails here; C1 is updated
    // in place.
    let job = LcscImport { codes: vec!["C1".into(), "C2".into()], library: None };
    let imported = reply(|r| host.lcsc_import(job, r)).unwrap();
    assert_eq!((imported["added"].as_u64(), imported["updated"].as_u64()), (Some(0), Some(4)), "{imported}");
    let errors = imported["errors"].as_array().unwrap();
    assert!(errors.len() == 1 && errors[0].as_str().unwrap().starts_with("C2: "), "{imported}");

    // Only failures: an error.
    let job = LcscImport { codes: vec!["C3".into()], library: None };
    assert!(reply(|r| host.lcsc_import(job, r)).unwrap_err().starts_with("C3: "));
    // Searching goes online: an error here.
    assert!(reply(|r| host.lcsc_search("ne555".into(), 1, r)).is_err());
}
