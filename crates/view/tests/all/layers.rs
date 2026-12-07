//! Layer menus: every user-facing layer once, in the editor's colours.

use editor_core::Command;
use editor_core::query::footprint_of_instance;
use model::{LayerId, ObjectId, mm};
use view::demo::demo_project;
use view::style::board_layer_color;
use view::view::LayerFocus;
use view::{Document, ViewId};

#[test]
fn layer_menus_cover_all_user_layers() {
    let doc = Document::new(demo_project());
    for kind in [doc.root(), ViewId::Board] {
        let view = doc.view(kind);
        let mut listed: Vec<u16> = view.layer_menu().iter().map(|e| e.layer).collect();
        listed.sort();
        assert_eq!(listed, view.user_layers().collect::<Vec<_>>(), "{kind:?}");
    }
    let board = doc.view(ViewId::Board).layer_menu();
    // Copper first, top to bottom, in the colours the board is drawn in.
    assert_eq!(board[0].color, Some(board_layer_color(LayerId::TOP_COPPER)));
    assert_eq!(board[1].color, Some(board_layer_color(LayerId::BOTTOM_COPPER)));
    // Groups only ever increase (separators between them).
    assert!(board.windows(2).all(|w| w[0].group <= w[1].group));
}

/// Pads open the solder mask (both sides for through-hole pads) and SMD pads get paste;
/// the layers redraw when the rules change.
#[test]
fn pads_draw_mask_and_paste() {
    let mut doc = Document::new(demo_project());
    let count = |doc: &Document, name: &str| {
        let scene = &doc.view(ViewId::Board).scene;
        let layer = (0..scene.layer_count() as u16).find(|&i| scene.layer(i).name == name).unwrap();
        scene.snapshot().layers[layer as usize].len
    };
    let pads: usize = doc
        .project()
        .board
        .footprints
        .iter()
        .map(|f| footprint_of_instance(doc.project(), f).unwrap().pads.len())
        .sum();
    assert!(count(&doc, "Top Solder Mask") > 0);
    assert!(count(&doc, "Top Paste") > 0);
    assert!(count(&doc, "Top Solder Mask") <= pads);
    let mut rules = doc.project().board.rules.clone();
    rules.paste_margin = -mm(5.0);
    doc.execute(Command::SetDesignRules { rules }).unwrap();
    assert_eq!(count(&doc, "Top Paste"), 0, "shrunk to nothing");
}

/// A selected track keeps its layer's colour (with a rim), not the accent colour, which
/// would read as another layer's.
#[test]
fn selected_tracks_keep_their_layer_colour() {
    let mut doc = Document::new(demo_project());
    let track = doc.project().board.tracks.iter().find(|t| t.layer == LayerId::TOP_COPPER).unwrap().id;
    let mut it = view::Interaction::new(mm(0.5));
    it.set_selection(&mut doc.target(ViewId::Board), vec![ObjectId::Track(track)]);
    let scene = &doc.view(ViewId::Board).scene;
    let selection = (0..scene.layer_count() as u16).find(|&i| scene.layer(i).name == "Selection").unwrap();
    let colors: Vec<_> =
        scene.instances(selection).iter().filter(|i| i.kind != render::Instance::EMPTY.kind).map(|i| i.color).collect();
    let (core, rim) = view::style::selected_copper(board_layer_color(LayerId::TOP_COPPER));
    assert_eq!(colors, [rim, core]);
    assert!(!colors.contains(&view::style::pal().selection));
}

#[test]
fn fab_mask_and_paste_are_hidden_by_default() {
    let doc = Document::new(demo_project());
    let v = doc.view(ViewId::Board);
    let hidden = v.hidden_layers();
    for name in ["Top Fabrication", "Bottom Fabrication", "Top Solder Mask", "Bottom Paste"] {
        assert!(hidden.iter().any(|h| h == name), "{name}: {hidden:?}");
    }
    assert!(!hidden.iter().any(|h| h == "Top Silkscreen"));
}

#[test]
fn active_copper_dims_or_hides_inactive_and_draws_on_top() {
    let mut doc = Document::new(demo_project());
    let find = |doc: &Document, name: &str| {
        let s = &doc.view(ViewId::Board).scene;
        (0..s.layer_count() as u16).find(|&i| s.layer(i).name == name).unwrap()
    };

    // Active = Top, dimmed mode: Top + top technical full, Bottom + bottom technical dimmed.
    assert!(doc.set_layer_focus(LayerId::TOP_COPPER, LayerFocus::Faded));
    let top = find(&doc, "Top");
    let bot = find(&doc, "Bottom");
    let top_silk = find(&doc, "Top Silkscreen");
    let bot_silk = find(&doc, "Bottom Silkscreen");
    let top_cy = find(&doc, "Top Courtyard");
    let bot_cy = find(&doc, "Bottom Courtyard");
    let vias = find(&doc, "Vias");
    let draws = doc.view(ViewId::Board).scene.draw_layers(10.0);
    let pos = |id: u16| draws.iter().position(|d| d.layer == id);
    let op = |id: u16| draws.iter().find(|d| d.layer == id).map(|d| d.opacity);
    assert_eq!(op(top), Some(1.0));
    assert_eq!(op(top_silk), Some(1.0));
    assert_eq!(op(top_cy), Some(1.0));
    assert_eq!(op(bot), Some(view::view::INACTIVE_COPPER_OPACITY));
    assert_eq!(op(bot_silk), Some(view::view::INACTIVE_COPPER_OPACITY));
    assert_eq!(op(bot_cy), Some(view::view::INACTIVE_COPPER_OPACITY));
    assert!(pos(bot).unwrap() < pos(top).unwrap());
    assert!(pos(top).unwrap() < pos(vias).unwrap());
    assert!(pos(vias).unwrap() < pos(top_silk).unwrap());

    // Active = Bottom, dimmed mode: Bottom + bottom technical full and drawn on top;
    // Top + top technical dimmed underneath.
    assert!(doc.set_layer_focus(LayerId::BOTTOM_COPPER, LayerFocus::Faded));
    let draws = doc.view(ViewId::Board).scene.draw_layers(10.0);
    let pos = |id: u16| draws.iter().position(|d| d.layer == id);
    let op = |id: u16| draws.iter().find(|d| d.layer == id).map(|d| d.opacity);
    assert_eq!(op(bot), Some(1.0));
    assert_eq!(op(bot_silk), Some(1.0));
    assert_eq!(op(bot_cy), Some(1.0));
    assert_eq!(op(top), Some(view::view::INACTIVE_COPPER_OPACITY));
    assert_eq!(op(top_silk), Some(view::view::INACTIVE_COPPER_OPACITY));
    assert_eq!(op(top_cy), Some(view::view::INACTIVE_COPPER_OPACITY));
    assert!(pos(top_silk).unwrap() < pos(bot).unwrap());
    assert!(pos(top).unwrap() < pos(bot).unwrap());
    assert!(pos(bot).unwrap() < pos(vias).unwrap());
    assert!(pos(vias).unwrap() < pos(bot_silk).unwrap());

    // Active = Top, hide inactive: Bottom copper + bottom technical omitted, manual hidden_layers untouched.
    assert!(doc.set_layer_focus(LayerId::TOP_COPPER, LayerFocus::Only));
    let draws = doc.view(ViewId::Board).scene.draw_layers(10.0);
    assert!(draws.iter().any(|d| d.layer == top && d.opacity == 1.0));
    assert!(draws.iter().any(|d| d.layer == top_silk && d.opacity == 1.0));
    assert!(!draws.iter().any(|d| d.layer == bot || d.layer == bot_silk || d.layer == bot_cy));
    assert!(!doc.view(ViewId::Board).hidden_layers().iter().any(|n| n == "Bottom"));
    assert!(!doc.view(ViewId::Board).hidden_layers().iter().any(|n| n == "Bottom Silkscreen"));

    // Active = Bottom, hide inactive: Top copper + top technical omitted, Bottom + bottom technical full.
    assert!(doc.set_layer_focus(LayerId::BOTTOM_COPPER, LayerFocus::Only));
    let draws = doc.view(ViewId::Board).scene.draw_layers(10.0);
    assert!(draws.iter().any(|d| d.layer == bot && d.opacity == 1.0));
    assert!(draws.iter().any(|d| d.layer == bot_silk && d.opacity == 1.0));
    assert!(!draws.iter().any(|d| d.layer == top || d.layer == top_silk || d.layer == top_cy));

    // Preserved across rebuild (e.g. changing copper layer count).
    doc.execute(Command::SetCopperLayers { count: 4 }).unwrap();
    let top4 = find(&doc, "Top");
    let in1 = find(&doc, "Inner 1");
    let bot4 = find(&doc, "Bottom");
    let top_silk4 = find(&doc, "Top Silkscreen");
    let draws = doc.view(ViewId::Board).scene.draw_layers(10.0);
    assert!(draws.iter().any(|d| d.layer == bot4 && d.opacity == 1.0));
    assert!(!draws.iter().any(|d| d.layer == top4 || d.layer == in1 || d.layer == top_silk4));

    // Inner layer active with hide_inactive hides both top and bottom side layers too.
    doc.set_layer_focus(LayerId::inner(1), LayerFocus::Only);
    let bot_silk4 = find(&doc, "Bottom Silkscreen");
    let draws = doc.view(ViewId::Board).scene.draw_layers(10.0);
    assert!(draws.iter().any(|d| d.layer == in1 && d.opacity == 1.0));
    assert!(!draws.iter().any(|d| d.layer == top_silk4 || d.layer == bot_silk4));

    // All: every layer at full strength, in the order they were made.
    assert!(doc.set_layer_focus(LayerId::inner(1), LayerFocus::All));
    let draws = doc.view(ViewId::Board).scene.draw_layers(10.0);
    assert!(draws.iter().all(|d| d.opacity == 1.0));
    assert!(draws.windows(2).all(|w| w[0].layer < w[1].layer));
    assert!(draws.iter().any(|d| d.layer == top_silk4) && draws.iter().any(|d| d.layer == bot_silk4));
}

#[test]
fn active_copper_filters_and_prioritizes_hit_testing() {
    use model::{Object, Point, Rect, Track};

    let mut doc = Document::new(demo_project());
    let a = Point::mm(50.0, 50.0);
    let b = Point::mm(60.0, 50.0);
    let top_tr = Track::straight(LayerId::TOP_COPPER, a, b, mm(0.3));
    let bot_tr = Track::straight(LayerId::BOTTOM_COPPER, a, b, mm(0.3));
    let (top_id, bot_id) = (ObjectId::Track(top_tr.id), ObjectId::Track(bot_tr.id));
    doc.execute(Command::Insert { objects: vec![Object::Track(top_tr), Object::Track(bot_tr)] }).unwrap();
    let mid = Point::mm(55.0, 50.0);

    // Dimmed mode: active layer's track wins at an overlap, inactive track still reachable.
    doc.set_layer_focus(LayerId::TOP_COPPER, LayerFocus::Faded);
    assert_eq!(doc.view(ViewId::Board).hit(doc.project(), mid, mm(0.5)), Some(top_id));
    assert!(doc.view(ViewId::Board).hits(doc.project(), mid, mm(0.5)).contains(&bot_id));

    doc.set_layer_focus(LayerId::BOTTOM_COPPER, LayerFocus::Faded);
    assert_eq!(doc.view(ViewId::Board).hit(doc.project(), mid, mm(0.5)), Some(bot_id));
    assert!(doc.view(ViewId::Board).hits(doc.project(), mid, mm(0.5)).contains(&top_id));

    // Hide inactive mode: inactive track is skipped in hits and select_rect.
    let box_r = Rect::from_points(Point::mm(49.0, 49.0), Point::mm(61.0, 51.0));
    doc.set_layer_focus(LayerId::TOP_COPPER, LayerFocus::Only);
    assert!(!doc.view(ViewId::Board).hits(doc.project(), mid, mm(0.5)).contains(&bot_id));
    let sel = doc.view(ViewId::Board).select_rect(doc.project(), box_r, true);
    assert!(sel.contains(&top_id));
    assert!(!sel.contains(&bot_id));

    doc.set_layer_focus(LayerId::BOTTOM_COPPER, LayerFocus::Only);
    assert!(!doc.view(ViewId::Board).hits(doc.project(), mid, mm(0.5)).contains(&top_id));
    let sel = doc.view(ViewId::Board).select_rect(doc.project(), box_r, true);
    assert!(sel.contains(&bot_id));
    assert!(!sel.contains(&top_id));

    // Top SMD footprint is skipped on Bottom Only, while a through-hole footprint remains hit.
    let smd = doc
        .project()
        .board
        .footprints
        .iter()
        .find(|f| footprint_of_instance(doc.project(), f).unwrap().pads.iter().all(|p| p.kind == model::PadKind::Smd))
        .unwrap();
    let tht = doc
        .project()
        .board
        .footprints
        .iter()
        .find(|f| footprint_of_instance(doc.project(), f).unwrap().pads.iter().any(|p| p.kind != model::PadKind::Smd))
        .unwrap();
    assert!(!doc.view(ViewId::Board).hits(doc.project(), smd.pos, mm(1.0)).contains(&ObjectId::Footprint(smd.id)));
    assert!(doc.view(ViewId::Board).hits(doc.project(), tht.pos, mm(1.0)).contains(&ObjectId::Footprint(tht.id)));
}
