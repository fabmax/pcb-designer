//! straighten: straightening board tracks and schematic wires through MCP.

use editor_core::Command;
use editor_core::straighten::StraightenOptions;
use mcp::headless::HeadlessHost;
use mcp::host::ViewSpec;
use mcp::{Call, Reply, Request, handle};
use model::*;
use serde_json::Value;
use view::{Document, ViewKind};

fn ask(host: &mut HeadlessHost, request: Request) -> Result<Value, String> {
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    handle(Call { request, reply: tx, project: None }, host);
    match rx.try_recv().expect("answered at once")? {
        Reply::Json(v) => Ok(v),
        Reply::Png(_) => panic!("expected JSON"),
    }
}

#[test]
fn straighten_by_ids_and_options_with_single_undo() {
    let mut doc = Document::new(Project::new("T"));
    // Main 45° path + dangling stub + outer 90° corner track.
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![Point::mm(0.0, 5.0), Point::mm(5.0, 5.0), Point::mm(10.0, 0.0)],
        width: Some(mm(0.25)),
        mids: Vec::new(),
    })
    .unwrap();
    let cs_stub = doc
        .execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![Point::mm(5.0, 5.0), Point::mm(9.0, 5.0)],
            width: Some(mm(0.25)),
            mids: Vec::new(),
        })
        .unwrap();
    let stub = cs_stub.ids().find(|id| matches!(id, ObjectId::Track(_))).unwrap();
    let cs_corner = doc
        .execute(Command::AddTrack {
            layer: LayerId::TOP_COPPER,
            points: vec![Point::mm(0.0, 10.0), Point::mm(10.0, 10.0), Point::mm(10.0, 2.0)],
            width: Some(mm(0.25)),
            mids: Vec::new(),
        })
        .unwrap();
    let corner = cs_corner.ids().find(|id| matches!(id, ObjectId::Track(_))).unwrap();

    let mut host = HeadlessHost::new(doc);

    // With remove_stubs = false and chamfer_corners = false: nothing changes.
    let r = ask(
        &mut host,
        Request::Straighten {
            ids: Some(vec![stub, corner]),
            view: None,
            rect: None,
            crossing: false,
            options: StraightenOptions { remove_stubs: false, remove_loops: true, chamfer_corners: false },
        },
    )
    .unwrap();
    assert_eq!(r["changed"], false, "{r}");
    assert_eq!(host.session.project.doc.project().board.tracks.len(), 5);

    // With everything on: trims the stub and chamfers the 90° corner in one undo step.
    let r = ask(
        &mut host,
        Request::Straighten {
            ids: Some(vec![stub, corner]),
            view: None,
            rect: None,
            crossing: false,
            options: StraightenOptions::ALL,
        },
    )
    .unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(r["rerouted_tracks"], 1, "{r}");
    assert_eq!(r["trimmed"].as_array().unwrap().len(), 1, "{r}");
    // 2 (main) + 0 (stub removed) + 2 (full-leg 45° chamfer of the 10×8 corner) = 4 tracks.
    assert_eq!(host.session.project.doc.project().board.tracks.len(), 4);
    assert!(
        host.session
            .project
            .doc
            .project()
            .board
            .tracks
            .get(match stub {
                ObjectId::Track(id) => id,
                _ => unreachable!(),
            })
            .is_none()
    );

    host.session.project.doc.undo().unwrap();
    assert!(
        host.session
            .project
            .doc
            .project()
            .board
            .tracks
            .get(match stub {
                ObjectId::Track(id) => id,
                _ => unreachable!(),
            })
            .is_some()
    );
}

#[test]
fn straighten_view_rect_and_schematic() {
    let mut doc = Document::new(Project::new("T"));
    // Two 90° board tracks: one inside [0..10, 0..10], one at [20..30, 0..10].
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![Point::mm(0.0, 8.0), Point::mm(8.0, 8.0), Point::mm(8.0, 0.0)],
        width: Some(mm(0.25)),
        mids: Vec::new(),
    })
    .unwrap();
    doc.execute(Command::AddTrack {
        layer: LayerId::TOP_COPPER,
        points: vec![Point::mm(20.0, 8.0), Point::mm(28.0, 8.0), Point::mm(28.0, 0.0)],
        width: Some(mm(0.25)),
        mids: Vec::new(),
    })
    .unwrap();
    // Slanted schematic wire.
    doc.execute(Command::AddWire { sheet: None, points: vec![Point::mm(0.0, 0.0), Point::mm(10.16, 5.08)] }).unwrap();

    let mut host = HeadlessHost::new(doc);

    // Rect covering only the first board track.
    let r = ask(
        &mut host,
        Request::Straighten {
            ids: None,
            view: Some(ViewSpec { kind: ViewKind::Board, sheet: None }),
            rect: Some(Rect::from_points(Point::mm(-1.0, -1.0), Point::mm(10.0, 10.0))),
            crossing: false,
            options: StraightenOptions::ALL,
        },
    )
    .unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(r["rerouted_tracks"], 1, "{r}");

    // Whole board cleans the remaining second track.
    let r = ask(
        &mut host,
        Request::Straighten {
            ids: None,
            view: Some(ViewSpec { kind: ViewKind::Board, sheet: None }),
            rect: None,
            crossing: false,
            options: StraightenOptions::ALL,
        },
    )
    .unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(r["rerouted_tracks"], 1, "{r}");

    // Schematic view straightens the slanted wire.
    let r = ask(
        &mut host,
        Request::Straighten {
            ids: None,
            view: Some(ViewSpec { kind: ViewKind::Schematic, sheet: None }),
            rect: None,
            crossing: false,
            options: StraightenOptions::ALL,
        },
    )
    .unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(r["rerouted_wires"], 1, "{r}");
    assert_eq!(host.session.project.doc.project().schematic.wires.len(), 2);

    // Neither ids nor view -> error.
    let err = ask(
        &mut host,
        Request::Straighten { ids: None, view: None, rect: None, crossing: false, options: StraightenOptions::ALL },
    )
    .unwrap_err();
    assert!(err.contains("ids") && err.contains("view"), "{err}");
}
