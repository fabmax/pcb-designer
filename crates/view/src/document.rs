//! An open project: editor (model + history), file location and both views.

use std::path::{Path, PathBuf};
use web_time::{Duration, Instant};

pub use editor_core::DrcReport;
use editor_core::connectivity::Connectivity;
use editor_core::copper::BoardConnectivity;
use editor_core::drc::Violation;
use editor_core::route_check;
use editor_core::{Batch, BatchError, ChangeSet, Command, CommandError, DocCore};
use model::io::FileError;
use model::{
    Check, Component, Coord, Exclusion, Id, LayerId, ObjectId, ObjectKind, Point, Project, Rect, Simulation, Text,
};

use crate::interaction::{Edit, Target, reference_point};
use crate::sim_overlay::SimOverlay;
use crate::text_edit::{EditGeometry, EditKey, EditSite, Mods, Outcome, TextEdit, TextTarget};
use crate::view::{View, ViewId, ViewKind};

pub struct Document {
    /// The project, its history and what is derived from it: what the views show. The
    /// document derefs to it for reading; what changes it goes through the document's
    /// own methods, which bring the views up to date afterwards.
    pub core: DocCore,
    /// The views of it (this window's).
    pub views: ViewSet,
}

/// The views of a document: one per schematic sheet and one of the board, with what is
/// shown in them that isn't the project's (a text being edited in place, a simulation's
/// values). They follow a [`DocCore`] by its change log ([`ViewSet::sync`]); several sets
/// can follow the same core (a set per window).
pub struct ViewSet {
    /// The views, drawn when first looked at: a document nobody looks at (a library's, a
    /// host's without a window) draws none.
    scenes: std::cell::OnceCell<Scenes>,
    /// Library objects whose placed symbols and footprints still show the old version (see
    /// [`Document::update_connectivity`]).
    stale_library: Vec<ObjectId>,
    /// How long redrawing the users of a library edit took last time.
    library_time: Duration,
    /// An interaction is in progress, as of the last `update_connectivity`.
    busy: bool,
    /// A text being edited in place, in a view, and the colour it's drawn in.
    text_edit: Option<(EditSite, TextEdit, render::Color)>,
    /// What the sheets show of a simulation.
    sim: SimOverlay,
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
    log: u64,
    connectivity: u64,
    copper: u64,
    drc: u64,
}

impl std::ops::Deref for Document {
    type Target = DocCore;

    fn deref(&self) -> &DocCore {
        &self.core
    }
}

/// Result of [`Document::export_gerber`].
#[derive(Clone, Debug)]
pub struct GerberExport {
    /// The folder the files went into.
    pub dir: PathBuf,
    pub manifest: gerber::Manifest,
    /// Design rule violations at the time of the export.
    pub warnings: Vec<Violation>,
}

impl Scenes {
    /// The views of `core` as it is, with its connectivity, copper and DRC markers.
    fn draw(core: &DocCore, sim: &SimOverlay) -> Scenes {
        let project = core.project();
        let mut scenes = Scenes {
            sheets: project.schematic.sheets.ids().map(|s| View::new(ViewId::Sheet(s), project)).collect(),
            board: View::new(ViewId::Board, project),
            no_sheet: View::new(ViewId::Sheet(Id::from_u128(0)), project),
            seen: Seen { log: core.log_end(), ..Default::default() },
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
        }
    }

    /// Whether the views were looked at yet (and so are drawn and follow the core).
    pub fn is_drawn(&self) -> bool {
        self.scenes.get().is_some()
    }

    /// The drawn views (drawn now, from `core` as it is, if they weren't).
    fn scenes(&self, core: &DocCore) -> &Scenes {
        self.scenes.get_or_init(|| Scenes::draw(core, &self.sim))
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
        match core.changes_since(scenes.seen.log) {
            Some(sets) => {
                for changes in sets {
                    // Sheets that came or went (also by undo) get or lose their view.
                    for c in changes.changes.iter().filter(|c| c.id.kind() == ObjectKind::Sheet) {
                        let id = ViewId::Sheet(c.id.raw());
                        let exists = project.schematic.sheets.contains(c.id.raw());
                        let has_view = scenes.sheets.iter().any(|v| v.id == id);
                        if exists && !has_view {
                            let mut view = View::new(id, project);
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
                *scenes = Scenes::draw(core, &self.sim);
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

    /// A sheet's view or the board, of a set that is drawn ([`ViewSet::new`]; a document
    /// draws its own on demand: [`Document::view`]). A sheet that doesn't exist gets an
    /// empty view.
    pub fn view(&self, id: ViewId) -> &View {
        self.scenes.get().expect("a drawn view set").view(id)
    }
}

impl Document {
    pub fn new(project: Project) -> Self {
        Document::of(DocCore::new(project))
    }

    /// `core` with views of it, drawn when first looked at.
    pub fn of(core: DocCore) -> Self {
        Document { core, views: ViewSet::undrawn() }
    }

    /// Open a project folder, or the folder of the `project.pcbproj` `path` names.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, FileError> {
        Ok(Document::of(DocCore::open(path)?))
    }

    /// Bring the views up to date with the core ([`ViewSet::sync`]). Returns true if
    /// anything was redrawn.
    pub fn sync_views(&mut self) -> bool {
        self.views.sync(&self.core)
    }

    /// Recompute schematic and board connectivity where they changed, and show junction
    /// dots, unconnected pins and the ratsnest. While `busy` (dragging), large projects
    /// whose connectivity takes long are only updated afterwards. The same goes for
    /// redrawing the placed parts of an edited library object: a drag in the Project
    /// Library's symbol editor redraws every placed symbol, and with thousands of them the
    /// views catch up when the drag ends. Call it every frame. Returns true if anything was
    /// recomputed or redrawn.
    pub fn update_connectivity(&mut self, busy: bool) -> bool {
        self.views.busy = busy;
        let recomputed = self.core.update_connectivity(busy);
        let redrawn = self.sync_views();
        recomputed || redrawn
    }

    /// Up-to-date connectivity (recomputed if the schematic changed).
    pub fn current_connectivity(&mut self) -> &Connectivity {
        self.update_connectivity(false);
        self.core.connectivity()
    }

    /// Up-to-date board connectivity.
    pub fn current_copper(&mut self) -> &BoardConnectivity {
        self.update_connectivity(false);
        self.core.copper()
    }

    /// Run `f` on the core and bring the views up to date with what it did.
    fn edit<R>(&mut self, f: impl FnOnce(&mut DocCore) -> R) -> R {
        let r = f(&mut self.core);
        self.sync_views();
        r
    }

    pub fn execute(&mut self, command: Command) -> Result<ChangeSet, CommandError> {
        self.edit(|c| c.execute(command))
    }

    pub fn execute_grouped(&mut self, command: Command, group: Option<u64>) -> Result<ChangeSet, CommandError> {
        self.edit(|c| c.execute_grouped(command, group))
    }

    /// See [`DocCore::execute_all`].
    pub fn execute_all<S>(&mut self, steps: impl IntoIterator<Item = S>) -> Result<Batch, BatchError>
    where
        S: FnOnce(&Project) -> Result<Command, CommandError>,
    {
        self.edit(|c| c.execute_all(steps))
    }

    /// Run `commands` as one undo step (nothing when there are none).
    pub fn execute_commands(&mut self, commands: Vec<Command>) -> Result<(), CommandError> {
        self.edit(|c| c.execute_commands(commands))
    }

    /// See [`DocCore::set_simulation`].
    pub fn set_simulation(&mut self, after: Simulation) -> Result<(), CommandError> {
        self.edit(|c| c.set_simulation(after))
    }

    /// See [`DocCore::set_exclusions`].
    pub fn set_exclusions(&mut self, check: Check, after: &[Exclusion]) -> Result<(), CommandError> {
        self.edit(|c| c.set_exclusions(check, after))
    }

    pub fn undo(&mut self) -> Option<ChangeSet> {
        self.edit(|c| c.undo())
    }

    pub fn redo(&mut self) -> Option<ChangeSet> {
        self.edit(|c| c.redo())
    }

    /// See [`DocCore::retract`].
    pub fn retract(&mut self, group: u64) -> Option<ChangeSet> {
        self.edit(|c| c.retract(group))
    }

    pub fn close_group(&mut self) {
        self.core.close_group();
    }

    /// See [`DocCore::set_library_name`].
    pub fn set_library_name(&mut self, name: String) {
        self.core.set_library_name(name);
    }

    /// Mark the current state as saved (for documents saved by other means).
    pub fn mark_saved(&mut self) {
        self.core.mark_saved();
    }

    /// Unsaved changes from the start (a project restored from a recovery copy).
    pub fn mark_unsaved(&mut self) {
        self.core.mark_unsaved();
    }

    /// Save to the current path. Fails if the document has none yet.
    pub fn save(&mut self) -> Result<(), FileError> {
        self.edit(|c| c.save())
    }

    pub fn save_as(&mut self, dir: impl AsRef<Path>) -> Result<(), FileError> {
        self.edit(|c| c.save_as(dir))
    }

    /// See [`DocCore::route_clash`].
    pub fn route_clash(
        &mut self,
        probes: &[route_check::Probe],
        net: Option<&str>,
        ends: &[(LayerId, Point)],
    ) -> Option<route_check::Clash> {
        self.edit(|c| c.route_clash(probes, net, ends))
    }

    /// See [`DocCore::route_copper`].
    pub fn route_copper(&mut self) -> &BoardConnectivity {
        self.edit(|c| {
            c.route_copper();
        });
        self.core.route_base().1
    }

    /// See [`DocCore::route_revision`].
    pub fn route_revision(&mut self) -> u64 {
        self.core.route_revision()
    }

    /// See [`DocCore::clear_route_preview`].
    pub fn clear_route_preview(&mut self) {
        self.edit(|c| c.clear_route_preview())
    }

    /// See [`DocCore::set_route_preview`].
    pub fn set_route_preview(&mut self, commands: Vec<Command>) -> Result<(), String> {
        self.edit(|c| c.set_route_preview(commands))
    }

    /// See [`DocCore::commit_route`].
    pub fn commit_route(&mut self, commands: Vec<Command>) -> Result<(), CommandError> {
        self.edit(|c| c.commit_route(commands))
    }

    /// See [`DocCore::move_shoving`].
    pub fn move_shoving(&mut self, ids: Vec<ObjectId>, delta: Point, group: u64) -> Result<(), String> {
        self.edit(|c| c.move_shoving(ids, delta, group))
    }

    /// End a route preview, taking its edits out.
    pub fn drop_route_preview(&mut self) {
        self.edit(|c| c.drop_route_preview())
    }

    /// Run the design rule check on the current board and mark the violations.
    pub fn run_drc(&mut self) -> &DrcReport {
        self.edit(|c| {
            c.run_drc();
        });
        self.core.drc().expect("just run")
    }

    /// Forget the design rule check and its markers.
    pub fn clear_drc(&mut self) {
        self.edit(|c| c.clear_drc())
    }

    /// The text being edited in place, and where.
    pub fn text_edit(&self) -> Option<(EditSite, &TextEdit)> {
        self.views.text_edit.as_ref().map(|(v, e, _)| (*v, e))
    }

    /// The text being edited in the editor of `item`, to draw.
    pub fn item_text_edit(&self, item: crate::item::Item) -> Option<(EditGeometry, render::Color)> {
        let (site, e, color) = self.views.text_edit.as_ref()?;
        (*site == EditSite::Item(item)).then(|| (e.geometry(), *color))
    }

    /// Start editing text `text` of a symbol or footprint (library editors). Returns
    /// false if there is no such text.
    pub fn begin_item_text_edit(&mut self, item: crate::item::Item, text: Id) -> bool {
        let index = text;
        use crate::item::Content;
        self.commit_text_edit().ok();
        let (text, color) = match Content::get(self.core.project(), item) {
            Some(Content::Symbol(s)) => match s.texts.get(index) {
                Some(t) => (
                    t.text.clone(),
                    crate::style::with_editor(crate::style::Editor::Schematic, || crate::style::pal().sch_text),
                ),
                None => return false,
            },
            Some(Content::Footprint(f)) => match f.texts.get(index) {
                Some(t) => {
                    let layer = t.board_layer(model::Side::Top);
                    let color =
                        crate::style::with_editor(crate::style::Editor::Pcb, || crate::style::board_layer_color(layer));
                    (t.text.clone(), color)
                }
                None => return false,
            },
            None => return false,
        };
        let edit = TextEdit::new(TextTarget::ItemText { item, index }, text.text.clone(), text);
        self.views.text_edit = Some((EditSite::Item(item), edit, color));
        true
    }

    /// Start editing the text of `id` in `view`, double-clicked at `at` (a sheet's name
    /// only when `at` is on it). Returns false if it has no editable text.
    pub fn begin_text_edit(&mut self, view: ViewId, id: ObjectId, at: Point) -> bool {
        self.commit_text_edit().ok();
        let project = self.core.project();
        let Some((shape, color)) = self.view(view).object_text(project, id) else { return false };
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
        let edit = TextEdit::new(target, text, shape);
        if matches!(id, ObjectId::Sheet(_)) && !edit.contains(at) {
            return false;
        }
        self.views.text_edit = Some((EditSite::View(view), edit, color));
        self.show_text_edit();
        self.hide_text_of(view, Some(id));
        true
    }

    /// Draw `id` in `view` without its text (being edited), or nothing hidden.
    fn hide_text_of(&mut self, view: ViewId, id: Option<ObjectId>) {
        let (project, v) = self.project_and_view(view);
        v.hide_text_of(project, id);
    }

    /// Start editing a new text (placed by a text tool), drawn like `shape`.
    pub fn begin_new_text(&mut self, view: ViewId, target: TextTarget, shape: Text, color: render::Color) {
        self.commit_text_edit().ok();
        self.views.text_edit = Some((EditSite::View(view), TextEdit::new(target, String::new(), shape), color));
        self.show_text_edit();
    }

    /// Change the text being edited (keys, typing, pointer); it is redrawn.
    pub fn with_text_edit<R>(&mut self, f: impl FnOnce(&mut TextEdit) -> R) -> Option<R> {
        let r = f(&mut self.views.text_edit.as_mut()?.1);
        self.show_text_edit();
        Some(r)
    }

    /// A key for the text being edited: Enter commits, Esc cancels.
    pub fn text_edit_key(&mut self, key: EditKey, mods: Mods) -> Result<(), String> {
        match self.with_text_edit(|e| e.key(key, mods)) {
            Some(Outcome::Commit) => self.commit_text_edit(),
            Some(Outcome::Cancel) => {
                self.cancel_text_edit();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Apply the text being edited (one undo step) and stop editing. On an error the
    /// edit ends too, with the old text kept.
    pub fn commit_text_edit(&mut self) -> Result<(), String> {
        let Some((site, edit, _)) = self.views.text_edit.take() else { return Ok(()) };
        if let EditSite::View(view) = site {
            self.view_mut(view).set_text_edit(None);
            self.hide_text_of(view, None);
        }
        let command = edit.commit(self.core.project())?;
        if let Some(c) = command {
            self.execute(c).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn cancel_text_edit(&mut self) {
        if let Some((EditSite::View(view), _, _)) = self.views.text_edit.take() {
            self.view_mut(view).set_text_edit(None);
            self.hide_text_of(view, None);
        }
    }

    fn show_text_edit(&mut self) {
        let Some((EditSite::View(view), edit, color)) = &self.views.text_edit else { return };
        let (view, g, color) = (*view, edit.geometry(), *color);
        self.view_mut(view).set_text_edit(Some((&g, color)));
    }

    /// Export the Gerber and drill files into the project folder (see [`gerber::export`]),
    /// with zones refilled and the design rules checked first. Violations don't stop the
    /// export: they come back as warnings. A missing outline or an unsaved project do.
    pub fn export_gerber(&mut self) -> Result<GerberExport, gerber::ExportError> {
        let dir = self.path.clone().ok_or(gerber::ExportError::NotSaved)?;
        let warnings = self.run_drc().violations.clone();
        let manifest = gerber::export(self.core.project(), self.core.copper(), &dir)?;
        Ok(GerberExport { dir: gerber::gerber_dir(&dir), manifest, warnings })
    }

    /// Write the schematic as a PDF (a page per sheet, see [`crate::print`]) to
    /// `<project>/output/<name>-schematic.pdf`. Returns its path; an unsaved project has
    /// no folder for it.
    pub fn export_schematic_pdf(&mut self) -> Result<std::path::PathBuf, String> {
        let dir = self.path.clone().ok_or("save the project first: the PDF goes into its output folder")?;
        self.update_connectivity(false);
        let pdf = crate::print::schematic_pdf(self.core.project(), self.core.connectivity());
        let out = dir.join("output");
        model::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let file = out.join(format!("{}-schematic.pdf", gerber::stem(self.core.project())));
        model::fs::write(&file, pdf).map_err(|e| e.to_string())?;
        Ok(file)
    }

    /// Redraw both views and their overlays in their editors' palettes (after
    /// [`crate::style::set_theme`]).
    pub fn restyle(&mut self) {
        self.restyle_editor(crate::style::Editor::Schematic);
        self.restyle_editor(crate::style::Editor::Pcb);
        // Every view is redrawn: library changes waiting for theirs are in.
        self.views.stale_library.clear();
    }

    /// Redraw the views of one editor (the sheets, or the board) with their overlays
    /// (after [`crate::style::set_editor_theme`]).
    pub fn restyle_editor(&mut self, editor: crate::style::Editor) {
        // Views not drawn yet are drawn in the palette of their time.
        let Some(scenes) = self.views.scenes.get_mut() else { return };
        let (core, project) = (&self.core, self.core.project());
        for view in scenes.sheets.iter_mut().chain([&mut scenes.board]).filter(|v| v.editor() == editor) {
            view.rebuild(project);
        }
        match editor {
            crate::style::Editor::Schematic => {
                for view in &mut scenes.sheets {
                    view.set_connectivity(core.connectivity());
                    view.set_sim(project, core.connectivity(), &self.views.sim);
                }
            }
            crate::style::Editor::Pcb => scenes.board.set_copper(project, core.copper()),
            crate::style::Editor::Simulation => {}
        }
    }

    /// Show a simulation's probes and values on the sheets (redrawn when it changes and
    /// with the connectivity).
    pub fn set_sim_overlay(&mut self, o: SimOverlay) {
        if o == self.views.sim {
            return;
        }
        self.views.sim = o;
        if let Some(scenes) = self.views.scenes.get_mut() {
            for view in &mut scenes.sheets {
                view.set_sim(self.core.project(), self.core.connectivity(), &self.views.sim);
            }
        }
    }

    pub fn sim_overlay(&self) -> &SimOverlay {
        &self.views.sim
    }

    /// Net names on the board near `visible` (the viewport) at `zoom` (pixels per mm);
    /// see [`View::update_net_labels`]. Returns true if they were redrawn.
    pub fn update_net_labels(&mut self, visible: Rect, zoom: f64) -> bool {
        let board = &mut self.views.scenes_mut(&self.core).board;
        board.update_net_labels(self.core.project(), self.core.copper(), visible, zoom)
    }

    /// Highlight the copper of these nets on the board (empty clears).
    pub fn highlight_nets(&mut self, nets: &[String]) {
        self.views.scenes_mut(&self.core).board.set_nets(self.core.copper(), nets);
    }

    /// Show the board's layers other than the active copper layer `layer` and its side as
    /// `focus` says. Returns true if changed.
    pub fn set_layer_focus(&mut self, layer: LayerId, focus: crate::view::LayerFocus) -> bool {
        let board = &mut self.views.scenes_mut(&self.core).board;
        if !board.set_layer_focus(layer, focus) {
            return false;
        }
        if !board.highlighted_nets().is_empty() {
            let nets = board.highlighted_nets().to_vec();
            board.set_nets(self.core.copper(), &nets);
        }
        true
    }

    /// The view of the root sheet.
    pub fn root(&self) -> ViewId {
        ViewId::root(self.project())
    }

    /// The root sheet's view.
    pub fn schematic(&self) -> &View {
        self.view(self.root())
    }

    /// The views of all sheets.
    pub fn sheet_views(&self) -> impl Iterator<Item = &View> {
        self.views.scenes(&self.core).sheets.iter()
    }

    /// A sheet's view or the board (the views are drawn now if nobody looked at them
    /// yet). A sheet that doesn't exist gets an empty view.
    pub fn view(&self, id: ViewId) -> &View {
        self.views.scenes(&self.core).view(id)
    }

    pub fn view_mut(&mut self, id: ViewId) -> &mut View {
        self.views.scenes_mut(&self.core).view_mut(id)
    }

    /// The project and one view, borrowed together.
    pub fn project_and_view(&mut self, id: ViewId) -> (&Project, &mut View) {
        (self.core.project(), self.views.scenes_mut(&self.core).view_mut(id))
    }

    /// Every view (all sheets, then the board) with the project.
    pub fn project_and_views(&mut self) -> (&Project, impl Iterator<Item = &mut View>) {
        let scenes = self.views.scenes_mut(&self.core);
        (self.core.project(), scenes.sheets.iter_mut().chain([&mut scenes.board]))
    }
}

/// A schematic or board view of a document, as an interaction [`Target`].
pub struct ProjectTarget<'a> {
    pub doc: &'a mut Document,
    pub view: ViewId,
}

impl Document {
    pub fn target(&mut self, view: ViewId) -> ProjectTarget<'_> {
        ProjectTarget { doc: self, view }
    }
}

/// Does dragging `ids` push copper aside (tracks and vias only)?
fn shoves(ids: &[ObjectId]) -> bool {
    !ids.is_empty() && ids.iter().all(|id| matches!(id, ObjectId::Track(_) | ObjectId::Via(_)))
}

impl ProjectTarget<'_> {
    fn run(&mut self, cmd: Command, group: Option<u64>) -> Result<(), String> {
        self.doc.execute_grouped(cmd, group).map(drop).map_err(|e| e.to_string())
    }
}

impl Target for ProjectTarget<'_> {
    type Id = ObjectId;

    fn hits(&self, p: Point, tol: Coord) -> Vec<ObjectId> {
        self.doc.view(self.view).hits(self.doc.project(), p, tol)
    }

    fn grips(&self, id: ObjectId, p: Point, tol: Coord) -> bool {
        self.doc.view(self.view).grips(self.doc.project(), id, p, tol)
    }

    fn in_rect(&self, r: Rect, crossing: bool) -> Vec<ObjectId> {
        self.doc.view(self.view).select_rect(self.doc.project(), r, crossing)
    }

    fn all(&self) -> Vec<ObjectId> {
        self.doc.view(self.view).index.ids()
    }

    fn bounds(&self, id: ObjectId) -> Option<Rect> {
        self.doc.view(self.view).index.bounds(id)
    }

    fn exists(&self, id: ObjectId) -> bool {
        self.doc.project().contains(id)
    }

    fn anchor(&self, id: ObjectId) -> Option<Point> {
        let project = self.doc.project();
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
                Some(g) if keep && self.view.kind() == ViewKind::Board && self.doc.drag_shove && shoves(&ids) => {
                    self.doc.move_shoving(ids, delta, g)?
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
                let project = self.doc.project();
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
        self.doc.close_group();
    }

    fn undo(&mut self) {
        self.doc.undo();
    }

    fn retract(&mut self, group: u64) {
        self.doc.retract(group);
    }

    fn chain(&self, id: ObjectId) -> Vec<ObjectId> {
        let p = self.doc.project();
        match id {
            ObjectId::Wire(_) | ObjectId::BusWire(_) => editor_core::query::wire_chain(p, id),
            ObjectId::Track(t) => editor_core::query::track_chain(p, t).into_iter().map(ObjectId::Track).collect(),
            _ => vec![id],
        }
    }

    fn connected(&self, id: ObjectId) -> Vec<ObjectId> {
        let p = self.doc.project();
        match id {
            ObjectId::Wire(_) | ObjectId::BusWire(_) => editor_core::query::connected_wires(p, id),
            ObjectId::Track(t) => editor_core::query::connected_tracks(p, t).into_iter().map(ObjectId::Track).collect(),
            _ => vec![id],
        }
    }

    fn drag_axis(&self, ids: &[ObjectId]) -> Option<Point> {
        let p = self.doc.project();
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

    fn highlight(&mut self, selection: &[ObjectId], hover: Option<ObjectId>) {
        let (project, view) = self.doc.project_and_view(self.view);
        view.set_highlight(project, selection, hover);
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
