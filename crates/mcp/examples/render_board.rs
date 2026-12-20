//! Render the demo board offscreen (no window needed), after running the design rule
//! check: `cargo run -p mcp --example render_board -- out.png [width height] [--light]
//! [--example NAME] [--schematic | --sheet NAME] [--show-layer NAME]…` (shows a board layer hidden by
//! default, e.g. "Top Solder Mask") [--gerber [LAYER]…]` (exports the demo into a
//! temporary folder and renders the files read back, optionally only some of them)
//! [--board3d YAW,ELEVATION[,ZOOM[,X,Y]] [--mask COLOR] [--finish NAME]] (the same as a solid board,
//! degrees and mm; with --files DIR the Gerber files there). Development aid for screenshots.

use mcp::Host;
use mcp::headless::HeadlessHost;
use view::{Document, ViewId};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| {
        let on = args.iter().any(|a| a == name);
        args.retain(|a| a != name);
        on
    };
    let light = flag("--light");
    let gerber = flag("--gerber");
    let schematic = flag("--schematic");
    let example = args.iter().position(|a| a == "--example").map(|i| {
        args.remove(i);
        let name = args.remove(i);
        view::demo::Example::parse(&name).unwrap_or_else(|| panic!("no example {name:?}"))
    });
    let sheet = args.iter().position(|a| a == "--sheet").map(|i| {
        args.remove(i);
        args.remove(i)
    });
    let mut value = |name: &str| {
        args.iter().position(|a| a == name).map(|i| {
            args.remove(i);
            args.remove(i)
        })
    };
    let board3d = value("--board3d");
    let mask = value("--mask");
    let finish = value("--finish");
    let files = value("--files");
    let mut shown = Vec::new();
    while let Some(i) = args.iter().position(|a| a == "--show-layer") {
        args.remove(i);
        shown.push(args.remove(i));
    }
    let out = args.first().cloned().unwrap_or_else(|| "board.png".into());
    let w = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(1200);
    let h = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(900);
    let project = example.unwrap_or(view::demo::Example::Led).project();
    let mut host = HeadlessHost::new(Document::new(project));
    if light {
        host.styles.theme = view::style::Theme::Light;
    }
    let report = host.session.project.doc.run_drc();
    for v in &report.violations {
        println!("{:?}: {}", v.kind, v.message);
    }
    if gerber || board3d.is_some() {
        let tmp = std::env::temp_dir().join(format!("render_board_{}", std::process::id()));
        host.session.project.doc.save_as(&tmp).expect("save");
        view::export::gerber(&mut host.session.project.doc).expect("export");
        let dir = files.map_or_else(|| view::gerber::gerber_dir(&tmp), Into::into);
        let mut gv = view::GerberView::load(&dir).expect("load");
        if let Some(at) = board3d {
            let find = |l: &str, name: &Option<String>| name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(l));
            gv.stackup.mask_color =
                model::MaskColor::ALL.into_iter().find(|c| find(c.label(), &mask)).unwrap_or_default();
            gv.stackup.finish = model::Finish::ALL.into_iter().find(|f| find(f.label(), &finish)).unwrap_or_default();
            let n: Vec<f64> = at.split(',').map(|v| v.parse().expect("a number")).collect();
            let mut camera = render::OrbitCamera::new(n[0].to_radians(), n[1].to_radians());
            let start = std::time::Instant::now();
            let scene = gv.board().expect("a board");
            println!("{} vertices in {:?}", scene.vertices.len(), start.elapsed());
            scene.fit(&mut camera, [w as f64, h as f64]);
            if let Some(zoom) = n.get(2) {
                camera.distance /= zoom;
            }
            if let [_, _, _, x, y] = n[..] {
                camera.target = [x, y, 0.0];
            }
            let theme = if light { view::style::Theme::Light } else { view::style::Theme::Dark };
            let look = view::board3d::look(&gv.stackup, theme);
            let offscreen = render::offscreen::Offscreen::new().expect("a GPU");
            offscreen.render_board(&scene, &look, &camera, w, h).save_png(&out).expect("write");
            let _ = std::fs::remove_dir_all(&tmp);
            println!("wrote {out}");
            return;
        }
        let layers: Vec<String> = args.iter().skip(3).cloned().collect();
        if !layers.is_empty() {
            for f in &gv.files {
                gv.scene.layer_mut(f.render_layer).visible = layers.iter().any(|l| *l == f.label || *l == f.name);
            }
        }
        let png = mcp::Host::render_scene(&mut host, &gv.scene, view::style::Editor::Pcb, None, w, h).expect("render");
        std::fs::write(&out, png).expect("write");
        let _ = std::fs::remove_dir_all(&tmp);
        println!("wrote {out}");
        return;
    }
    let scene = &mut host.views.view_mut(&host.session.project.doc, ViewId::Board).scene;
    for i in 0..scene.layer_count() as u16 {
        if shown.contains(&scene.layer(i).name) {
            scene.layer_mut(i).visible = true;
        }
    }
    let project = host.session.project.doc.project();
    let view = match sheet {
        Some(s) => ViewId::Sheet(project.schematic.find_sheet(&s).expect("no such sheet")),
        None if schematic => ViewId::root(project),
        None => ViewId::Board,
    };
    let png = host.render_view(view, mcp::host::ViewArea::All, w, h).expect("render");
    std::fs::write(&out, png).expect("write");
    println!("wrote {out}");
}
