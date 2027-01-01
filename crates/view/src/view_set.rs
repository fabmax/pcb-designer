//! The views of a project: its sheets and its board as drawn scenes, following a
//! [`DocCore`] by its change log. A window has one set; several can follow one core.

use web_time::{Duration, Instant};

use editor_core::loose_end::{self, LooseEnd};
use editor_core::track_band::{DragStop, drag_stops};
use editor_core::{Command, DocCore};
use model::{Component, Coord, Id, LayerId, Object, ObjectId, ObjectKind, Point, Rect};

use crate::interaction::{Edit, Target, reference_point};
use crate::sim_overlay::SimOverlay;
use crate::style::{Editor, Styles};
use crate::text_edit::{EditKey, Mods, NewText, Outcome, TextEdit, TextTarget};
use crate::view::{View, ViewId, ViewKind};

/// The views of a project: one per schematic sheet and one of the board, with what is
/// shown in them that isn't the project's (a text being edited in place, a simulation's
/// values). They follow a [`DocCore`] by its change log ([`ViewSet::sync`]); several sets
/// can follow the same core (a set per window). What reads a view brings it up to date
/// first, so the core can be edited without telling its views.
pub struct ViewSet {
    /// The views, drawn when first looked at: a document nobody looks at (a library's, a
    /// host's without a window) draws none.
    scenes: std::cell::OnceCell<Scenes>,
    /// Library objects whose placed symbols and footprints still show the old version (see
    /// [`ViewSet::sync`]).
    stale_library: Vec<ObjectId>,
    /// How long redrawing the users of a library edit took last time.
    library_time: Duration,
    /// An interaction is in progress ([`ViewSet::set_busy`]).
    busy: bool,
    /// A text being edited in place, in a view, and the colour it's drawn in.
    text_edit: Option<(ViewId, TextEdit, render::Color)>,
    /// What the sheets show of a simulation.
    sim: SimOverlay,
    /// The settings the views' colours come from ([`ViewSet::restyle`]): the sheets
    /// draw in the schematic editor's style, the board in the PCB editor's.
    styles: Styles,
    /// Dragging tracks and vias on the board pushes aside what's in the way (the Route
    /// tool in Shove mode: each window's own; the shell sets it).
    pub drag_shove: bool,
}

/// The drawn views of a [`ViewSet`], and how far they have followed the core.
struct Scenes {
    /// One view per schematic sheet (in the project's sheet order).
    sheets: Vec<View>,
    board: View,
    /// Stands in for a sheet that doesn't exist (any more): draws nothing.
    no_sheet: View,
    /// The core's change log, and the generations of the connectivity, the copper and
    /// the design rule check, as shown.
    seen: Seen,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Seen {
    /// Which core ([`DocCore::instance`]).
    core: u64,
    log: u64,
    connectivity: u64,
    copper: u64,
    drc: u64,
}

impl Scenes {
    /// The views of `core` as it is, with its connectivity, copper and DRC markers.
    fn draw(core: &DocCore, sim: &SimOverlay, styles: &Styles) -> Scenes {
        let (sheet, board) = (styles.of(Editor::Schematic), styles.of(Editor::Pcb));
        let project = core.project();
        let mut scenes = Scenes {
            sheets: project.schematic.sheets.ids().map(|s| View::styled(ViewId::Sheet(s), project, &sheet)).collect(),
            board: View::styled(ViewId::Board, project, &board),
            no_sheet: View::styled(ViewId::Sheet(Id::from_u128(0)), project, &sheet),
            seen: Seen { core: core.instance(), log: core.log_end(), ..Default::default() },
        };
        scenes.show_derived(core, sim);
        scenes
    }

    /// Show the connectivity, the copper and the DRC markers whose generation moved.
    fn show_derived(&mut self, core: &DocCore, sim: &SimOverlay) {
        let project = core.project();
        if self.seen.connectivity != core.connectivity_gen() {
            self.seen.connectivity = core.connectivity_gen();
            for view in &mut self.sheets {
                view.set_connectivity(core.connectivity());
            }
            if !sim.is_empty() {
                for view in &mut self.sheets {
                    view.set_sim(project, core.connectivity(), sim);
                }
            }
        }
        if self.seen.copper != core.copper_gen() {
            self.seen.copper = core.copper_gen();
            self.board.set_copper(project, core.copper());
        }
        if self.seen.drc != core.drc_gen() {
            self.seen.drc = core.drc_gen();
            self.board.set_drc(core.drc().map_or(&[], |r| &r.violations));
        }
    }

    fn view(&self, id: ViewId) -> &View {
        match id {
            ViewId::Board => &self.board,
            ViewId::Sheet(_) => self.sheets.iter().find(|v| v.id == id).unwrap_or(&self.no_sheet),
        }
    }

    fn view_mut(&mut self, id: ViewId) -> &mut View {
        match id {
            ViewId::Board => &mut self.board,
            ViewId::Sheet(_) => self.sheets.iter_mut().find(|v| v.id == id).unwrap_or(&mut self.no_sheet),
        }
    }
}

impl ViewSet {
    /// Views of `core`, drawn from the project as it is.
    pub fn new(core: &DocCore) -> Self {
        let views = ViewSet::undrawn();
        views.scenes(core);
        views
    }

    /// Views that are drawn when first looked at.
    pub fn undrawn() -> Self {
        ViewSet {
            scenes: std::cell::OnceCell::new(),
            stale_library: Vec::new(),
            library_time: Duration::ZERO,
            busy: false,
            text_edit: None,
            sim: SimOverlay::default(),
            styles: Styles::default(),
            drag_shove: false,
        }
    }

    /// Whether the views were looked at yet (and so are drawn and follow the core).
    pub fn is_drawn(&self) -> bool {
        self.scenes.get().is_some()
    }

    /// The drawn views (drawn now, from `core` as it is, if they weren't).
    fn scenes(&self, core: &DocCore) -> &Scenes {
        self.scenes.get_or_init(|| Scenes::draw(core, &self.sim, &self.styles))
    }

    fn scenes_mut(&mut self, core: &DocCore) -> &mut Scenes {
        self.scenes(core);
        self.scenes.get_mut().expect("drawn above")
    }

    /// Bring the views up to date with `core`: the change sets since they last looked
    /// (all of it anew when the log no longer goes back that far), then the connectivity,
    /// the copper and the design rule check's markers where those were recomputed. Views
    /// nobody looked at yet have nothing to bring up to date. Returns true if anything
    /// was redrawn.
    pub fn sync(&mut self, core: &DocCore) -> bool {
        let Some(scenes) = self.scenes.get_mut() else { return false };
        let before = scenes.seen;
        let project = core.project();
        let mut redrawn = false;
        // Another core than last time: nothing of the old one's is kept.
        let same = scenes.seen.core == core.instance();
        if !same {
            self.text_edit = None;
        }
        match core.changes_since(scenes.seen.log).filter(|_| same) {
            Some(sets) => {
                for changes in sets {
                    // Sheets that came or went (also by undo) get or lose their view.
                    for c in changes.changes.iter().filter(|c| c.id.kind() == ObjectKind::Sheet) {
                        let id = ViewId::Sheet(c.id.raw());
                        let exists = project.schematic.sheets.contains(c.id.raw());
                        let has_view = scenes.sheets.iter().any(|v| v.id == id);
                        if exists && !has_view {
                            let mut view = View::styled(id, project, &self.styles.of(Editor::Schematic));
                            view.set_connectivity(core.connectivity());
                            view.set_sim(project, core.connectivity(), &self.sim);
                            scenes.sheets.push(view);
                        } else if !exists {
                            scenes.sheets.retain(|v| v.id != id);
                        }
                    }
                    for view in scenes.sheets.iter_mut().chain([&mut scenes.board]) {
                        view.apply_objects(project, changes);
                    }
                    for id in crate::view::drawn_library_changes(changes) {
                        if !self.stale_library.contains(&id) {
                            self.stale_library.push(id);
                        }
                    }
                }
                scenes.seen.log = core.log_end();
            }
            None => {
                *scenes = Scenes::draw(core, &self.sim, &self.styles);
                self.stale_library.clear();
                redrawn = true;
            }
        }
        // The placed parts of an edited library object: later, while a drag is busy and
        // redrawing them takes long.
        if !self.stale_library.is_empty() && !(self.busy && self.library_time > core.slow) {
            let stale = std::mem::take(&mut self.stale_library);
            let t = Instant::now();
            for view in scenes.sheets.iter_mut().chain([&mut scenes.board]) {
                view.redraw_users(project, &stale);
            }
            self.library_time = t.elapsed();
            redrawn = true;
        }
        scenes.show_derived(core, &self.sim);
        redrawn || scenes.seen != before
    }

    /// While an interaction is in progress (a drag), redrawing the placed parts of an
    /// edited library object waits when it takes long: a drag in the Project Library's
    /// symbol editor redraws every placed symbol, and with thousands of them the views
    /// catch up when the drag ends.
    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    /// A sheet's view or the board, up to date with `core` (drawn now if nobody looked
    /// yet). A sheet that doesn't exist gets an empty view.
    pub fn view(&mut self, core: &DocCore, id: ViewId) -> &View {
        self.sync(core);
        self.scenes(core).view(id)
    }

    pub fn view_mut(&mut self, core: &DocCore, id: ViewId) -> &mut View {
        self.sync(core);
        self.scenes_mut(core).view_mut(id)
    }

    /// A view as it was last brought up to date ([`ViewSet::sync`]), of a set that is
    /// drawn: for what has no core at hand, right after something that had.
    pub fn drawn(&self, id: ViewId) -> &View {
        self.scenes.get().expect("a drawn view set").view(id)
    }

    /// The views of all sheets, up to date.
    pub fn sheet_views(&mut self, core: &DocCore) -> &[View] {
        self.sync(core);
        &self.scenes(core).sheets
    }

    /// One view of `core` as an interaction [`Target`].
    pub fn target<'a>(&'a mut self, core: &'a mut DocCore, view: ViewId) -> ProjectTarget<'a> {
        self.sync(core);
        self.scenes(core);
        ProjectTarget { core, views: self, view }
    }

    /// The text being edited in place, and in which view.
    pub fn text_edit(&self) -> Option<(ViewId, &TextEdit)> {
        self.text_edit.as_ref().map(|(v, e, _)| (*v, e))
    }

    /// Start editing the text of `id` in `view`, double-clicked at `at` (a sheet's name
    /// only when `at` is on it). Returns false if it has no editable text.
    pub fn begin_text_edit(&mut self, core: &mut DocCore, view: ViewId, id: ObjectId, at: Point) -> bool {
        self.commit_text_edit(core).ok();
        let project = core.project();
        let Some(drawn) = self.view(core, view).object_text(project, id) else { return false };
        let (shape, color) = (drawn.text, drawn.color);
        let s = &project.schematic;
        let (target, text) = match id {
            ObjectId::SchText(i) => (TextTarget::SchText(i), s.texts.get(i).map(|t| t.text.text.clone())),
            ObjectId::BoardText(i) => {
                (TextTarget::BoardText(i), project.board.texts.get(i).map(|t| t.text.text.clone()))
            }
            ObjectId::Label(i) => (TextTarget::Label(i), s.labels.get(i).map(|l| l.name.clone())),
            ObjectId::Sheet(i) => (TextTarget::Sheet(i), s.sheets.get(i).map(|x| x.name.clone())),
            ObjectId::SymbolField(i) => {
                let f = s.fields.get(i);
                let c = f.and_then(|f| s.symbols.get(f.symbol)).and_then(|x| s.components.get(x.component));
                field_target(f.map(|f| f.text.text.as_str()), c)
            }
            ObjectId::FootprintField(i) => {
                let f = project.board.fields.get(i);
                let c = f
                    .and_then(|f| project.board.footprints.get(f.footprint))
                    .and_then(|x| s.components.get(x.component));
                field_target(f.map(|f| f.text.text.as_str()), c)
            }
            _ => return false,
        };
        let Some(text) = text else { return false };
        let edit = TextEdit::new(target, text, shape).mirrored(drawn.mirror);
        if matches!(id, ObjectId::Sheet(_)) && !edit.contains(at) {
            return false;
        }
        self.text_edit = Some((view, edit, color));
        self.show_text_edit();
        self.view_mut(core, view).hide_text_of(project, Some(id));
        true
    }

    /// Start editing a text being placed (by a text tool).
    pub fn begin_new_text(&mut self, core: &mut DocCore, new: NewText) {
        self.commit_text_edit(core).ok();
        // In the colour its kind has in that view.
        let style = self.view(core, new.view).style();
        let (color, mirror) = match &new.target {
            TextTarget::NewBoardText(t) => (style.board_layer_color(t.layer), t.layer.is_bottom()),
            _ => (style.pal().sch_text, false),
        };
        let edit = TextEdit::new(new.target, String::new(), new.shape).mirrored(mirror);
        self.text_edit = Some((new.view, edit, color));
        self.show_text_edit();
    }

    /// Change the text being edited (keys, typing, pointer); it is redrawn.
    pub fn with_text_edit<R>(&mut self, f: impl FnOnce(&mut TextEdit) -> R) -> Option<R> {
        let r = f(&mut self.text_edit.as_mut()?.1);
        self.show_text_edit();
        Some(r)
    }

    /// A key for the text being edited: Enter commits, Esc cancels.
    pub fn text_edit_key(&mut self, core: &mut DocCore, key: EditKey, mods: Mods) -> Result<(), String> {
        match self.with_text_edit(|e| e.key(key, mods)) {
            Some(Outcome::Commit) => self.commit_text_edit(core),
            Some(Outcome::Cancel) => {
                self.cancel_text_edit(core);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Apply the text being edited to `core` (one undo step) and stop editing. On an
    /// error the edit ends too, with the old text kept.
    pub fn commit_text_edit(&mut self, core: &mut DocCore) -> Result<(), String> {
        let Some(edit) = self.end_text_edit(core) else { return Ok(()) };
        if let Some(c) = edit.commit(core.project())? {
            core.execute(c).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn cancel_text_edit(&mut self, core: &DocCore) {
        self.end_text_edit(core);
    }

    /// Stop editing: the view shows the text of its object again.
    fn end_text_edit(&mut self, core: &DocCore) -> Option<TextEdit> {
        let (view, edit, _) = self.text_edit.take()?;
        let v = self.view_mut(core, view);
        v.set_text_edit(None);
        v.hide_text_of(core.project(), None);
        Some(edit)
    }

    fn show_text_edit(&mut self) {
        let Some((view, edit, color)) = &self.text_edit else { return };
        let (view, g, color) = (*view, edit.geometry(), *color);
        // An edit starts in a view that is drawn.
        if let Some(scenes) = self.scenes.get_mut() {
            scenes.view_mut(view).set_text_edit(Some((&g, color)));
        }
    }

    /// The settings the views draw by.
    pub fn styles(&self) -> &Styles {
        &self.styles
    }

    /// Draw by `styles` from now on: the views whose style that changes are drawn
    /// again, with their overlays (views not drawn yet are drawn in it when they are).
    pub fn restyle(&mut self, core: &DocCore, styles: &Styles) {
        if self.styles == *styles {
            return;
        }
        self.styles = styles.clone();
        self.sync(core);
        let Some(scenes) = self.scenes.get_mut() else { return };
        let project = core.project();
        let sheet = styles.of(Editor::Schematic);
        for view in scenes.sheets.iter_mut().chain([&mut scenes.no_sheet]).filter(|v| *v.style() != sheet) {
            view.restyle(project, &sheet);
            view.set_connectivity(core.connectivity());
            view.set_sim(project, core.connectivity(), &self.sim);
        }
        let board = styles.of(Editor::Pcb);
        if *scenes.board.style() != board {
            scenes.board.restyle(project, &board);
            scenes.board.set_copper(project, core.copper());
        }
        // The text being typed is drawn again too (in the colour it started with).
        if let Some((view, edit, color)) = &self.text_edit {
            scenes.view_mut(*view).set_text_edit(Some((&edit.geometry(), *color)));
        }
    }

    /// Show a simulation's probes and values on the sheets (redrawn when it changes and
    /// with the connectivity).
    pub fn set_sim_overlay(&mut self, core: &DocCore, o: SimOverlay) {
        if o == self.sim {
            return;
        }
        self.sim = o;
        self.sync(core);
        if let Some(scenes) = self.scenes.get_mut() {
            for view in &mut scenes.sheets {
                view.set_sim(core.project(), core.connectivity(), &self.sim);
            }
        }
    }

    pub fn sim_overlay(&self) -> &SimOverlay {
        &self.sim
    }

    /// Net names on the board near `visible` (the viewport) at `zoom` (pixels per mm);
    /// see [`View::update_net_labels`]. Returns true if they were redrawn.
    pub fn update_net_labels(&mut self, core: &DocCore, visible: Rect, zoom: f64) -> bool {
        self.view_mut(core, ViewId::Board).update_net_labels(core.project(), core.copper(), visible, zoom)
    }

    /// Highlight the copper of these nets on the board (empty clears).
    pub fn highlight_nets(&mut self, core: &DocCore, nets: &[String]) {
        self.view_mut(core, ViewId::Board).set_nets(core.copper(), nets);
    }

    /// Show the board's layers other than the active copper layer `layer` and its side as
    /// `focus` says. Returns true if changed.
    pub fn set_layer_focus(&mut self, core: &DocCore, layer: LayerId, focus: crate::view::LayerFocus) -> bool {
        let board = self.view_mut(core, ViewId::Board);
        if !board.set_layer_focus(layer, focus) {
            return false;
        }
        if !board.highlighted_nets().is_empty() {
            let nets = board.highlighted_nets().to_vec();
            board.set_nets(core.copper(), &nets);
        }
        true
    }
}

/// A schematic or board view of a project, as an interaction [`Target`]: its edits run on
/// the core, and the views follow at once.
pub struct ProjectTarget<'a> {
    pub core: &'a mut DocCore,
    pub views: &'a mut ViewSet,
    pub view: ViewId,
}

/// Does dragging `ids` push copper aside (tracks and vias only)?
fn shoves(ids: &[ObjectId]) -> bool {
    !ids.is_empty() && ids.iter().all(|id| matches!(id, ObjectId::Track(_) | ObjectId::Via(_)))
}

impl ProjectTarget<'_> {
    fn run(&mut self, cmd: Command, group: Option<u64>) -> Result<(), String> {
        let r = self.core.execute_grouped(cmd, group).map(drop).map_err(|e| e.to_string());
        self.views.sync(self.core);
        r
    }
}

impl Target for ProjectTarget<'_> {
    type Id = ObjectId;

    fn hits(&self, p: Point, tol: Coord) -> Vec<ObjectId> {
        let mut hits = self.views.drawn(self.view).hits(self.core.project(), p, tol);
        // A zone by its outline or its copper, not where it leaves the board bare.
        hits.retain(|&id| match id {
            ObjectId::Zone(z) => {
                self.grips(id, p, tol) || self.core.copper().fills.iter().any(|f| f.zone == z && f.contains(p))
            }
            _ => true,
        });
        hits
    }

    fn grips(&self, id: ObjectId, p: Point, tol: Coord) -> bool {
        self.views.drawn(self.view).grips(self.core.project(), id, p, tol)
    }

    fn drag_handle(&self, id: ObjectId) -> ObjectId {
        self.views.drawn(self.view).drag_handle(self.core.project(), id)
    }

    fn in_rect(&self, r: Rect, crossing: bool) -> Vec<ObjectId> {
        self.views.drawn(self.view).select_rect(self.core.project(), r, crossing)
    }

    fn all(&self) -> Vec<ObjectId> {
        self.views.drawn(self.view).index.ids()
    }

    fn bounds(&self, id: ObjectId) -> Option<Rect> {
        self.views.drawn(self.view).index.bounds(id)
    }

    fn exists(&self, id: ObjectId) -> bool {
        self.core.project().contains(id)
    }

    fn anchor(&self, id: ObjectId) -> Option<Point> {
        let project = self.core.project();
        match id {
            ObjectId::Footprint(f) if project.board.footprints.get(f).is_some_and(|f| f.locked) => None,
            _ => reference_point(project, id),
        }
    }

    fn edit(&mut self, edit: Edit<ObjectId>, group: Option<u64>) -> Result<Option<String>, String> {
        let is_fp = |id: &ObjectId| matches!(id, ObjectId::Footprint(_));
        let (edit, carry) = match edit {
            Edit::Carry(e) => (*e, true),
            e => (e, false),
        };
        // What is attached stays attached, except to a carried paste.
        let keep = !carry;
        match edit {
            Edit::Move { ids, delta } => match group {
                Some(g) if keep && self.view.kind() == ViewKind::Board && self.views.drag_shove && shoves(&ids) => {
                    let r = self.core.drag_shoving(Command::Move { ids, delta, keep_connected: keep }, g);
                    self.views.sync(self.core);
                    r?
                }
                _ => self.run(Command::Move { ids, delta, keep_connected: keep }, group)?,
            },
            Edit::Rotate { ids, center, angle } => {
                self.run(Command::Rotate { ids, center, angle, keep_connected: keep }, group)?
            }
            Edit::Mirror { ids, axis_x } | Edit::Flip { ids, axis_x } => match self.view.kind() {
                ViewKind::Schematic => self.run(Command::Mirror { ids, axis_x, keep_connected: keep }, group)?,
                ViewKind::Board => {
                    let ids: Vec<ObjectId> = ids.into_iter().filter(is_fp).collect();
                    if ids.is_empty() {
                        return Err("Only footprints can be flipped".into());
                    }
                    self.run(Command::FlipSide { ids, axis_x, keep_connected: keep }, group)?
                }
            },
            Edit::Delete { ids } => {
                // Footprint texts can only be hidden (in Properties).
                let (fields, ids): (Vec<ObjectId>, Vec<ObjectId>) = ids
                    .into_iter()
                    .partition(|id| matches!(id, ObjectId::FootprintField(_) | ObjectId::SymbolField(_)));
                if !fields.is_empty() && ids.is_empty() {
                    return Ok(Some("Reference and value texts can't be deleted: hide them in Properties".into()));
                }
                // Board parts live on the board and are deleted there; other footprints
                // follow the schematic.
                let project = self.core.project();
                let board_part = |id: &ObjectId| match id {
                    ObjectId::Footprint(f) => project
                        .board
                        .footprints
                        .get(*f)
                        .and_then(|f| project.schematic.components.get(f.component))
                        .and_then(|c| project.library.parts.get(c.part))
                        .is_some_and(model::Part::is_board_part),
                    _ => true,
                };
                let (ids, footprints): (Vec<ObjectId>, Vec<ObjectId>) = ids.into_iter().partition(board_part);
                if !ids.is_empty() {
                    self.run(Command::Delete { ids }, group)?;
                }
                if !footprints.is_empty() {
                    return Ok(Some("Footprints follow the schematic: delete the component there".into()));
                }
            }
            Edit::Carry(e) => return self.edit(*e, group),
        }
        Ok(None)
    }

    fn close_group(&mut self) {
        self.core.close_group();
    }

    fn undo(&mut self) {
        self.core.undo();
        self.views.sync(self.core);
    }

    fn retract(&mut self, group: u64) {
        self.core.retract(group);
        self.views.sync(self.core);
    }

    fn chain(&self, id: ObjectId) -> Vec<ObjectId> {
        let p = self.core.project();
        match id {
            ObjectId::Wire(_) | ObjectId::BusWire(_) => editor_core::query::wire_chain(p, id),
            ObjectId::Track(t) => editor_core::query::track_chain(p, t).into_iter().map(ObjectId::Track).collect(),
            _ => vec![id],
        }
    }

    fn connected(&self, id: ObjectId) -> Vec<ObjectId> {
        let p = self.core.project();
        match id {
            ObjectId::Wire(_) | ObjectId::BusWire(_) => editor_core::query::connected_wires(p, id),
            ObjectId::Track(t) => editor_core::query::connected_tracks(p, t).into_iter().map(ObjectId::Track).collect(),
            _ => vec![id],
        }
    }

    fn drag_axis(&self, ids: &[ObjectId]) -> Option<Point> {
        let p = self.core.project();
        let (a, b) = match ids {
            [ObjectId::Wire(i)] => p.schematic.wires.get(*i).map(|w| (w.a, w.b))?,
            [ObjectId::BusWire(i)] => p.schematic.bus_wires.get(*i).map(|w| (w.a, w.b))?,
            [ObjectId::Track(i)] => p.board.tracks.get(*i).filter(|t| t.mid.is_none()).map(|t| (t.a, t.b))?,
            _ => return None,
        };
        let d = b - a;
        // Wires: only horizontal and vertical ones; tracks: any straight one.
        let orthogonal = d.x == 0 || d.y == 0;
        if d == Point::ZERO || (!orthogonal && !matches!(ids, [ObjectId::Track(_)])) {
            return None;
        }
        // 45° tracks as a unit diagonal, so dragging can snap to whole grid steps.
        if d.x.abs() == d.y.abs() {
            return Some(Point::new(d.x.signum(), d.y.signum()));
        }
        Some(d)
    }

    fn drag_stops(&self, ids: &[ObjectId]) -> Vec<DragStop> {
        match ids {
            [ObjectId::Track(i)] => drag_stops(self.core.project(), *i),
            _ => Vec::new(),
        }
    }

    fn loose_end(&self, id: ObjectId, p: Point, tol: Coord) -> Option<LooseEnd> {
        let project = self.core.project();
        // Twice the tolerance: a thin line's end is a small target.
        let reach = 2 * tol;
        match id {
            ObjectId::Track(t) => loose_end::of_track(project, self.core.copper(), t, p, reach),
            _ => loose_end::of_wire(project, id, p, reach),
        }
    }

    fn end_stops(&self, id: ObjectId, end: &LooseEnd) -> Vec<DragStop> {
        match id {
            ObjectId::Track(t) => loose_end::track_stops(self.core.project(), self.core.copper(), t, end),
            _ => loose_end::wire_stops(self.core.project(), id, end),
        }
    }

    fn stretch(&mut self, id: ObjectId, end: &LooseEnd, by: Point, group: u64) -> Result<(), String> {
        let (a, b) = end.moved_ends(by);
        if a == b {
            return self.run(Command::Delete { ids: vec![id] }, Some(group));
        }
        let Some(mut object) = self.core.project().get(id) else { return Ok(()) };
        match &mut object {
            Object::Track(t) => (t.a, t.b) = (a, b),
            Object::Wire(w) => (w.a, w.b) = (a, b),
            Object::BusWire(w) => (w.a, w.b) = (a, b),
            _ => return Ok(()),
        }
        let command = Command::Update { objects: vec![object] };
        if !self.views.drag_shove || !shoves(&[id]) {
            return self.run(command, Some(group));
        }
        let r = self.core.drag_shoving(command, group);
        self.views.sync(self.core);
        r
    }

    fn clear_offset(&mut self, ids: &[ObjectId], end: Option<&LooseEnd>, offset: Point, group: u64) -> Point {
        match ids {
            // (Shoving pushes what's in the way aside.)
            [ObjectId::Track(i)] if !self.views.drag_shove => self.core.clear_offset(*i, end, offset, group),
            _ => offset,
        }
    }

    fn highlight(&mut self, selection: &[ObjectId], hover: Option<ObjectId>) {
        self.views.view_mut(self.core, self.view).set_highlight(self.core.project(), selection, hover);
    }
}

/// The target and text of a reference or value field (`template` `${REF}` or `${VALUE}`).
fn field_target(template: Option<&str>, c: Option<&Component>) -> (TextTarget, Option<String>) {
    match (template, c) {
        (Some("${VALUE}"), Some(c)) => (TextTarget::Value(c.id), Some(c.value.clone())),
        (_, Some(c)) => (TextTarget::Reference(c.id), Some(c.refdes.clone())),
        _ => (TextTarget::Reference(Id::from_u128(0)), None),
    }
}
