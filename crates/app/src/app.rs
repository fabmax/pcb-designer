//! Main window: menu, side panels, docked schematic / PCB / library editors, status bar.
//!
//! Focus is either a project view (schematic or PCB) or a library tab; the side panels,
//! keyboard shortcuts and Save follow the focus.

use std::path::PathBuf;
use web_time::{Duration, Instant};

use editor_core::Command;
use editor_core::clip::Clip;
use editor_core::query::{PartState, part_statuses};
use egui::{RichText, WidgetText};
use egui_tiles::{Behavior, Container, SimplificationOptions, Tile, TileId, Tiles, Tree, UiResponse};
use model::*;
use view::hint::Hint;
use view::item::Item;

use crate::file_dialog::{Dialog, Kind};
use crate::recovery;
use view::pcb_tools::{PcbPlacer, PcbSettings, PcbTool};
use view::sch_tools::{SchPlacer, SchSettings, SchTool};

use crate::name_prompt::NamePrompt;
use crate::sheet_picker::SheetPicker;
use view::drawing::Draw;
use view::project_libs;
use view::tools::Tool;
use view::{Document, Interaction, KeyAction, LibraryDoc, ViewId, ViewKind};

use crate::agent::{Agent, Job};
use crate::canvas::{self, Canvas, CanvasResources};
use crate::clipboard;
use crate::dock::{Dock, DropZone, Group as DockGroup, Panel, Side, Unseen};
use crate::icons::{self, Icon};
use crate::item_tabs;
use crate::keymap::{Action, Context, Keymap, Shortcut};
use crate::kicad_import::{ImportAction, KicadImport, KicadUi, Origin};
use crate::library::{self, ItemEditor, ItemTab, LibTabs, LibraryEditor, LibraryRef, Open, PROJECT_LIB};
use crate::menu::{self, Cmd, Menu, MenuState};
use crate::messages;
use crate::nets_ui::{NetsAct, NetsPanel};
use crate::outputs::{self, GerberAct, GerberPane, Outputs};
use crate::pcb_ui;
use crate::plot_ui::PlotAct;
use crate::project_panel::{self, Group, NodeId, Owner, ProjectPanel, TreeNode};
use crate::properties::Properties;
use crate::sch_ui;
use crate::script::Script;
use crate::settings::Settings;
use crate::settings_ui::{AgentCmd, AgentStatus, Page as SettingsPage, SettingsWindow};
use crate::sim_ui::{SimAct, SimPanel, SimUi};
use crate::theme;
#[cfg(target_os = "macos")]
use crate::title_bar;
use crate::toolbar;
use crate::units::{self, GridKind};
use crate::workspace::{self, ItemRef, ItemState, LibRef, TabRef, TreeRef, ViewState, Workspace};
use view::sim_overlay::{self, ProbeTarget};

pub enum Startup {
    Open(PathBuf),
    /// Import a KiCad project (`.kicad_pro`) as a new, unsaved project.
    ImportKicad(PathBuf),
    Example(view::demo::Example),
    Empty,
    /// The project of the last window closed (`Settings::last_project`), else empty.
    Last,
    Stress(usize),
}

pub struct Options {
    pub startup: Startup,
    /// Save a screenshot of the whole window to this file and exit (development aid).
    pub screenshot: Option<String>,
    /// Frames to render before taking the screenshot.
    pub screenshot_frames: u32,
    /// Select everything in the schematic before the screenshot (shows highlights).
    pub select: Option<String>,
    /// Key bindings from `--keymap` (instead of the saved ones).
    pub keymap: Option<Keymap>,
    /// Start the MCP server on this port.
    pub mcp: Option<u16>,
    /// Library files to add to the project (and show in tabs).
    pub library: Vec<PathBuf>,
    /// Open this part, symbol or footprint (by name) of the last library.
    pub show: Vec<String>,
    /// KiCad library folders (default: the KiCad installation).
    pub kicad_paths: Vec<PathBuf>,
    /// KiCad symbols (`Lib:Name`) and footprints (`footprint:Lib:Name`) to pick for import.
    pub kicad_pick: Vec<String>,
    /// Import the picks at startup (otherwise the import window opens with them).
    pub kicad_import: bool,
    /// Open the import window with this search.
    pub kicad_query: Option<String>,
    /// Start with schematic and PCB side by side instead of as tabs.
    pub side_by_side: bool,
    /// Panels to open (`messages`, `board_setup`, …; development aid for screenshots).
    pub panels: Vec<String>,
    /// Scripted input, see [`crate::script`].
    pub script: Option<String>,
    /// The window's frame at the start (the project's, or off the window that opened it).
    pub window: Option<crate::settings::WindowState>,
}

impl Options {
    /// Starts with `startup` and nothing else.
    pub fn new(startup: Startup) -> Options {
        Options {
            startup,
            screenshot: None,
            screenshot_frames: 30,
            select: None,
            keymap: None,
            mcp: None,
            library: Vec::new(),
            show: Vec::new(),
            kicad_paths: Vec::new(),
            kicad_pick: Vec::new(),
            kicad_import: false,
            kicad_query: None,
            panels: Vec::new(),
            script: None,
            side_by_side: false,
            window: None,
        }
    }
}

/// The name of a new project (until it's saved in a folder, whose name it then takes).
const UNTITLED: &str = "Untitled";

/// The name dialog's state: renaming a library item or a sheet, or naming a new sheet
/// (all from the Project panel).
struct Rename {
    what: Naming,
    text: String,
    focused: bool,
}

#[derive(Clone)]
enum Naming {
    /// A library item, by library key.
    Item(u64, ObjectId),
    /// A category of a library's group (parts, symbols or footprints), by library key.
    Category(u64, project_panel::Group, String),
    Sheet(Id),
    /// The project.
    Project,
    /// A new sheet below this one.
    NewSheet(Id),
    /// A simulation (analysis).
    Analysis(Id),
    /// A new folder in this one (Files panel).
    #[cfg(target_arch = "wasm32")]
    NewFolder(PathBuf),
    /// A file or folder of the Files panel.
    #[cfg(target_arch = "wasm32")]
    RenamePath(PathBuf),
}

/// Content of a dock tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    /// A schematic sheet or the board.
    View(ViewId),
    /// A library item, by [`ItemTab::id`].
    Item(u64),
    /// The Gerber export, read back from disk (read-only).
    Gerber,
    /// A simulation's output (plot or table), by analysis.
    Simulation(Id),
}

/// One editor pane: camera + interaction state for a view of the document.
pub(crate) struct Pane {
    pub view: ViewId,
    pub canvas: Canvas,
    pub it: Interaction<ObjectId>,
    /// A press landed on the text being edited: drags select in it.
    pub text_drag: bool,
    /// The corner handle under the pointer (board: a selected zone, keepout or drawing).
    pub grip_hover: Option<(ObjectId, view::handles::Grip)>,
    /// A corner handle being dragged.
    pub grip_drag: Option<GripDrag>,
    /// The list a long press opened of what lies under the pointer.
    pub pick: Option<PickMenu>,
    /// When and where (screen) the last press of a board tool was: a second one soon
    /// after at the same spot is a double click (see [`PcbPlacer::again`]).
    last_press: Option<(f64, egui::Pos2)>,
}

/// What lies where a long press was (world `at`, screen `pos`), named, to pick one from.
pub(crate) struct PickMenu {
    at: Point,
    pos: egui::Pos2,
    items: Vec<(ObjectId, String)>,
}

/// How long a press without moving takes to open the [`PickMenu`] (seconds).
const LONG_PRESS: f64 = 0.5;

/// A corner handle drag: the object as it was, the handle, its offset from the pointer,
/// the undo group, the snap points (built once at the start; the board's, a sheet snaps to
/// the grid) and whether it moved yet.
pub(crate) struct GripDrag {
    original: Object,
    grip: view::handles::Grip,
    offset: Point,
    group: u64,
    snap: Option<view::measure::BoardSnap>,
    moved: bool,
    start: egui::Pos2,
    /// Where the handle is (snapped), once it moved: for the position readout.
    at: Option<Point>,
}

impl Pane {
    fn new(view: ViewId) -> Self {
        let (grid, fine) = match view.kind() {
            ViewKind::Schematic => (1.27, 0.635),
            ViewKind::Board => (0.5, 0.1),
        };
        let canvas = Canvas::new(view::view::editor_of(view.kind()), grid as f32);
        let mut it = Interaction::new(mm(grid));
        it.fine = mm(fine);
        Pane { view, canvas, it, text_drag: false, grip_hover: None, grip_drag: None, pick: None, last_press: None }
    }
}

/// The [`PickMenu`] of `pane`, if open: hovering an entry highlights its object, a click
/// selects it; Esc or a click elsewhere closes it.
fn pick_menu(ui: &egui::Ui, pane: &mut Pane, doc: &mut Document, view: ViewId) {
    let Some(menu) = &pane.pick else { return };
    let mut hovered = None;
    let mut chosen = None;
    let area = egui::Area::new(egui::Id::unique("pick_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(menu.pos + egui::vec2(8.0, 8.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("Select").color(theme::text_dim()));
                for &(id, ref name) in &menu.items {
                    let selected = pane.it.selection == [id];
                    let r = ui.selectable_label(selected, name);
                    if r.hovered() {
                        hovered = Some(id);
                    }
                    if r.clicked() {
                        chosen = Some(id);
                    }
                }
            });
        });
    let at = menu.at;
    let (escape, pressed) = ui.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.any_pressed()));
    let outside = pressed && !area.response.contains_pointer();
    if let Some(id) = chosen {
        pane.it.pick(&mut doc.target(view), id, at);
    }
    if chosen.is_some() || escape || outside {
        pane.pick = None;
        pane.it.hover = None;
    } else {
        pane.it.hover = hovered;
    }
    pane.it.refresh(&mut doc.target(view));
}

/// The panes of the board and of the schematic sheets (made when first needed). Sheet
/// panes share their grid settings.
pub(crate) struct Panes {
    list: Vec<Pane>,
}

impl Panes {
    fn new() -> Self {
        Panes { list: vec![Pane::new(ViewId::Board)] }
    }

    /// The pane of `view`, made if there is none yet.
    pub fn get(&mut self, view: ViewId) -> &mut Pane {
        let i = match self.list.iter().position(|p| p.view == view) {
            Some(i) => i,
            None => {
                let mut pane = Pane::new(view);
                if let Some(other) = self.list.iter().find(|p| p.view.kind() == view.kind()) {
                    pane.it.grid = other.it.grid;
                    pane.it.fine = other.it.fine;
                    pane.it.snap = other.it.snap;
                    pane.canvas.background.grid = other.canvas.background.grid;
                }
                self.list.push(pane);
                self.list.len() - 1
            }
        };
        &mut self.list[i]
    }

    pub fn find(&self, view: ViewId) -> Option<&Pane> {
        self.list.iter().find(|p| p.view == view)
    }

    /// The selection in `view`.
    pub fn selection(&self, view: ViewId) -> Vec<ObjectId> {
        self.find(view).map(|p| p.it.selection.clone()).unwrap_or_default()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Pane> {
        self.list.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        self.list.iter_mut()
    }

    /// Grid settings changed in one schematic pane apply to all.
    fn share_grid(&mut self, from: ViewId) {
        let Some(p) = self.find(from) else { return };
        let (grid, fine, snap, bg) = (p.it.grid, p.it.fine, p.it.snap, p.canvas.background.grid);
        for q in self.list.iter_mut().filter(|q| q.view.kind() == from.kind()) {
            q.it.grid = grid;
            q.it.fine = fine;
            q.it.snap = snap;
            q.canvas.background.grid = bg;
        }
    }

    /// Drop the panes of sheets that no longer exist.
    fn retain_sheets(&mut self, project: &Project) {
        self.list.retain(|p| p.view.sheet().is_none_or(|s| project.schematic.sheets.contains(s)));
    }
}

/// An item tab's item in the workspace.
fn item_ref(open: Open) -> ItemRef {
    match open {
        Open::Item(Item::Symbol(id)) => ItemRef::Symbol(id),
        Open::Item(Item::Footprint(id)) => ItemRef::Footprint(id),
        Open::Part(id) => ItemRef::Part(id),
    }
}

fn open_of_ref(item: ItemRef) -> Open {
    match item {
        ItemRef::Symbol(id) => Open::Item(Item::Symbol(id)),
        ItemRef::Footprint(id) => Open::Item(Item::Footprint(id)),
        ItemRef::Part(id) => Open::Part(id),
    }
}

/// Runs after a save that waited for a file dialog: what the save interrupted (an
/// export, closing, opening another project).
type Then = Box<dyn FnOnce(&mut PcbApp)>;

/// Runs when a modal [`crate::ask::Prompt`] is answered.
type OnAsk = Box<dyn FnOnce(&mut PcbApp, crate::ask::Answer)>;

/// Result of a save attempt: saved synchronously, opened a Save As file dialog (which
/// runs `then` when answered), or failed / blocked by another open file dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveOutcome {
    Saved,
    DialogOpened,
    Failed,
}

/// Something with unsaved changes: the project or a library (by key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unsaved {
    Project,
    Library(u64),
}

/// An in-progress window close: what's left to save before the window closes (the rest
/// was saved or discarded).
struct CloseFlow {
    to_save: std::collections::VecDeque<Unsaved>,
}

/// What to do with the path a file dialog answers.
enum Chosen {
    OpenProject,
    ImportKicadProject,
    /// The folder to write the KiCad project into.
    ExportKicadProject,
    /// The folder to write a library's KiCad libraries into.
    ExportKicadLibrary(u64),
    SaveProject(Option<Then>),
    NewLibrary,
    AddLibrary,
    SaveLibrary(u64, Option<Then>),
    SaveBuiltinCopy(u64, Option<Then>),
    /// Point the missing library file at the chosen one.
    LocateLibrary(PathBuf),
    /// The SVG the Image tool places, on the board or else the schematic.
    Image {
        board: bool,
    },
}

/// A part dragged from the Project tree or the Parts panel onto a canvas. Over a canvas
/// that places it (a sheet for schematic parts, the board for board parts) it starts the
/// Place tool there; the release places it, and the tool stays on.
#[derive(Clone, Debug)]
struct PartDrag {
    owner: Owner,
    part: Id,
    name: String,
    board: bool,
    /// The canvas under the pointer that takes the part (set while drawing it).
    over: Option<ViewId>,
    /// Where the drag started the Place tool.
    started: Option<ViewId>,
    /// The release placed the part.
    dropped: bool,
}

/// What the net highlights were made of: the sheet shown last, the board's and its
/// selections, the document revision and the net being routed.
type HighlightKey = (ViewId, Vec<ObjectId>, Vec<ObjectId>, u64, Option<String>);

/// Work the tab tree asks for while it is drawn (when it can't borrow all of
/// `PcbApp`), done right after.
enum Deferred {
    /// A tab's close button was clicked.
    Close(Tab),
    /// A sheet symbol was double-clicked: open its sheet.
    EnterSheet(Id),
    Gerber(GerberAct),
    Plot(PlotAct),
    /// Picked in a canvas's context menu.
    Action(Action),
    /// An item tab asked to open another item ("Edit footprint" of a part).
    Navigate(u64, Open),
    /// "Tune R1" in a schematic's context menu: a tuner row for the component.
    Tune(Id),
    /// "Place remaining units" in a schematic's context menu: of this component.
    PlaceRemaining(Id),
    /// The Image tool was picked: ask for the file (board or schematic).
    PickImage {
        board: bool,
    },
}

/// Which editor takes keyboard shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    /// The project pane [`PcbApp::active`].
    Project,
    /// A library item tab, by [`ItemTab::id`] (the Project Library's too).
    Item(u64),
    /// The Gerber tab: it takes the measure keys; other view keys do nothing.
    Gerber,
    /// A simulation's output tab: fit and Esc; other view keys do nothing.
    Simulation(Id),
}

impl Focus {
    fn item(self) -> Option<u64> {
        if let Focus::Item(tab) = self { Some(tab) } else { None }
    }
}

pub struct PcbApp {
    tree: Tree<Tab>,
    /// The project: its document, edited as the Project Library in its tab (key
    /// [`PROJECT_LIB`]) and as schematic and board in the panes.
    /// The project and its loaded libraries, without GUI state (`session::Session`).
    session: session::Session,
    /// The item tabs of the Project Library and of each loaded library (by its key).
    project_tabs: LibTabs,
    lib_tabs: Vec<LibTabs>,
    panes: Panes,
    /// The project pane worked on: it takes keyboard shortcuts while `focus` is
    /// [`Focus::Project`], and stays the target of project actions while it isn't.
    active: ViewId,
    focus: Focus,
    /// The sheet shown last (where new sheets and placed parts go when the board is active).
    last_sheet: Option<Id>,
    /// Text a keyboard paste brought this frame.
    paste_text: Option<String>,
    /// Clip text to put on the system clipboard at the end of the frame.
    copy_out: Option<String>,
    /// The clip being carried and the view it was pasted into; it moves to the sheet
    /// under the pointer.
    carry_clip: Option<(ViewId, Clip)>,
    /// A part dragged from the Project tree or the Parts panel.
    part_drag: Option<PartDrag>,
    hovered: Option<ViewId>,
    properties: Properties,
    /// The tab group a closed view was in, to reopen it there.
    view_groups: Vec<(ViewId, TileId)>,
    status: Option<(String, Instant)>,
    title: String,
    revision: u64,
    screenshot: Option<(String, u32)>,
    allow_close: bool,
    /// In-progress window close sequence (asking about unsaved project/libraries).
    closing: Option<CloseFlow>,
    /// Open modal question dialog (save, confirm, where to open).
    ask: Option<crate::ask::Prompt<OnAsk>>,
    keymap: Keymap,
    settings: Settings,
    /// The settings as this app last loaded or saved them: a save writes only what
    /// changed since (other running instances save theirs too).
    settings_base: Settings,
    settings_win: SettingsWindow,
    /// The port `--mcp` / `--mcp-port` gave (over the settings' one, for this run).
    mcp_port: Option<u16>,
    /// The Nets panel's state.
    nets: NetsPanel,
    sim: SimPanel,
    parts: crate::parts_ui::PartsPanel,
    /// A panel button being dragged to another place in the bars.
    dock_drag: Option<Panel>,
    /// Where the bars' groups were drawn this frame (drop targets).
    drop_zones: Vec<DropZone>,
    /// The tool settings changed (saved a second later).
    tools_changed: Option<Instant>,
    /// The tools' remembered style choices by family (the project's, in its workspace).
    tools: std::collections::BTreeMap<String, serde_json::Value>,
    /// The main window as of the last frame (saved on quit).
    window_state: Option<crate::settings::WindowState>,
    /// The report of the last KiCad project import, shown until dismissed.
    import_report: Option<ImportReport>,
    agent: Agent,
    kicad: KicadImport,
    /// KiCad's libraries (folders, catalog, downloads): the import window shows them,
    /// agents search and import from them.
    kicad_libs: session::KicadLibraries,
    /// LCSC's parts as a source (replaced when the settings move its cache).
    #[cfg(not(target_arch = "wasm32"))]
    lcsc: std::sync::Arc<session::lcsc::Lcsc>,
    /// Schematic creation tools.
    sch: SchPlacer,
    /// Asking for the name of a new bus or of a signal leaving one.
    name_prompt: Option<NamePrompt>,
    /// "Move to sheet…" asking for the sheet.
    sheet_picker: Option<SheetPicker>,
    /// Help → About, while it's open.
    about: Option<crate::about::About>,
    /// Array mode opened the Properties panel: the item tab and the panel it
    /// replaced, shown again when the mode ends.
    array_dock: Option<(u64, Option<Panel>)>,
    /// The dock as last saved (the live one is in `settings`).
    saved_dock: Dock,
    /// The panels: which are open, where, their sizes (the project's, in its workspace).
    dock: Dock,
    /// The Project panel's tree.
    project_tree: ProjectPanel,
    /// Renaming a library item (from the Project panel).
    rename: Option<Rename>,
    /// The browser's Files panel.
    #[cfg(target_arch = "wasm32")]
    files: crate::files_panel::FilesPanel,
    /// Problems not seen in the Messages panel yet.
    unseen: Unseen,
    /// Board creation tools.
    pcb: PcbPlacer,
    /// Inputs of the current net highlights (to skip unchanged frames).
    probe_key: Option<HighlightKey>,
    /// Each view's selection as of the last sync ([`Self::sync_selection`]).
    synced: Vec<(ViewId, Vec<ObjectId>)>,
    script: Option<Script>,
    /// Commands picked in the native menu, run in the next `ui`.
    menu_cmds: Vec<Cmd>,
    /// The Gerber export folder (Project panel: Outputs).
    outputs: Outputs,
    /// The project folder `outputs` was scanned for, and whether the window had focus.
    outputs_scanned: Option<Option<PathBuf>>,
    window_focused: bool,
    /// The export is older than the design (as of this frame).
    outputs_outdated: bool,
    gerber: GerberPane,
    /// What the tab tree asked for while it was drawn.
    deferred: Vec<Deferred>,
    /// The open file dialog (they don't block the frame, see `file_dialog`).
    file_dialog: Dialog<Chosen>,
    egui_ctx: egui::Context,
    /// This app's recovery copy of unsaved changes (not in scripted runs).
    recovery: Option<recovery::Slot>,
    /// Recovery copies crashed apps left, to offer one after the other.
    recover: Vec<recovery::Entry>,
    /// Counts item tab uses ([`ItemTab::used`]).
    tab_clock: u64,
    /// The Messages panel's tab, and whether the panel was open last frame.
    message_tab: messages::Category,
    messages_open: bool,
    #[cfg(target_os = "macos")]
    native_menu: crate::native_menu::NativeMenu,
    pointer_filter: crate::pointer_filter::PointerFilter,
    #[cfg(target_os = "macos")]
    title_bar: title_bar::TitleBar,
    #[cfg(windows)]
    title_bar: crate::win_title_bar::TitleBar,
}

impl PcbApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: Options) -> Self {
        crate::settings::migrate_library_cache();
        let mut settings = Settings::load();
        let mut settings_base = settings.clone();
        // The project's panels come with its workspace (`restore_workspace`).
        let mut dock = Dock::default();
        dock.normalize();
        view::style::set_theme(settings.theme);
        for e in view::style::Editor::ALL {
            view::style::set_editor_theme(e, settings.editor_themes.get(&e).copied());
        }
        view::style::set_layer_colors(settings.layer_colors());
        units::set_unit(settings.unit);
        // ⌘+ / ⌘− zoom the canvases, not the UI (Settings → Appearance → UI scale).
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        cc.egui_ctx.set_zoom_factor(settings.ui_scale());
        theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx);
        theme::apply_to_window(&cc.egui_ctx);
        let keymap = opts.keymap.unwrap_or_else(|| settings.keymap());
        let rs = cc.wgpu_render_state.as_ref().expect("wgpu renderer");
        CanvasResources::install(rs);

        let mut status = None;
        let mut import_report = None;
        let doc = match opts.startup {
            Startup::Open(path) => match Document::open(&path) {
                Ok(doc) => {
                    settings.add_recent(doc.path.as_deref().unwrap_or(&path));
                    let _ = settings.save_changes(&mut settings_base);
                    doc
                }
                Err(e) => {
                    status = Some((format!("Could not open {}: {e}", path.display()), Instant::now()));
                    Document::new(Project::new(UNTITLED))
                }
            },
            Startup::ImportKicad(path) => match kicad::import_project(&path) {
                Ok(import) => {
                    import_report = Some(ImportReport::new(&path, import.report));
                    Document::new(import.project)
                }
                Err(e) => {
                    status = Some((format!("KiCad import failed: {e}"), Instant::now()));
                    Document::new(Project::new(UNTITLED))
                }
            },
            Startup::Example(example) => example_document(example),
            Startup::Empty => Document::new(Project::new(UNTITLED)),
            Startup::Last => match settings.last_project.clone().map(|p| (Document::open(&p), p)) {
                Some((Ok(doc), _)) => doc,
                Some((Err(e), p)) => {
                    status = Some((format!("Could not open the last project {}: {e}", p.display()), Instant::now()));
                    Document::new(Project::new(UNTITLED))
                }
                None => Document::new(Project::new(UNTITLED)),
            },
            Startup::Stress(n) => {
                let t = Instant::now();
                let doc = Document::new(view::demo::stress_project(n));
                log::info!("generated {n} components in {:?}", t.elapsed());
                doc
            }
        };
        let root = doc.root();
        let opened = doc.path.is_some();
        let mcp_port = opts.mcp.unwrap_or(settings.mcp.port);
        let start_mcp = opts.mcp.is_some() || (settings.mcp.start && opts.screenshot.is_none());
        let kicad_root = settings.kicad_dir();
        // LCSC's parts as a source: the import window and agents share it.
        #[cfg(not(target_arch = "wasm32"))]
        let lcsc = lcsc_service(&settings);
        let mut kicad = KicadImport::new(
            #[cfg(not(target_arch = "wasm32"))]
            lcsc.clone(),
        );
        kicad.set_lcsc(!settings.no_lcsc);
        let mut kicad_libs = session::KicadLibraries::new(opts.kicad_paths.clone(), kicad_root.clone());
        kicad_libs.set_folders(&settings.kicad_folders);
        // Its background work (scans, downloads) repaints when it has news.
        let repaint = cc.egui_ctx.clone();
        kicad_libs.set_wake(std::sync::Arc::new(move || repaint.request_repaint()));
        // Remembered tool settings come with the project's workspace.
        let sch = SchPlacer::default();
        let pcb = PcbPlacer::default();
        let tree = if opts.side_by_side { side_by_side_tree(root) } else { default_tree(root) };
        let mut app = Self {
            tree,
            session: session::Session::with_builtin(doc, LibraryDoc::new(builtin::builtin_library())),
            project_tabs: LibTabs::new(PROJECT_LIB),
            lib_tabs: Vec::new(),
            panes: Panes::new(),
            active: root,
            last_sheet: root.sheet(),
            focus: Focus::Project,
            deferred: Vec::new(),
            file_dialog: Dialog::default(),
            egui_ctx: cc.egui_ctx.clone(),
            recovery: None,
            recover: Vec::new(),
            tab_clock: 0,
            message_tab: messages::Category::default(),
            messages_open: false,
            paste_text: None,
            copy_out: None,
            carry_clip: None,
            part_drag: None,
            hovered: None,
            properties: Properties::default(),
            outputs: Outputs::default(),
            outputs_scanned: None,
            window_focused: true,
            outputs_outdated: false,
            gerber: GerberPane::default(),
            view_groups: Vec::new(),
            status,
            title: String::new(),
            revision: u64::MAX,
            screenshot: opts.screenshot.map(|p| (p, opts.screenshot_frames)),
            allow_close: false,
            closing: None,
            ask: None,
            keymap,
            settings,
            settings_base,
            settings_win: SettingsWindow::default(),
            mcp_port: opts.mcp,
            tools_changed: None,
            tools: Default::default(),
            nets: NetsPanel::default(),
            sim: SimPanel::default(),
            parts: Default::default(),
            dock_drag: None,
            drop_zones: Vec::new(),
            import_report,
            agent: Agent::new(mcp_port),
            kicad,
            kicad_libs,
            #[cfg(not(target_arch = "wasm32"))]
            lcsc,
            sch,
            name_prompt: None,
            sheet_picker: None,
            about: None,
            array_dock: None,
            saved_dock: Dock::default(),
            dock,
            window_state: opts.window,
            project_tree: ProjectPanel::default(),
            rename: None,
            #[cfg(target_arch = "wasm32")]
            files: Default::default(),
            unseen: Unseen::default(),
            pcb,
            probe_key: None,
            synced: Vec::new(),
            script: None,
            menu_cmds: Vec::new(),
            #[cfg(target_os = "macos")]
            native_menu: crate::native_menu::NativeMenu::new(&cc.egui_ctx),
            pointer_filter: Default::default(),
            #[cfg(any(target_os = "macos", windows))]
            title_bar: Default::default(),
        };
        match opts.script.as_deref().map(Script::parse) {
            Some(Ok(mut s)) => {
                if !opts.show.is_empty() {
                    s.keep_tab();
                }
                app.script = Some(s);
            }
            Some(Err(e)) => eprintln!("script: {e}"),
            None => {}
        }
        // The built-in library is always available (the session loaded it; saved only
        // with "Save as").
        app.sync_libraries();
        for path in &opts.library {
            app.add_library_file(&project_libs::absolute(path), false);
        }
        for name in &opts.kicad_pick {
            match name.strip_prefix("footprint:") {
                Some(f) => app.kicad.pick_footprint(f),
                None => KicadUi::of(&mut app.kicad_libs, &mut app.kicad).pick_symbol(name),
            }
        }
        if let Some(q) = &opts.kicad_query {
            let (fp, q) = q.strip_prefix("footprint:").map_or((false, q.as_str()), |q| (true, q));
            app.kicad.set_query(q, fp);
            app.kicad.open = true;
        }
        if app.kicad.has_picks() {
            if opts.kicad_import {
                let req = app.kicad.pending_request();
                app.run_kicad_import(None, req);
            } else {
                app.kicad.open = true;
            }
        }
        for name in &opts.show {
            if name == "about" {
                app.about = Some(crate::about::About::default());
            } else if let Some(rest) = name.strip_prefix("kicad").filter(|r| r.is_empty() || r.starts_with(':')) {
                app.kicad.open_searching(Origin::Kicad, rest.strip_prefix(':').unwrap_or(""), false);
            } else if let Some(rest) = name.strip_prefix("lcsc") {
                app.kicad.open_searching(Origin::Lcsc, rest.strip_prefix(':').unwrap_or(""), false);
            } else if name == "gerber" {
                app.refresh_outputs();
                app.open_gerber(None);
            } else if let Some(rest) = name.strip_prefix("simulation") {
                let setup = &app.doc().project().schematic.simulation;
                let a = match rest.strip_prefix(':') {
                    Some(n) => setup.analyses.iter().find(|a| a.name == n),
                    None => setup.analyses.first(),
                };
                match a.map(|a| a.id) {
                    Some(id) => {
                        app.sim.current = Some(id);
                        app.open_analysis(id, false, true);
                    }
                    None => eprintln!("no simulation {name:?}"),
                }
            } else if let Some(page) = name.strip_prefix("settings") {
                let page = page.strip_prefix(':').and_then(SettingsPage::parse);
                app.settings_win.show(page, &mut app.settings);
            } else {
                app.show_by_name(name);
            }
        }
        for name in &opts.panels {
            match Panel::parse(name) {
                Some(p) => app.dock.show(p),
                None => eprintln!("unknown panel {name:?}"),
            }
        }
        app.saved_dock = app.dock.clone();
        if start_mcp {
            app.agent.start(&cc.egui_ctx);
        }
        // Scripted runs only with a throwaway settings folder.
        let scripted = app.screenshot.is_some() || app.script.is_some();
        if (!scripted || std::env::var_os("PCB_DESIGNER_CONFIG").is_some())
            && let Some(root) = recovery::root()
        {
            app.recover = recovery::left_over(&root);
            app.recovery = recovery::Slot::new(&root).inspect_err(|e| log::warn!("no recovery copies: {e}")).ok();
        }
        // The project's saved tabs and cameras (the command line's layout wins).
        if opened && !opts.side_by_side {
            app.restore_workspace();
        }
        // Development aid for screenshots: "all" or a reference designator.
        match opts.select.as_deref() {
            Some("all") => app.panes.get(root).it.key(&mut app.session.project.doc.target(root), KeyAction::SelectAll),
            Some(refdes) => {
                let p = app.session.project.doc.project();
                let symbols: Vec<&SymbolInstance> = p
                    .schematic
                    .component_by_refdes(refdes)
                    .map(|c| p.schematic.symbols_of(c.id).collect())
                    .unwrap_or_default();
                let view = symbols.first().map_or(root, |s| ViewId::Sheet(s.sheet));
                let ids = symbols.iter().filter(|s| ViewId::Sheet(s.sheet) == view).map(|s| ObjectId::Symbol(s.id));
                let ids = ids.collect();
                app.show_view(view);
                app.panes.get(view).it.set_selection(&mut app.session.project.doc.target(view), ids);
            }
            None => {}
        }
        app
    }

    /// The schematic sheet being worked on: the active view's, else the one shown last.
    fn sheet_view(&self) -> ViewId {
        let doc = &self.doc();
        match self.active {
            ViewId::Sheet(_) => self.active,
            ViewId::Board => match self.last_sheet {
                Some(s) if doc.project().schematic.sheets.contains(s) => ViewId::Sheet(s),
                _ => doc.root(),
            },
        }
    }

    /// Title of a view's tab: the sheet's name ("Schematic" for the root sheet), "PCB".
    fn view_title(project: &Project, view: ViewId) -> String {
        match view {
            ViewId::Board => "PCB".into(),
            ViewId::Sheet(s) => match project.schematic.sheets.get(s) {
                Some(sheet) if !sheet.is_root() => sheet.name.clone(),
                _ => "Schematic".into(),
            },
        }
    }

    /// After drawing a bus or a wire to a bus entry, ask for the missing name and add
    /// the label.
    fn name_prompt_ui(&mut self, ctx: &egui::Context) {
        if self.name_prompt.is_none() && self.sheet_picker.is_none() {
            let grid = self.panes.get(self.sheet_view()).it.grid;
            self.name_prompt = self.sch.take_prompt(&mut self.session.project.doc, grid).map(NamePrompt::new);
        }
        let Some(dialog) = &mut self.name_prompt else { return };
        let Some(answer) = dialog.ui(ctx) else { return };
        let command = answer.map(|name| dialog.prompt.label(&name));
        self.name_prompt = None;
        match command {
            Some(Ok(cmd)) => {
                if let Err(e) = self.doc_mut().execute(cmd) {
                    self.set_status(e.to_string());
                }
            }
            Some(Err(e)) => self.set_status(e),
            None => {}
        }
    }

    /// "Move to sheet…": ask where the active sheet's selection goes.
    /// The selected objects of the sheet being edited, which "Move to sheet…" takes.
    fn movable_to_sheet(&self) -> Vec<ObjectId> {
        let view = self.sheet_view();
        let Some(from) = view.sheet() else { return Vec::new() };
        movable_ids(self.doc().project(), &self.panes.selection(view), from)
    }

    fn move_to_sheet(&mut self) {
        let Some(from) = self.sheet_view().sheet() else { return };
        let ids = self.movable_to_sheet();
        if ids.is_empty() {
            return self.set_status("Select schematic objects to move to another sheet");
        }
        match SheetPicker::new(self.doc().project(), ids, from) {
            Some(p) => self.sheet_picker = Some(p),
            None => self.set_status("There is no other sheet to move them to"),
        }
    }

    /// The sheet picker's dialog; once a sheet is chosen, move the objects there and let
    /// them follow the pointer on it (Esc undoes the move).
    fn sheet_picker_ui(&mut self, ctx: &egui::Context) {
        let Some(picker) = &mut self.sheet_picker else { return };
        let Some(answer) = picker.ui(ctx) else { return };
        let ids = std::mem::take(&mut picker.ids);
        self.sheet_picker = None;
        let Some(target) = answer else { return };
        let from = self.sheet_view();
        let group = view::interaction::new_group();
        let renamed = match self.move_to_sheet_cmd(ids.clone(), target, group) {
            Ok(n) => n,
            Err(e) => return self.set_status(e),
        };
        let doc = &mut self.session.project.doc;
        let pane = self.panes.get(from);
        pane.it.set_selection(&mut doc.target(from), Vec::new());
        let to = ViewId::Sheet(target);
        self.show_view(to);
        let doc = &mut self.session.project.doc;
        let carried: Vec<ObjectId> = ids.into_iter().filter(|id| !matches!(id, ObjectId::SymbolField(_))).collect();
        let anchor = carried.iter().find_map(|&id| view::interaction::reference_point(doc.project(), id));
        let anchor = anchor.unwrap_or_default();
        self.panes.get(to).it.carry(&mut doc.target(to), carried, anchor, anchor, group);
        let path = doc.project().schematic.display_path(target);
        self.set_status(format!("Moved to {path}{}. Click to place them, Esc undoes the move", renamed_note(renamed)));
    }

    /// Run [`Command::MoveToSheet`] as part of undo `group`. Returns how many nets lost
    /// their name by it (the move doesn't fix connections, it tells about them).
    fn move_to_sheet_cmd(&mut self, ids: Vec<ObjectId>, sheet: Id, group: u64) -> Result<usize, String> {
        let doc = &mut self.session.project.doc;
        let nets = |doc: &mut Document| -> std::collections::HashSet<String> {
            doc.current_connectivity().nets.iter().map(|n| n.name.clone()).filter(|n| !n.is_empty()).collect()
        };
        let before = nets(doc);
        doc.execute_grouped(Command::MoveToSheet { ids, sheet }, Some(group)).map_err(|e| e.to_string())?;
        Ok(before.difference(&nets(doc)).count())
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }

    fn busy(&self) -> bool {
        self.panes.iter().any(|p| !p.it.is_idle()) || self.all_libs().any(|l| l.tabs.iter().any(|t| !t.it.is_idle()))
    }

    /// A library editor by key, including the Project Library's.
    /// The project document (also edited as the Project Library in its tab).
    fn doc(&self) -> &Document {
        &self.session.project.doc
    }

    fn doc_mut(&mut self) -> &mut Document {
        &mut self.session.project.doc
    }

    /// The document with a text being edited in place: the project's or a library's.
    fn editing_doc(&mut self) -> Option<&mut Document> {
        if self.session.project.doc.text_edit().is_some() {
            return Some(&mut self.session.project.doc);
        }
        self.libs_mut().into_iter().map(|l| &mut l.lib.doc).find(|d| d.text_edit().is_some())
    }

    /// The project's own library with its tabs.
    fn project_ref(&self) -> LibraryRef<'_> {
        LibraryRef { lib: &self.session.project, ui: &self.project_tabs }
    }

    fn project_editor(&mut self) -> LibraryEditor<'_> {
        LibraryEditor { lib: &mut self.session.project, ui: &mut self.project_tabs }
    }

    /// The loaded libraries (not the project's own) with their tabs.
    fn libs(&self) -> impl Iterator<Item = LibraryRef<'_>> {
        library::refs(&self.session.libraries, &self.lib_tabs)
    }

    fn libs_mut(&mut self) -> Vec<LibraryEditor<'_>> {
        library::editors(&mut self.session.libraries, &mut self.lib_tabs)
    }

    /// A loaded library by key (not the project's own).
    fn loaded_ref(&self, key: u64) -> Option<LibraryRef<'_>> {
        self.libs().find(|l| l.key == key)
    }

    fn loaded(&mut self, key: u64) -> Option<LibraryEditor<'_>> {
        self.libs_mut().into_iter().find(|l| l.key == key)
    }

    fn lib_ref(&self, key: u64) -> Option<LibraryRef<'_>> {
        if key == PROJECT_LIB {
            return Some(self.project_ref());
        }
        self.loaded_ref(key)
    }

    fn lib(&mut self, key: u64) -> Option<LibraryEditor<'_>> {
        if key == PROJECT_LIB {
            return Some(self.project_editor());
        }
        self.loaded(key)
    }

    /// The Project Library and the loaded libraries.
    fn all_libs(&self) -> impl Iterator<Item = LibraryRef<'_>> {
        std::iter::once(self.project_ref()).chain(self.libs())
    }

    fn all_libs_mut(&mut self) -> std::vec::IntoIter<LibraryEditor<'_>> {
        let project = LibraryEditor { lib: &mut self.session.project, ui: &mut self.project_tabs };
        let mut all = vec![project];
        all.extend(library::editors(&mut self.session.libraries, &mut self.lib_tabs));
        all.into_iter()
    }

    /// Every item tab: the Project Library's, then the loaded libraries'.
    fn all_tabs(&self) -> impl Iterator<Item = &ItemTab> {
        self.project_tabs.tabs.iter().chain(self.lib_tabs.iter().flat_map(|l| &l.tabs))
    }

    fn all_tabs_mut(&mut self) -> impl Iterator<Item = &mut ItemTab> {
        self.project_tabs.tabs.iter_mut().chain(self.lib_tabs.iter_mut().flat_map(|l| &mut l.tabs))
    }

    /// The library an item tab belongs to.
    fn lib_of_tab(&self, tab: u64) -> Option<LibraryRef<'_>> {
        self.all_libs().find(|l| l.ui.tab(tab).is_some())
    }

    /// An item tab with its library, for editing.
    fn editor(&mut self, tab: u64) -> Option<ItemEditor<'_>> {
        self.all_libs_mut().find(|l| l.ui.tab(tab).is_some())?.into_editor(tab)
    }

    /// The library of the focused item tab.
    fn focused_lib_key(&self) -> Option<u64> {
        self.lib_of_tab(self.focus.item()?).map(|l| l.key)
    }

    /// The Gerber tab is open and has focus.
    fn gerber_focused(&self) -> bool {
        self.focus == Focus::Gerber && self.tree.tiles.find_pane(&Tab::Gerber).is_some()
    }

    /// The library of the focused item tab (the Project Library's too).
    fn focused_lib_ref(&self) -> Option<LibraryRef<'_>> {
        self.lib_of_tab(self.focus.item()?)
    }

    /// The focused item tab.
    fn focused_tab(&self) -> Option<&ItemTab> {
        let tab = self.focus.item()?;
        self.lib_of_tab(tab)?.tab(tab)
    }

    // ------------------------------------------------------------------------------------
    // Workspace (tabs, cameras, hidden layers; saved in the project folder)

    /// How the workspace names a library (`None`: unsaved, not kept).
    fn lib_ref_of(&self, l: LibraryRef) -> Option<LibRef> {
        Some(match &l.lib.path {
            _ if l.is_project() => LibRef::Project,
            Some(p) => LibRef::File(project_libs::absolute(p)),
            None if l.is_builtin() => LibRef::Builtin,
            None => return None,
        })
    }

    /// The loaded library a workspace reference names.
    fn lib_key_of(&self, r: &LibRef) -> Option<u64> {
        Some(match r {
            LibRef::Project => PROJECT_LIB,
            LibRef::Builtin => self.libs().find(|l| l.lib.is_builtin())?.key,
            LibRef::File(path) => self.libs().find(|l| l.lib.path.as_deref().is_some_and(|p| same_file(p, path)))?.key,
        })
    }

    /// A tab's reference in the workspace.
    fn tab_ref(&self, tab: Tab) -> Option<TabRef> {
        Some(match tab {
            Tab::View(v) => workspace::view_ref(v),
            Tab::Gerber => TabRef::Gerber,
            Tab::Simulation(analysis) => TabRef::Simulation { analysis, preview: self.sim.preview == Some(analysis) },
            Tab::Item(id) => {
                let l = self.lib_of_tab(id)?;
                let t = l.tab(id)?;
                TabRef::Library { lib: self.lib_ref_of(l)?, item: item_ref(t.open), preview: t.preview }
            }
        })
    }

    fn workspace(&self) -> Workspace {
        let doc = self.doc();
        let views = self
            .panes
            .iter()
            .map(|p| ViewState {
                view: workspace::view_ref(p.view),
                center: p.canvas.camera.center,
                zoom: p.canvas.camera.zoom,
                hidden: doc.view(p.view).hidden_layers(),
            })
            .collect();
        let mut items: Vec<(u64, ItemState)> = self
            .all_libs()
            .filter_map(|l| Some((l, self.lib_ref_of(l)?)))
            .flat_map(|(l, lib)| {
                l.tabs().iter().map(move |t| {
                    let camera = &t.canvas.camera;
                    let state = ItemState {
                        lib: lib.clone(),
                        item: item_ref(t.open),
                        center: camera.center,
                        zoom: camera.zoom,
                    };
                    (t.used, state)
                })
            })
            .collect();
        items.sort_by_key(|(used, _)| *used);
        let active = match self.focus {
            Focus::Project => Some(Tab::View(self.active)),
            Focus::Item(id) => Some(Tab::Item(id)),
            Focus::Gerber => Some(Tab::Gerber),
            Focus::Simulation(a) => Some(Tab::Simulation(a)),
        };
        Workspace {
            layout: workspace::layout_of(&self.tree, &|t| self.tab_ref(*t)),
            active: active.and_then(|t| self.tab_ref(t)),
            views,
            items: items.into_iter().map(|(_, s)| s).collect(),
            layer: Some(self.pcb.settings.layer),
            layer_focus: self.pcb.settings.layer_focus,
            sim_current: self.sim.current,
            tree: Some(self.tree_refs()),
            dock: Some(self.dock.clone()),
            window: self.window_state,
            tools: self.tools.clone(),
        }
    }

    /// The Project panel's expanded nodes as saved (in a stable order: the file diffs well).
    fn tree_refs(&self) -> Vec<TreeRef> {
        let mut refs: Vec<(String, TreeRef)> = (self.project_tree.state.expanded.iter())
            .filter_map(|&n| self.tree_ref(n))
            .map(|r| (serde_json::to_string(&r).unwrap_or_default(), r))
            .collect();
        refs.sort_by(|a, b| a.0.cmp(&b.0));
        refs.into_iter().map(|(_, r)| r).collect()
    }

    /// How the workspace names a node of the Project panel (`None`: not kept).
    fn tree_ref(&self, node: NodeId) -> Option<TreeRef> {
        let lib = |owner: Owner| match owner {
            Owner::Project => Some(LibRef::Project),
            Owner::Lib(key) => self.lib_ref(key).and_then(|l| self.lib_ref_of(l)),
        };
        Some(match node {
            NodeId::Project => TreeRef::Project,
            NodeId::Sheet(s) => TreeRef::Sheet(s),
            NodeId::Board => TreeRef::Board,
            NodeId::Simulations => TreeRef::Simulations,
            NodeId::Analysis(a) => TreeRef::Analysis(a),
            NodeId::ExternalLibraries => TreeRef::ExternalLibraries,
            NodeId::Library(o) => TreeRef::Library(lib(o)?),
            NodeId::Missing(h) => TreeRef::Missing(h),
            NodeId::Group(o, g) => TreeRef::Group(lib(o)?, g),
            NodeId::Category(o, g, h) => TreeRef::Category(lib(o)?, g, h),
            NodeId::Item(o, i) => TreeRef::Item(lib(o)?, i),
            NodeId::Outputs => TreeRef::Outputs,
            NodeId::Gerber => TreeRef::Gerber,
            NodeId::OutputFile(h) => TreeRef::OutputFile(h),
            NodeId::Assembly => TreeRef::Assembly,
            NodeId::SchematicPdf => TreeRef::SchematicPdf,
            NodeId::DataFile(h) => TreeRef::DataFile(h),
        })
    }

    /// The node a saved reference names (`None`: its library isn't loaded).
    fn tree_node(&self, r: &TreeRef) -> Option<NodeId> {
        let owner = |l: &LibRef| match l {
            LibRef::Project => Some(Owner::Project),
            other => self.lib_key_of(other).map(Owner::Lib),
        };
        Some(match r {
            TreeRef::Project => NodeId::Project,
            TreeRef::Sheet(s) => NodeId::Sheet(*s),
            TreeRef::Board => NodeId::Board,
            TreeRef::Simulations => NodeId::Simulations,
            TreeRef::Analysis(a) => NodeId::Analysis(*a),
            TreeRef::ExternalLibraries => NodeId::ExternalLibraries,
            TreeRef::Library(l) => NodeId::Library(owner(l)?),
            TreeRef::Missing(h) => NodeId::Missing(*h),
            TreeRef::Group(l, g) => NodeId::Group(owner(l)?, *g),
            TreeRef::Category(l, g, h) => NodeId::Category(owner(l)?, *g, *h),
            TreeRef::Item(l, i) => NodeId::Item(owner(l)?, *i),
            TreeRef::Outputs => NodeId::Outputs,
            TreeRef::Gerber => NodeId::Gerber,
            TreeRef::OutputFile(h) => NodeId::OutputFile(*h),
            TreeRef::Assembly => NodeId::Assembly,
            TreeRef::SchematicPdf => NodeId::SchematicPdf,
            TreeRef::DataFile(h) => NodeId::DataFile(*h),
        })
    }

    /// Save the workspace into the project folder (saved projects only; not in scripted
    /// runs).
    fn save_workspace(&mut self) {
        let Some(dir) = self.doc().path.clone() else { return };
        if self.screenshot.is_some() || self.script.is_some() {
            return;
        }
        if let Err(e) = self.workspace().save(&dir) {
            log::warn!("workspace not saved: {e}");
        }
    }

    /// The tab a saved reference names, if it still exists (item tabs only of loaded
    /// libraries' items; made if there is none).
    fn open_tab_ref(&mut self, r: &TabRef) -> Option<Tab> {
        match r {
            TabRef::Sheet(s) => {
                self.doc().project().schematic.sheets.contains(*s).then_some(Tab::View(ViewId::Sheet(*s)))
            }
            TabRef::Board => Some(Tab::View(ViewId::Board)),
            TabRef::Gerber => self.outputs.dir.is_some().then_some(Tab::Gerber),
            TabRef::Simulation { analysis, preview } => {
                self.doc().project().schematic.simulation.analyses.iter().find(|a| a.id == *analysis)?;
                if *preview {
                    self.sim.preview = Some(*analysis);
                }
                Some(Tab::Simulation(*analysis))
            }
            TabRef::Library { lib, item, preview } => {
                let key = self.lib_key_of(lib)?;
                let open = open_of_ref(*item);
                let mut l = self.lib(key)?;
                if !l.exists(open) {
                    return None;
                }
                let id = match l.tab_of(open) {
                    Some(t) => t.id,
                    None => l.add_tab(open, *preview),
                };
                Some(Tab::Item(id))
            }
        }
    }

    /// Restore the saved workspace of the open project, if it has one.
    fn restore_workspace(&mut self) {
        let Some(dir) = self.doc().path.clone() else { return };
        let Some(ws) = Workspace::load(&dir) else { return };
        self.refresh_outputs();
        if let Some(layout) = &ws.layout
            && let Some(tree) = workspace::tree_of(layout, egui::Id::unique("main_tree"), &mut |r| self.open_tab_ref(r))
        {
            self.tree = tree;
            self.view_groups.clear();
            if self.tree.tiles.find_pane(&Tab::Gerber).is_some()
                && let Some(d) = self.outputs.dir.clone()
            {
                self.gerber.load(&d, None);
            }
        }
        self.drop_orphan_tabs();
        for v in &ws.views {
            let Some(view) = workspace::view_of(&v.view) else { continue };
            if view.sheet().is_some_and(|s| !self.doc().project().schematic.sheets.contains(s)) {
                continue;
            }
            if v.zoom.is_finite() && v.zoom > 0.0 {
                let camera = render::Camera { center: v.center, zoom: v.zoom };
                self.panes.get(view).canvas.set_camera(camera);
            }
            self.doc_mut().view_mut(view).set_hidden_layers(&v.hidden);
        }
        for s in &ws.items {
            let Some(key) = self.lib_key_of(&s.lib) else { continue };
            let used = self.tick();
            let Some(t) = self.lib(key).and_then(|l| l.ui.tabs.iter_mut().find(|t| t.open == open_of_ref(s.item)))
            else {
                continue;
            };
            t.used = used;
            if s.zoom.is_finite() && s.zoom > 0.0 {
                t.canvas.set_camera(render::Camera { center: s.center, zoom: s.zoom });
            }
        }
        // The project's panels and tool settings (scripted runs keep theirs: `--panel`).
        if self.screenshot.is_none() && self.script.is_none() {
            if let Some(dock) = &ws.dock {
                self.dock = dock.clone();
                self.dock.normalize();
                self.saved_dock = self.dock.clone();
            }
            self.set_tools(ws.tools.clone());
        }
        if let Some(layer) = ws.layer.filter(|l| self.doc().project().board.layers.iter().any(|x| x.id == *l)) {
            self.pcb.settings.layer = layer;
        }
        self.pcb.settings.layer_focus = ws.layer_focus;
        self.sim.current =
            ws.sim_current.filter(|id| self.doc().project().schematic.simulation.analyses.iter().any(|a| a.id == *id));
        if let Some(refs) = &ws.tree {
            let expanded = refs.iter().filter_map(|r| self.tree_node(r)).collect();
            self.project_tree.state.expanded = expanded;
            self.project_tree.expanded_set = true;
        }
        let active = ws.active.as_ref().and_then(|r| self.open_tab_ref(r));
        if let Some(tab) = active.filter(|t| self.tree.tiles.find_pane(t).is_some()) {
            let tile = self.tree.tiles.find_pane(&tab);
            self.tree.make_active(|id, _| Some(id) == tile);
            match tab {
                Tab::View(v) => {
                    self.active = v;
                    self.focus = Focus::Project;
                    if let Some(s) = v.sheet() {
                        self.last_sheet = Some(s);
                    }
                }
                Tab::Item(id) => self.focus = Focus::Item(id),
                Tab::Gerber => self.focus = Focus::Gerber,
                Tab::Simulation(a) => self.focus = Focus::Simulation(a),
            }
        }
        self.drop_orphan_tabs();
        self.follow_visible_tabs();
    }

    // ------------------------------------------------------------------------------------
    // Project files

    fn replace_document(&mut self, doc: Document) {
        self.save_workspace();
        // The old document's changes were saved or discarded.
        if let Some(slot) = &mut self.recovery {
            slot.clear();
        }
        let old_root = self.doc().root();
        self.project_tabs = LibTabs::new(PROJECT_LIB);
        self.session.replace_project(doc);
        self.sync_libraries();
        // The new root sheet takes the old one's tab; tabs of other sheets close.
        let root = self.doc().root();
        if let Some(tile) = self.tree.tiles.find_pane(&Tab::View(old_root)) {
            self.tree.tiles.insert(tile, Tile::Pane(Tab::View(root)));
        }
        if self.active.sheet().is_some() {
            self.active = root;
        }
        self.last_sheet = root.sheet();
        self.panes.retain_sheets(self.session.project.doc.project());
        for pane in self.panes.iter_mut() {
            let (snap, fine) = (pane.it.snap, pane.it.fine);
            pane.it = Interaction::new(pane.it.grid);
            pane.it.snap = snap;
            pane.it.fine = fine;
            pane.canvas.request_fit();
        }
        self.close_missing_sheets();
        self.properties = Properties::default();
        SimUi::of(&mut self.session.sim, &mut self.sim).clear();
        self.sch.set_tool(SchTool::Select);
        let settings = self.pcb.settings.clone();
        self.pcb = PcbPlacer::default();
        self.pcb.settings = PcbSettings { layer: LayerId::TOP_COPPER, ..settings };
        // The new project's tree and tool settings: its saved ones, else the defaults.
        self.project_tree.state = Default::default();
        self.project_tree.expanded_set = false;
        if self.screenshot.is_none() && self.script.is_none() {
            self.set_tools(Default::default());
        }
        self.restore_workspace();
    }

    /// Close the tabs of simulations that no longer exist (deleted, undone, another
    /// project), and forget them as current or preview.
    fn close_deleted_analyses(&mut self) {
        let setup = &self.session.project.doc.project().schematic.simulation;
        let exists = |id: Id| setup.analyses.iter().any(|a| a.id == id);
        let gone: Vec<TileId> = (self.tree.tiles.iter())
            .filter_map(|(&tile, t)| match t {
                Tile::Pane(Tab::Simulation(a)) if !exists(*a) => Some(tile),
                _ => None,
            })
            .collect();
        self.sim.current = self.sim.current.filter(|a| exists(*a));
        self.sim.preview = self.sim.preview.filter(|a| exists(*a));
        if let Focus::Simulation(a) = self.focus
            && !exists(a)
        {
            self.focus = Focus::Project;
        }
        if gone.is_empty() {
            return;
        }
        for tile in gone {
            self.tree.remove_recursively(tile);
        }
        self.follow_visible_tabs();
    }

    /// Whether a simulation's output tab is open.
    fn sim_tab_open(&self) -> bool {
        self.tree.tiles.iter().any(|(_, t)| matches!(t, Tile::Pane(Tab::Simulation(_))))
    }

    /// Close the tabs of sheets that no longer exist (deleted, undone, another project).
    fn close_missing_sheets(&mut self) {
        let project = self.session.project.doc.project();
        let gone: Vec<TileId> = self
            .tree
            .tiles
            .iter()
            .filter_map(|(&id, t)| match t {
                Tile::Pane(Tab::View(ViewId::Sheet(s))) if !project.schematic.sheets.contains(*s) => Some(id),
                _ => None,
            })
            .collect();
        for tile in gone {
            self.tree.remove_recursively(tile);
        }
        self.view_groups.retain(|(v, _)| v.sheet().is_none_or(|s| project.schematic.sheets.contains(s)));
        self.panes.retain_sheets(project);
        let missing = |v: ViewId| v.sheet().is_some_and(|s| !project.schematic.sheets.contains(s));
        if self.hovered.is_some_and(missing) {
            self.hovered = None;
        }
        if missing(self.active) {
            self.active = self.doc().root();
        }
        self.follow_visible_tabs();
    }

    /// Show a modal question dialog, cancelling any open one first so its callback can
    /// clean up (e.g. an agent reply or close flow).
    fn show_ask(&mut self, prompt: crate::ask::Prompt<OnAsk>) {
        if let Some(prev) = self.ask.take() {
            (prev.into_callback())(self, crate::ask::Answer::Cancel);
        }
        self.ask = Some(prompt);
    }

    fn ask_confirm(
        &mut self,
        title: impl Into<String>,
        description: impl Into<String>,
        ok: impl Into<String>,
        then: impl FnOnce(&mut Self) + 'static,
    ) {
        self.show_ask(crate::ask::Prompt::confirm(
            title,
            description,
            ok,
            Box::new(move |a, answer| {
                if answer == crate::ask::Answer::Primary {
                    then(a);
                }
            }),
        ));
    }

    /// Ask to save unsaved project changes, then run `then` once saved or discarded
    /// (does nothing if cancelled or saving fails).
    fn confirm_discard(&mut self, then: impl FnOnce(&mut Self) + 'static) {
        if !self.doc().is_modified() {
            return then(self);
        }
        let question = format!("Save changes to \"{}\"?", self.doc().project().name);
        self.show_ask(crate::ask::Prompt::save(
            question,
            Box::new(move |a, answer| match answer {
                crate::ask::Answer::Primary => {
                    a.save(false, Some(Box::new(then)));
                }
                crate::ask::Answer::Secondary => then(a),
                crate::ask::Answer::Cancel | crate::ask::Answer::Selected(_) => {}
            }),
        ));
    }

    fn new_document(&mut self) {
        self.confirm_discard(|a| a.replace_document(Document::new(Project::new(UNTITLED))));
    }

    /// Another instance of the app, with a new project.
    fn new_window(&mut self) {
        self.spawn_window(&[]);
    }

    /// Another instance of the app, started with `args` (none: a new project).
    fn spawn_window(&mut self, args: &[std::ffi::OsString]) {
        #[cfg(not(target_arch = "wasm32"))]
        let args: Vec<std::ffi::OsString> = (self.window_state.as_ref().and_then(crate::desktop::frame_arg))
            .map(|f| vec![crate::desktop::FRAME.into(), f.into()])
            .unwrap_or_default()
            .into_iter()
            .chain(args.iter().cloned())
            .collect();
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = crate::desktop::spawn_window(&args) {
            self.set_status(format!("No new window: {e}"));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = args;
    }

    /// Ask where to open `name`: runs `then(self, new_window)` unless cancelled. A blank
    /// window (a new project nothing was done to) or the browser simply reuses this one.
    fn ask_open_where(&mut self, name: &str, then: impl FnOnce(&mut Self, bool) + 'static) {
        if cfg!(target_arch = "wasm32") || self.is_blank() {
            return then(self, false);
        }
        self.show_ask(crate::ask::Prompt::open_where(
            name,
            Box::new(move |a, answer| match answer {
                crate::ask::Answer::Primary => then(a, false),
                crate::ask::Answer::Secondary => then(a, true),
                crate::ask::Answer::Cancel | crate::ask::Answer::Selected(_) => {}
            }),
        ));
    }

    fn is_blank(&self) -> bool {
        is_blank(self.doc())
    }

    /// Open a project folder chosen in Open or Open recent: in this window or a new one.
    fn open_project(&mut self, path: &std::path::Path) {
        let canonical = |p: &std::path::Path| model::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if self.doc().path.as_deref().is_some_and(|open| canonical(open) == canonical(path)) {
            return self.set_status("The project is open in this window");
        }
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        let path = path.to_path_buf();
        self.ask_open_where(&name, move |a, new_window| {
            if new_window {
                a.spawn_window(&[path.as_os_str().to_owned()]);
            } else {
                a.confirm_discard(move |a| a.open_path(&path));
            }
        });
    }

    fn open(&mut self) {
        let dialog = crate::file_dialog::FileDialog::new().set_title("Open project folder");
        self.show_file_dialog(dialog, Kind::PickFolder, Chosen::OpenProject);
    }

    /// Open a project folder, or the folder of a `project.pcbproj` (after unsaved changes
    /// were dealt with).
    fn open_path(&mut self, path: &std::path::Path) {
        match Document::open(path) {
            Ok(doc) => {
                let dir = &doc.path.clone().unwrap_or_else(|| path.to_path_buf());
                let issues = doc.load_issues.clone();
                self.replace_document(doc);
                match &issues[..] {
                    [] => self.set_status(format!("Opened {}", dir.display())),
                    [first, ..] => {
                        for issue in &issues {
                            log::warn!("{}: {issue}", dir.display());
                        }
                        self.set_status(format!(
                            "Opened {} with {} inconsistencies in its files (see the log); the first: {first}",
                            dir.display(),
                            issues.len()
                        ));
                    }
                }
                self.remember_project(dir);
                self.offer_recovery_of(dir);
            }
            Err(e) => self.set_status(format!("Open failed: {e}")),
        }
    }

    /// File → Import KiCad project: the result opens as a new, unsaved project.
    fn import_kicad_project(&mut self) {
        self.confirm_discard(|a| {
            let dialog = crate::file_dialog::FileDialog::new()
                .set_title("Import KiCad project")
                .add_filter("KiCad project", &["kicad_pro"]);
            a.show_file_dialog(dialog, Kind::PickFile, Chosen::ImportKicadProject);
        });
    }

    fn import_kicad_file(&mut self, path: &std::path::Path) {
        match kicad::import_project(path) {
            Ok(import) => self.open_import(path, import),
            Err(e) => self.set_status(format!("KiCad import failed: {e}")),
        }
    }

    /// File → Export KiCad project: into a folder named in a save dialog.
    fn export_kicad_project(&mut self) {
        let name = format!("{}-kicad", kicad::export::item_name(&self.doc().project().name));
        let dialog = crate::file_dialog::FileDialog::new().set_title("Export KiCad project folder").set_file_name(name);
        self.show_file_dialog(dialog, Kind::Save, Chosen::ExportKicadProject);
    }

    fn export_kicad_project_to(&mut self, dir: &std::path::Path) {
        let project = self.doc().project();
        let result = kicad::export::export_project(project, dir, &project.name);
        let name = format!("{}.kicad_pro", kicad::export::item_name(&project.name));
        self.export_report(dir, &name, result);
    }

    /// A library's context menu → Export as KiCad library.
    fn export_kicad_library(&mut self, key: u64) {
        let Some(l) = self.loaded_ref(key) else { return };
        let name = format!("{}-kicad", kicad::export::item_name(l.lib.name()));
        let dialog = self.library_dialog("Export KiCad library folder").set_file_name(name);
        self.show_file_dialog(dialog, Kind::Save, Chosen::ExportKicadLibrary(key));
    }

    fn export_kicad_library_to(&mut self, key: u64, dir: &std::path::Path) {
        let Some(l) = self.loaded_ref(key) else { return };
        let name = l.lib.name().to_string();
        let result = kicad::export::export_library(l.lib.library(), dir, &name);
        self.export_report(dir, &format!("{}.kicad_sym", kicad::export::item_name(&name)), result);
    }

    /// The report of a KiCad export, in the import's report window.
    fn export_report(&mut self, dir: &std::path::Path, main: &str, result: Result<kicad::export::Export, String>) {
        match result {
            Ok(export) => {
                self.set_status(format!("Exported {}", dir.join(main).display()));
                self.import_report = Some(ImportReport {
                    title: "Exported to KiCad".into(),
                    summary: Some(format!("{} files written to {}.", export.files.len(), dir.display())),
                    errors: Vec::new(),
                    report: export.report,
                    export: true,
                });
            }
            Err(e) => {
                self.set_status(format!("KiCad export failed: {e}"));
                self.import_report = Some(ImportReport {
                    title: "KiCad export failed".into(),
                    summary: None,
                    errors: vec![e],
                    report: kicad::Report::default(),
                    export: true,
                });
            }
        }
    }

    /// Open an imported project (after unsaved changes were dealt with) and show its report.
    fn open_import(&mut self, path: &std::path::Path, import: kicad::ProjectImport) {
        self.replace_document(Document::new(import.project));
        self.set_status(format!("Imported {} (not saved yet)", path.display()));
        self.import_report = Some(ImportReport::new(path, import.report));
    }

    /// An agent's project import: replaces the project unless the user cancels.
    fn agent_replace_project(&mut self, import: kicad::ProjectImport, reply: mcp::host::Responder) {
        let apply = |a: &mut Self, import: kicad::ProjectImport, reply: mcp::host::Responder| {
            let out = mcp::host::project_import_reply(&import.report);
            let name = import.project.name.clone();
            a.open_import(std::path::Path::new(&name), import);
            let _ = reply.send(Ok(mcp::Reply::Json(out)));
        };
        if !self.doc().is_modified() {
            return apply(self, import, reply);
        }
        let question = format!("Save changes to \"{}\"?", self.doc().project().name);
        self.show_ask(crate::ask::Prompt::save(
            question,
            Box::new(move |a, answer| match answer {
                crate::ask::Answer::Primary if a.save(false, None) == SaveOutcome::Saved => apply(a, import, reply),
                crate::ask::Answer::Secondary => apply(a, import, reply),
                _ => {
                    let _ = reply
                        .send(Err("the user kept the open project (it has unsaved changes, or saves it first)".into()));
                }
            }),
        ));
    }

    /// The report of the last KiCad project or parts import.
    fn import_report_ui(&mut self, ctx: &egui::Context) {
        let Some(r) = &self.import_report else { return };
        let mut close = false;
        let modal = theme::dialog(ctx, egui::Id::unique("kicad_import_report"), &r.title, 520.0, |ui| {
            if let Some(summary) = &r.summary {
                let color = if r.errors.is_empty() { theme::success() } else { theme::warn() };
                ui.label(RichText::new(summary).color(color));
                ui.add_space(8.0);
            }
            // Long reports scroll inside a framed area, at most half the window tall.
            let max_height = (ctx.content_rect().height() * 0.5).max(120.0);
            egui::Frame::NONE.fill(theme::panel_dark()).corner_radius(6).inner_margin(egui::Margin::same(8)).show(
                ui,
                |ui| {
                    egui::ScrollArea::vertical().max_height(max_height).auto_shrink([false, true]).show(ui, |ui| {
                        let report = &r.report;
                        if report.is_empty() && r.errors.is_empty() {
                            ui.label(if r.export { "Everything was exported." } else { "Everything was imported." });
                        }
                        let section =
                            |ui: &mut egui::Ui, title: &str, lines: &[String], color: Option<egui::Color32>| {
                                if lines.is_empty() {
                                    return;
                                }
                                if ui.min_rect().height() > 0.0 {
                                    ui.add_space(6.0);
                                }
                                ui.strong(title);
                                for l in lines {
                                    let text = RichText::new(format!("• {l}"));
                                    ui.label(if let Some(c) = color { text.color(c) } else { text });
                                }
                            };
                        section(ui, "Failed", &r.errors, Some(theme::warn()));
                        section(ui, "Warnings", &report.warnings, Some(theme::warn()));
                        section(ui, "Notes", &report.notes, None);
                        let skipped: Vec<String> =
                            report.skipped.iter().map(|(what, n)| format!("{what}: {n}")).collect();
                        let not = if r.export { "Not exported" } else { "Not imported" };
                        section(ui, not, &skipped, Some(theme::text_dim()));
                    });
                },
            );
            ui.add_space(12.0);
            if ui.button("OK").clicked() {
                close = true;
            }
        });
        if close || modal.should_close() {
            self.import_report = None;
        }
    }

    /// Write the recovery copy when it's due (and wake up for it).
    fn keep_recovery_copy(&mut self, ctx: &egui::Context) {
        let Some(slot) = &mut self.recovery else { return };
        let doc = &self.session.project.doc;
        let copy = || (doc.project().clone(), doc.path.clone());
        if let Some(wait) = slot.tick(Instant::now(), doc.is_modified(), doc.revision, copy) {
            ctx.request_repaint_after(wait);
        }
    }

    /// Offer the recovery copies of the project in `dir` (left for later, or from
    /// another app that crashed meanwhile).
    fn offer_recovery_of(&mut self, dir: &std::path::Path) {
        let Some(root) = recovery::root().filter(|_| self.recovery.is_some()) else { return };
        let same = |p: &std::path::Path| model::fs::canonicalize(p).ok() == model::fs::canonicalize(dir).ok();
        for e in recovery::left_over(&root) {
            if e.meta.project.as_deref().is_some_and(same) && !self.recover.iter().any(|r| r.dir == e.dir) {
                self.recover.push(e);
            }
        }
    }

    /// Offer the first recovery copy: restore, discard, or ask again next time.
    fn recovery_ui(&mut self, ctx: &egui::Context) {
        let Some(e) = self.recover.first() else { return };
        let mut answer = None;
        theme::dialog(ctx, egui::Id::unique("recovery"), "Recover unsaved changes", 460.0, |ui| {
            ui.label(format!("PCB Designer quit without saving the changes to \"{}\".", e.meta.name));
            let place = e.meta.project.as_ref().map_or("never saved".into(), |p| p.display().to_string());
            ui.label(RichText::new(format!("Recovery copy from {} · {place}", e.age())).color(theme::text_dim()));
            if e.saved_since() {
                ui.label(
                    RichText::new("The project was saved after this copy: restoring it goes back to an older state.")
                        .color(theme::warn()),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Restore").clicked() {
                    answer = Some(0);
                }
                if ui.button("Discard").on_hover_text("Delete the recovery copy").clicked() {
                    answer = Some(1);
                }
                if ui.button("Later").on_hover_text("Ask again at the next start").clicked() {
                    answer = Some(2);
                }
            });
        });
        let Some(answer) = answer else { return };
        let e = self.recover.remove(0);
        match answer {
            0 => self.confirm_discard(move |a| a.restore(e)),
            1 => e.discard(),
            _ => {}
        }
    }

    /// Open a recovery copy as the project, with its changes unsaved.
    fn restore(&mut self, e: recovery::Entry) {
        let project = match e.load() {
            Ok(p) => p,
            Err(err) => return self.set_status(format!("Could not restore: {err}")),
        };
        let mut doc = Document::new(project);
        doc.core.path = e.meta.project.clone().filter(|p| model::fs::exists(p.join(model::io::PROJECT_FILE)));
        doc.mark_unsaved();
        self.replace_document(doc);
        e.discard();
        if let Some(slot) = &mut self.recovery {
            slot.write_soon();
        }
        self.set_status(format!("Restored the unsaved changes to {}: save to keep them", e.meta.name));
    }

    fn remember_project(&mut self, dir: &std::path::Path) {
        self.settings.add_recent(dir);
        self.save_settings();
    }

    fn save_settings(&mut self) {
        // Scripted and screenshot runs leave the settings alone (`--panel` is for one run).
        if self.screenshot.is_some() || self.script.is_some() {
            return;
        }
        if let Err(e) = self.settings.save_changes(&mut self.settings_base) {
            self.set_status(format!("Settings not saved: {e}"));
        }
    }

    /// Switch the theme of the chrome and every canvas.
    fn set_theme(&mut self, ctx: &egui::Context, t: view::style::Theme) {
        view::style::set_theme(t);
        self.restyle(ctx);
        self.settings.theme = t;
        self.save_settings();
    }

    /// Redraw everything in the current colours.
    fn restyle(&mut self, ctx: &egui::Context) {
        theme::apply(ctx);
        theme::apply_to_window(ctx);
        for e in view::style::Editor::ALL {
            self.restyle_editor(e);
        }
    }

    /// Redraw what `editor`'s theme shows in its current colours.
    fn restyle_editor(&mut self, editor: view::style::Editor) {
        use view::style::Editor;
        for pane in self.panes.iter_mut().filter(|p| view::view::editor_of(p.view.kind()) == editor) {
            pane.canvas.restyle(editor);
        }
        if editor == Editor::Simulation {
            return;
        }
        self.doc_mut().restyle_editor(editor);
        for l in self.libs_mut().into_iter() {
            l.lib.doc.restyle_editor(editor);
        }
        // Item tabs and previews redraw by themselves when their theme changes.
        if editor == Editor::Pcb {
            self.gerber.restyle();
        }
        // Net highlights are drawn again.
        self.probe_key = None;
    }

    /// Save (or Save As when `choose` or the document has no folder yet). Runs `then`
    /// once saved (right away, or after the Save As file dialog succeeds).
    fn save(&mut self, choose: bool, then: Option<Then>) -> SaveOutcome {
        match (&self.doc().path, choose) {
            (Some(p), false) => {
                let path = p.clone();
                if self.save_to(&path) {
                    if let Some(then) = then {
                        then(self);
                    }
                    SaveOutcome::Saved
                } else {
                    SaveOutcome::Failed
                }
            }
            _ => {
                let name = self.doc().project().name.clone();
                let dialog = crate::file_dialog::FileDialog::new().set_title("Save project folder").set_file_name(name);
                if self.show_file_dialog(dialog, Kind::Save, Chosen::SaveProject(then)) {
                    SaveOutcome::DialogOpened
                } else {
                    SaveOutcome::Failed
                }
            }
        }
    }

    fn save_to(&mut self, path: &std::path::Path) -> bool {
        // A new project takes the name of the folder it's first saved in.
        if self.doc().project().name == UNTITLED
            && let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned())
        {
            let _ = self.doc_mut().execute(Command::SetProjectName { name });
        }
        match self.doc_mut().save_as(path) {
            Ok(()) => {
                self.set_status(format!("Saved {}", path.display()));
                self.remember_project(path);
                self.save_workspace();
                true
            }
            Err(e) => {
                self.set_status(format!("Save failed: {e}"));
                false
            }
        }
    }

    /// Export the Gerber and drill files into the project folder (saving a new project
    /// first). Design rule violations are reported in Messages but don't stop it.
    fn export_gerber(&mut self) {
        if self.doc().path.is_none() {
            self.save(false, Some(Box::new(Self::export_gerber)));
            return;
        }
        match self.doc_mut().export_gerber() {
            Ok(export) => {
                self.refresh_outputs();
                let files = export.manifest.files.len() + export.manifest.assembly.len();
                let dir = export.dir.parent().unwrap_or(&export.dir).display();
                self.set_status(match export.warnings.len() {
                    0 => format!("Exported {files} Gerber, drill and assembly files to {dir}"),
                    n => format!(
                        "Exported {files} Gerber, drill and assembly files to {dir}, with {n} design rule violation(s) (see Messages)"
                    ),
                });
            }
            Err(e) => self.set_status(format!("Gerber export failed: {e}")),
        }
    }

    /// Write the schematic as a PDF into the project's output folder (saving a new
    /// project first).
    fn export_schematic_pdf(&mut self) {
        if self.doc().path.is_none() {
            self.save(false, Some(Box::new(Self::export_schematic_pdf)));
            return;
        }
        match self.doc_mut().export_schematic_pdf() {
            Ok(file) => {
                self.refresh_outputs();
                self.set_status(format!("Exported the schematic to {}", file.display()));
            }
            Err(e) => self.set_status(format!("PDF export failed: {e}")),
        }
    }

    fn show_file_dialog(&mut self, dialog: crate::file_dialog::FileDialog, kind: Kind, then: Chosen) -> bool {
        // A script's `dialog` step answers it.
        let shown = match self.script.as_mut().and_then(Script::take_dialog) {
            Some(path) => self.file_dialog.answered(&self.egui_ctx, path, then),
            None => self.file_dialog.open(&self.egui_ctx, dialog, kind, then),
        };
        if !shown {
            self.set_status("Another file dialog is still open");
        }
        shown
    }

    /// Carry out what a file dialog was for, once it is answered (and not cancelled).
    fn file_dialog_answer(&mut self) {
        let Some((chosen, path)) = self.file_dialog.poll() else { return };
        let Some(path) = path else {
            match chosen {
                // No image to place: the Image tool ends.
                Chosen::Image { board } => self.image_tool_done(board),
                // Cancelling a Save As aborts any pending window close.
                Chosen::SaveProject(_) | Chosen::SaveLibrary(_, _) | Chosen::SaveBuiltinCopy(_, _) => {
                    self.closing = None;
                }
                _ => {}
            }
            return;
        };
        let saved_then = match chosen {
            Chosen::Image { board } => return self.load_image(board, &path),
            Chosen::OpenProject => return self.open_project(&path),
            Chosen::ImportKicadProject => return self.import_kicad_file(&path),
            Chosen::ExportKicadProject => return self.export_kicad_project_to(&path),
            Chosen::ExportKicadLibrary(key) => return self.export_kicad_library_to(key, &path),
            Chosen::NewLibrary => return self.create_library(&path),
            Chosen::AddLibrary => return self.add_library_file(&project_libs::absolute(&path), true),
            Chosen::LocateLibrary(from) => return self.relink_library(from, &path),
            // Save, then (if it worked) what was waiting for it. (Not `then.filter(…)`:
            // that skips the save when nothing waits.)
            Chosen::SaveProject(then) => self.save_to(&path).then_some(then),
            Chosen::SaveLibrary(key, then) => self.save_library_to(key, &path).then_some(then),
            Chosen::SaveBuiltinCopy(key, then) => self.save_builtin_copy(key, &path).then_some(then),
        };
        match saved_then {
            Some(Some(then)) => then(self),
            Some(None) => {}
            // Save failed: abort any pending window close.
            None => self.closing = None,
        }
    }

    /// Scan the export folder again, and reload the Gerber tab if it is open.
    fn refresh_outputs(&mut self) {
        let dir = self.doc().path.clone();
        self.outputs.scan(dir.as_deref());
        self.outputs_scanned = Some(dir);
        if self.tree.tiles.find_pane(&Tab::Gerber).is_some()
            && let Some(d) = self.outputs.dir.clone()
        {
            self.gerber.load(&d, None);
        }
    }

    /// Show the Gerber tab (next to the PCB), with only `file` if given.
    fn open_gerber(&mut self, file: Option<PathBuf>) {
        let Some(dir) = self.outputs.dir.clone() else { return };
        let only = file.as_deref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
        self.gerber.load(&dir, only.as_deref());
        let tile = match self.tree.tiles.find_pane(&Tab::Gerber) {
            Some(tile) => tile,
            None => insert_tab(&mut self.tree, Tab::Gerber, None, &[Tab::View(ViewId::Board)]),
        };
        self.tree.make_active(|id, _| id == tile);
        self.focus = Focus::Gerber;
    }

    /// Show a simulation's output: in its tab if it has one (a normal open keeps a
    /// preview), else in the preview tab (`preview`: it replaces the preview's, a library
    /// item's too) or a new tab: next to the other simulation tabs, else right of the
    /// schematic when its tab is alone in its group, else a tab of the schematic's group.
    /// The tab comes to the front; `focus`: it takes the keys.
    fn open_analysis(&mut self, analysis: Id, preview: bool, focus: bool) {
        if !self.doc().project().schematic.simulation.analyses.iter().any(|a| a.id == analysis) {
            return;
        }
        let tab = Tab::Simulation(analysis);
        let tile = match self.tree.tiles.find_pane(&tab) {
            Some(tile) => {
                if !preview && self.sim.preview == Some(analysis) {
                    self.sim.preview = None;
                }
                tile
            }
            None => {
                let replaced = if preview { self.take_preview_tile(tab) } else { None };
                if preview {
                    self.sim.preview = Some(analysis);
                }
                match replaced {
                    Some(tile) => tile,
                    None => self.insert_sim_tab(tab),
                }
            }
        };
        self.tree.make_active(|id, _| id == tile);
        if focus {
            self.focus = Focus::Simulation(analysis);
        }
    }

    /// Add a simulation tab to the tree (see [`open_analysis`](Self::open_analysis)).
    fn insert_sim_tab(&mut self, tab: Tab) -> TileId {
        let other = self.tree.tiles.iter().find_map(|(&id, t)| match t {
            Tile::Pane(Tab::Simulation(_)) => Some(id),
            _ => None,
        });
        if let Some(other) = other
            && let Some(group) = self.tree.tiles.parent_of(other)
        {
            return insert_tab(&mut self.tree, tab, Some(group), &[]);
        }
        let sch = Tab::View(self.sheet_view());
        let group = self.tree.tiles.find_pane(&sch).and_then(|t| Some((t, self.tree.tiles.parent_of(t)?)));
        match group {
            Some((sch_tile, g)) if tabs_count(&self.tree, g) == 1 => split_right(&mut self.tree, g, sch_tile, tab),
            _ => insert_tab(&mut self.tree, tab, None, &[sch, Tab::View(ViewId::Board)]),
        }
    }

    /// The preview tab's tile, handed over to `tab` (the tab it held goes: a library
    /// item's or a simulation's), if there is a preview tab.
    fn take_preview_tile(&mut self, tab: Tab) -> Option<TileId> {
        let item = self.all_tabs().find(|t| t.preview && Tab::Item(t.id) != tab).map(|t| t.id);
        let old = match (item, self.sim.preview) {
            (Some(item), _) => Tab::Item(item),
            (None, Some(a)) => Tab::Simulation(a),
            (None, None) => return None,
        };
        let tile = self.tree.tiles.find_pane(&old)?;
        self.tree.tiles.insert(tile, Tile::Pane(tab));
        match old {
            Tab::Item(id) => self.remove_item_tab(id),
            _ => self.sim.preview = None,
        }
        let focused = match self.focus {
            Focus::Item(id) => Some(Tab::Item(id)),
            Focus::Simulation(a) => Some(Tab::Simulation(a)),
            _ => None,
        };
        if focused == Some(old) {
            self.focus = Focus::Project;
        }
        Some(tile)
    }

    /// Delete the export folders and the zip, after asking.
    fn delete_outputs(&mut self) {
        let Some(dir) = self.outputs.dir.clone() else { return };
        let dirs = self.outputs.dirs();
        let names: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        let question = format!("Delete {} and the Gerber zip?", names.join(" and "));
        self.ask_confirm("Delete outputs", question, "Delete", move |a| {
            if let Some(zip) = a.outputs.manifest.as_ref().and_then(|m| dir.parent().map(|p| p.join(&m.zip))) {
                let _ = model::fs::remove_file(zip);
            }
            for d in dirs {
                if let Err(e) = model::fs::remove_dir_all(&d) {
                    a.set_status(format!("Could not delete {}: {e}", d.display()));
                }
            }
            if let Some(tile) = a.tree.tiles.find_pane(&Tab::Gerber) {
                a.tree.remove_recursively(tile);
            }
            a.gerber.view = None;
            a.refresh_outputs();
        });
    }

    // ------------------------------------------------------------------------------------
    // Libraries

    /// Keep a library loaded, without a tab. Returns its key.
    fn load_library(&mut self, lib: LibraryDoc) -> u64 {
        let key = self.session.libraries.add(lib);
        self.reconcile_tabs();
        key
    }

    /// Bring the tab lists in line with the session's loaded libraries: a library loaded
    /// since gets its (empty) list, an unloaded one loses it.
    fn reconcile_tabs(&mut self) {
        library::editors(&mut self.session.libraries, &mut self.lib_tabs);
    }

    /// Load a library; `show`: show it in the Project panel.
    fn add_library(&mut self, lib: LibraryDoc, show: bool) -> u64 {
        let key = self.load_library(lib);
        if show {
            self.show_library_node(key);
        }
        key
    }

    /// Show a library's node in the Project panel.
    fn show_library_node(&mut self, key: u64) {
        let owner = if key == PROJECT_LIB { Owner::Project } else { Owner::Lib(key) };
        self.project_tree.reveal(NodeId::Library(owner));
        self.dock.show(Panel::Project);
    }

    /// The next value of the tab clock (when item tabs were used).
    fn tick(&mut self) -> u64 {
        self.tab_clock += 1;
        self.tab_clock
    }

    /// Show a library item: in its tab if it has one (a normal open keeps a preview open),
    /// else in the preview tab (`preview`: the item replaces the preview's) or a new tab
    /// next to the item tab used last. The tab comes to the front; `focus`: it takes the
    /// keyboard. Returns the tab.
    fn open_item(&mut self, key: u64, open: Open, preview: bool, focus: bool) -> Option<u64> {
        self.commit_text_edit();
        let last_used = self.all_tabs().max_by_key(|t| t.used).map(|t| t.id);
        let mut l = self.lib(key)?;
        if !l.exists(open) {
            return None;
        }
        let (id, tile) = match l.tabs.iter_mut().find(|t| t.open == open) {
            Some(t) => {
                t.preview &= preview;
                let id = t.id;
                (id, self.tree.tiles.find_pane(&Tab::Item(id)))
            }
            None => {
                let id = l.add_tab(open, preview);
                let replaced = if preview { self.take_preview_tile(Tab::Item(id)) } else { None };
                (id, replaced)
            }
        };
        let tile = match tile {
            Some(tile) => tile,
            None => self.insert_item_tab(id, last_used),
        };
        self.tree.make_active(|t, _| t == tile);
        // A tab it covers hands it the focus (browsing in the Project panel goes on).
        let covered = self.focus.item().is_some_and(|f| !self.is_tab_visible(Tab::Item(f)));
        let used = self.tick();
        if let Some(t) = self.lib(key).and_then(|l| l.into_tab_mut(id)) {
            t.used = used;
        }
        if focus || covered {
            self.focus = Focus::Item(id);
        }
        self.limit_item_tabs(&[id]);
        Some(id)
    }

    /// Add item tab `id` to the tree: right after tab `after`, else next to the schematic.
    fn insert_item_tab(&mut self, id: u64, after: Option<u64>) -> TileId {
        let tab = Tab::Item(id);
        let tiles = &self.tree.tiles;
        let at = after.and_then(|a| tiles.find_pane(&Tab::Item(a))).and_then(|a| Some((tiles.parent_of(a)?, a)));
        if let Some((group, after)) = at {
            let tile = self.tree.tiles.insert_pane(tab);
            if let Some(Tile::Container(Container::Tabs(tabs))) = self.tree.tiles.get_mut(group) {
                let i = tabs.children.iter().position(|&c| c == after).map_or(tabs.children.len(), |i| i + 1);
                tabs.children.insert(i, tile);
                return tile;
            }
            self.tree.tiles.remove(tile);
        }
        let near = [Tab::View(self.sheet_view()), Tab::View(ViewId::Board)];
        insert_tab(&mut self.tree, tab, None, &near)
    }

    /// The revision of an item tab's library document.
    /// A tool other than select is active in the project pane: Properties shows its
    /// settings.
    fn tool_active(&self) -> bool {
        match self.active.kind() {
            ViewKind::Schematic => self.sch.is_placing(),
            ViewKind::Board => self.pcb.is_placing(),
        }
    }

    fn tab_revision(&self, id: u64) -> Option<u64> {
        Some(self.lib_of_tab(id)?.lib.doc.revision)
    }

    /// An edit made in item tab `id` (its library's revision was `before`): a preview tab
    /// becomes a normal one.
    fn keep_if_edited(&mut self, id: u64, before: Option<u64>) {
        if self.tab_revision(id) != before
            && let Some(t) = self.all_libs_mut().find_map(|l| l.into_tab_mut(id))
        {
            t.preview = false;
        }
    }

    /// After an undo or redo in library `key`: bring the open tab of an item it changed
    /// to the front, with focus.
    fn front_tab_of(&mut self, key: u64, changed: &[ObjectId]) {
        let Some(l) = self.lib_ref(key) else { return };
        let Some(id) = l.tabs.iter().find(|t| changed.contains(&t.open.object_id())).map(|t| t.id) else { return };
        if let Some(tile) = self.tree.tiles.find_pane(&Tab::Item(id)) {
            self.tree.make_active(|t, _| t == tile);
            self.focus = Focus::Item(id);
        }
    }

    /// Close item tabs over the maximum (least recently used first), never `keep` nor
    /// the focused tab.
    fn limit_item_tabs(&mut self, keep: &[u64]) {
        let visible: Vec<Tab> =
            self.tree.active_tiles().into_iter().filter_map(|t| self.tree.tiles.get_pane(&t).copied()).collect();
        let tabs: Vec<item_tabs::TabInfo> = self
            .all_libs()
            .flat_map(|l| l.tabs())
            .map(|t| item_tabs::TabInfo {
                id: t.id,
                used: t.used,
                preview: t.preview,
                visible: visible.contains(&Tab::Item(t.id)),
            })
            .collect();
        let mut keep = keep.to_vec();
        keep.extend(self.focus.item());
        for id in item_tabs::to_close(&tabs, self.settings.max_library_tabs(), &keep) {
            self.close_item_tab(id);
        }
    }

    /// Close an item tab. Nothing is lost: its edits are the library's.
    fn close_item_tab(&mut self, id: u64) {
        if let Some(ed) = self.editor(id) {
            if let Err(e) = ed.lib.doc.commit_text_edit() {
                *ed.message = Some(e);
            }
            ed.lib.doc.close_group();
        }
        if let Some(tile) = self.tree.tiles.find_pane(&Tab::Item(id)) {
            self.tree.remove_recursively(tile);
        }
        self.remove_item_tab(id);
    }

    /// Drop an item tab's state (its tile is gone or replaced).
    fn remove_item_tab(&mut self, id: u64) {
        for l in self.all_libs_mut() {
            l.ui.remove_tab(id);
        }
        if self.focus.item() == Some(id) {
            self.focus = Focus::Project;
        }
    }

    /// Close the item tabs of a library.
    fn close_lib_tabs(&mut self, key: u64) {
        let ids: Vec<u64> = self.lib_ref(key).map_or(Vec::new(), |l| l.tabs.iter().map(|t| t.id).collect());
        for id in ids {
            self.close_item_tab(id);
        }
    }

    /// Per frame: tabs of deleted items close, and the focused tab is the most recently
    /// used.
    fn maintain_item_tabs(&mut self) {
        self.drop_orphan_tabs();
        let Some(id) = self.focus.item() else { return };
        let clock = self.tab_clock;
        if self.all_tabs().any(|t| t.id == id && t.used != clock) {
            let used = self.tick();
            if let Some(t) = self.all_libs_mut().find_map(|l| l.into_tab_mut(id)) {
                t.used = used;
            }
        }
    }

    /// Tabs whose item is gone close; item tab states without a tile (a restored layout
    /// left them out) and tiles without a state are dropped.
    fn drop_orphan_tabs(&mut self) {
        let gone: Vec<u64> =
            self.all_libs().flat_map(|l| l.tabs().iter().filter(move |t| !l.exists(t.open)).map(|t| t.id)).collect();
        for id in gone {
            self.close_item_tab(id);
        }
        let tree = &self.tree;
        let orphans: Vec<u64> = self
            .all_libs()
            .flat_map(|l| l.tabs())
            .map(|t| t.id)
            .filter(|&id| tree.tiles.find_pane(&Tab::Item(id)).is_none())
            .collect();
        for id in orphans {
            self.remove_item_tab(id);
        }
        // And tiles without a state (the Project Library of a replaced project).
        let stale: Vec<TileId> = (self.tree.tiles.iter())
            .filter_map(|(&tile, t)| match t {
                Tile::Pane(Tab::Item(id)) if self.lib_of_tab(*id).is_none() => Some(tile),
                _ => None,
            })
            .collect();
        for tile in stale {
            self.tree.remove_recursively(tile);
        }
    }

    /// Unload a library and close its tabs (unsaved changes are lost).
    fn unload_library(&mut self, key: u64) {
        self.close_lib_tabs(key);
        self.session.libraries.remove(key);
        self.reconcile_tabs();
    }

    /// Bring the loaded libraries in line with the project's library files (opening a
    /// project, adding or removing a library, undo and redo of those).
    fn sync_libraries(&mut self) {
        for l in self.session.sync_libraries() {
            // The tabs of an unloaded library close.
            let tabs = self.lib_tabs.iter().filter(|t| t.key == l.key).flat_map(|t| &t.tabs);
            for id in tabs.map(|t| t.id).collect::<Vec<_>>() {
                if let Some(tile) = self.tree.tiles.find_pane(&Tab::Item(id)) {
                    self.tree.remove_recursively(tile);
                }
            }
        }
        self.reconcile_tabs();
        self.drop_orphan_tabs();
    }

    /// Whether the project lists the library's file.
    fn is_listed(&self, lib: &LibraryDoc) -> bool {
        lib.path.as_deref().is_some_and(|p| self.doc().project().libraries.contains(&project_libs::absolute(p)))
    }

    /// Add a library (saved to a file) to the project; `show`: show it in the Project panel.
    fn add_to_project(&mut self, lib: LibraryDoc, show: bool) -> Option<u64> {
        let loaded: Vec<&LibraryDoc> = self.session.libraries.iter().map(|l| &l.doc).collect();
        match project_libs::add_to_project(&mut self.session.project.doc, &loaded, &lib) {
            Ok(()) => {
                let name = lib.name().to_string();
                let key = self.add_library(lib, show);
                self.set_status(format!("Added library {name} to the project"));
                Some(key)
            }
            Err(e) => {
                self.set_status(e);
                None
            }
        }
    }

    /// Add a library file to the project (or show it, if it is already there).
    fn add_library_file(&mut self, path: &std::path::Path, show: bool) {
        let loaded = self.libs().find(|l| l.lib.path.as_deref().is_some_and(|p| same_file(p, path))).map(|l| l.key);
        if let Some(key) = loaded {
            if !self.loaded_ref(key).is_some_and(|l| self.is_listed(l.lib)) {
                // Dropped from the project while it had unsaved changes: add it again.
                let command = Command::AddLibrary { path: project_libs::absolute(path) };
                if let Err(e) = self.doc_mut().execute(command) {
                    return self.set_status(e.to_string());
                }
            }
            if show {
                self.show_library_node(key);
            }
            return;
        }
        match LibraryDoc::open(path) {
            Ok(lib) => {
                self.add_to_project(lib, show);
            }
            Err(e) => self.set_status(format!("Could not open library: {e}")),
        }
    }

    /// Ask for the SVG file the Image tool places.
    fn pick_image(&mut self, board: bool) {
        let dialog =
            crate::file_dialog::FileDialog::new().set_title("Place an image").add_filter("SVG image", &["svg"]);
        let dialog = match &self.doc().path {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        };
        self.show_file_dialog(dialog, Kind::PickFile, Chosen::Image { board });
    }

    /// Give the Image tool the SVG at `path`, or say why it can't be placed.
    fn load_image(&mut self, board: bool, path: &std::path::Path) {
        let name = path.file_name().map_or("image.svg".into(), |n| n.to_string_lossy().into_owned());
        let placing = model::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|svg| view::image_tool::ImagePlacing::new(&name, svg));
        match placing {
            Ok(placing) => {
                let art = editor_core::art::convert(&placing.svg, false);
                if let Ok(art) = art.as_ref()
                    && !art.warnings.is_empty()
                {
                    self.set_status(format!("{name}: {}", art.warnings.join("; ")));
                }
                if board && self.pcb.tool() == PcbTool::Image {
                    self.pcb.image = Some(placing);
                } else if !board && self.sch.tool() == SchTool::Image {
                    self.sch.image = Some(placing);
                }
            }
            Err(e) => {
                self.set_status(format!("Can't place {name}: {e}"));
                self.image_tool_done(board);
            }
        }
    }

    /// Back to Select from an Image tool that has no image.
    fn image_tool_done(&mut self, board: bool) {
        if board && self.pcb.tool() == PcbTool::Image && self.pcb.image.is_none() {
            self.set_pcb_tool(PcbTool::Select);
        } else if !board && self.sch.tool() == SchTool::Image && self.sch.image.is_none() {
            self.set_sch_tool(SchTool::Select);
        }
    }

    /// A file dialog for library files, starting in the project folder.
    fn library_dialog(&self, title: &str) -> crate::file_dialog::FileDialog {
        let dialog = crate::file_dialog::FileDialog::new().set_title(title).add_filter("PCB library", &["pcblib"]);
        match &self.doc().path {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        }
    }

    /// New library: choose its file right away, then it is added to the project.
    fn new_library(&mut self) {
        let dialog = self.library_dialog("New library").set_file_name("New library.pcblib");
        self.show_file_dialog(dialog, Kind::Save, Chosen::NewLibrary);
    }

    fn create_library(&mut self, path: &std::path::Path) {
        let name = path.file_stem().map_or("New library".into(), |s| s.to_string_lossy().into_owned());
        let mut lib = LibraryDoc::new(Library::new(name));
        match lib.save_as(path) {
            Ok(()) => {
                self.add_to_project(lib, true);
            }
            Err(e) => self.set_status(format!("Could not create library: {e}")),
        }
    }

    /// Add an existing library file to the project.
    fn open_library(&mut self) {
        let dialog = self.library_dialog("Add library");
        self.show_file_dialog(dialog, Kind::PickFile, Chosen::AddLibrary);
    }

    /// Save a library (Save As when `choose` or it has no file yet). Runs `then` once
    /// saved (right away, or after the Save As file dialog succeeds).
    fn save_library(&mut self, key: u64, choose: bool, then: Option<Then>) -> SaveOutcome {
        if key == PROJECT_LIB {
            return self.save(choose, then);
        }
        let Some(l) = self.loaded_ref(key) else { return SaveOutcome::Failed };
        if l.is_builtin() {
            let dialog = self.library_dialog("Save a copy of the built-in library").set_file_name("Parts.pcblib");
            return if self.show_file_dialog(dialog, Kind::Save, Chosen::SaveBuiltinCopy(key, then)) {
                SaveOutcome::DialogOpened
            } else {
                SaveOutcome::Failed
            };
        }
        match (l.lib.path.clone(), choose) {
            (Some(path), false) => {
                if self.save_library_to(key, &path) {
                    if let Some(then) = then {
                        then(self);
                    }
                    SaveOutcome::Saved
                } else {
                    SaveOutcome::Failed
                }
            }
            _ => {
                let name = format!("{}.pcblib", l.lib.name());
                let dialog = self.library_dialog("Save library").set_file_name(name);
                if self.show_file_dialog(dialog, Kind::Save, Chosen::SaveLibrary(key, then)) {
                    SaveOutcome::DialogOpened
                } else {
                    SaveOutcome::Failed
                }
            }
        }
    }

    fn save_library_to(&mut self, key: u64, path: &std::path::Path) -> bool {
        let Some(l) = self.lib(key) else { return false };
        let old = l.lib.path.clone();
        if let Err(e) = l.lib.save_as(path) {
            self.set_status(format!("Save failed: {e}"));
            return false;
        }
        self.set_status(format!("Saved library {}", path.display()));
        // The project follows the file (a new file, or a library that wasn't in it yet).
        if let Some(command) = project_libs::after_save(&self.doc().project().libraries, old.as_deref(), path)
            && let Err(e) = self.doc_mut().execute(command)
        {
            self.set_status(e.to_string());
        }
        self.session.libraries.resync();
        true
    }

    /// The built-in library is read-only; "save" makes a copy of it (a library of its
    /// own) and adds that to the project.
    fn save_builtin_copy(&mut self, key: u64, path: &std::path::Path) -> bool {
        let Some(l) = self.lib(key) else { return false };
        let mut copy = project_libs::copy_for(l.lib.library(), path);
        if let Err(e) = copy.save_as(path) {
            self.set_status(format!("Save failed: {e}"));
            return false;
        }
        self.add_to_project(copy, true).is_some()
    }

    /// Ask to save a library's changes; like [`Self::confirm_discard`].
    fn confirm_discard_library(&mut self, key: u64, then: impl FnOnce(&mut Self) + 'static) {
        if key == PROJECT_LIB {
            return then(self);
        }
        let Some(l) = self.lib(key) else { return then(self) };
        if !l.lib.is_modified() {
            return then(self);
        }
        let question = format!("Save changes to library \"{}\"?", l.lib.name());
        self.show_ask(crate::ask::Prompt::save(
            question,
            Box::new(move |a, answer| match answer {
                crate::ask::Answer::Primary => {
                    a.save_library(key, false, Some(Box::new(then)));
                }
                crate::ask::Answer::Secondary => then(a),
                crate::ask::Answer::Cancel | crate::ask::Answer::Selected(_) => {}
            }),
        ));
    }

    /// Close a library outside the project (Project panel), asking about its changes:
    /// its tabs close and it is unloaded.
    fn close_library(&mut self, key: u64) {
        if key == PROJECT_LIB {
            return;
        }
        self.confirm_discard_library(key, move |a| {
            a.close_lib_tabs(key);
            let Some(l) = a.loaded_ref(key) else { return };
            let (builtin, listed, discarded) = (l.is_builtin(), a.is_listed(l.lib), l.lib.is_modified());
            if !builtin && (discarded || !listed) {
                a.session.libraries.remove(key);
                a.session.libraries.resync();
                a.reconcile_tabs();
            }
        });
    }

    /// Remove a library from the project (asking about unsaved changes first).
    fn remove_library(&mut self, key: u64) {
        self.confirm_discard_library(key, move |a| {
            let Some(l) = a.loaded_ref(key) else { return };
            let path = l.lib.path.as_deref().map(project_libs::absolute);
            let name = l.lib.name().to_string();
            if let Some(path) = path.filter(|p| a.doc().project().libraries.contains(p))
                && let Err(e) = a.doc_mut().execute(Command::RemoveLibrary { path })
            {
                return a.set_status(e.to_string());
            }
            a.unload_library(key);
            a.set_status(format!("Removed library {name} from the project"));
        });
    }

    /// Remove a library file that could not be loaded from the project.
    fn remove_missing_library(&mut self, path: PathBuf) {
        if let Err(e) = self.doc_mut().execute(Command::RemoveLibrary { path }) {
            self.set_status(e.to_string());
        }
    }

    /// Point a library file that could not be loaded at another file.
    fn locate_missing_library(&mut self, from: PathBuf) {
        let title = format!("Locate {}", from.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
        let dialog = self.library_dialog(&title);
        self.show_file_dialog(dialog, Kind::PickFile, Chosen::LocateLibrary(from));
    }

    fn relink_library(&mut self, from: PathBuf, to: &std::path::Path) {
        let to = project_libs::absolute(to);
        let lib = match LibraryDoc::open(&to) {
            Ok(lib) => lib,
            Err(e) => return self.set_status(format!("Could not open library: {e}")),
        };
        let others: Vec<PathBuf> = self.doc().project().libraries.iter().filter(|p| **p != from).cloned().collect();
        let loaded: Vec<&LibraryDoc> = self.session.libraries.iter().map(|l| &l.doc).collect();
        if let Err(e) = project_libs::check_new(&others, &loaded, &lib) {
            return self.set_status(e);
        }
        match self.doc_mut().execute(Command::RelinkLibrary { from, to }) {
            Ok(_) => {
                self.load_library(lib);
                self.sync_libraries();
            }
            Err(e) => self.set_status(e.to_string()),
        }
    }

    /// Open a part, symbol or footprint by name, searching the libraries from the last
    /// loaded one (development aid).
    fn show_by_name(&mut self, name: &str) {
        // "symbol:NAME" / "footprint:NAME" / "part:NAME", or the first match of NAME.
        let (kind, name) = name.split_once(':').unwrap_or(("", name));
        let find = |lib: &Library| {
            let part = lib.parts.iter().find(|p| p.name == name).filter(|_| matches!(kind, "" | "part"));
            let symbol = lib.symbols.iter().find(|s| s.name == name).filter(|_| matches!(kind, "" | "symbol"));
            let footprint = lib.footprints.iter().find(|f| f.name == name).filter(|_| matches!(kind, "" | "footprint"));
            if let Some(p) = part {
                Some(Open::Part(p.id))
            } else if let Some(s) = symbol {
                Some(Open::Item(Item::Symbol(s.id)))
            } else {
                footprint.map(|f| Open::Item(Item::Footprint(f.id)))
            }
        };
        let Some((key, open)) =
            self.session.libraries.iter().rev().find_map(|l| find(l.doc.library()).map(|o| (l.key, o)))
        else {
            return;
        };
        self.open_item(key, open, false, true);
    }

    /// Insert imported objects into library `target` (or a new library named `new_name`).
    /// Returns the library key and the (added, replaced) counts.
    fn import_into(
        &mut self,
        target: Option<u64>,
        new_name: &str,
        imported: &kicad::Imported,
    ) -> Result<(u64, usize, usize), String> {
        if imported.symbols.is_empty() && imported.footprints.is_empty() {
            return Err(if imported.errors.is_empty() {
                "nothing to import".into()
            } else {
                imported.errors.join("; ")
            });
        }
        let (key, added, replaced) =
            self.session.import_into(target, new_name, &imported.symbols, &imported.footprints, &imported.parts)?;
        self.reconcile_tabs();
        Ok((key, added, replaced))
    }

    /// Import from KiCad into library `target` (or a new library named `new_name`).
    /// Returns the library key, what was imported and the (added, replaced) counts.
    fn kicad_import_into(
        &mut self,
        target: Option<u64>,
        new_name: &str,
        req: &kicad::Request,
    ) -> Result<(u64, kicad::Imported, usize, usize), String> {
        let imported = self.kicad_libs.import(req);
        let (key, added, replaced) = self.import_into(target, new_name, &imported)?;
        Ok((key, imported, added, replaced))
    }

    /// Import from the KiCad window.
    fn run_kicad_import(&mut self, target: Option<u64>, req: kicad::Request) {
        let imported = self.kicad_libs.import(&req);
        self.finish_import(target, "KiCad", imported);
    }

    /// Insert LCSC parts fetched for the import window or an agent.
    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc_done(&mut self, done: crate::lcsc_import::Done) {
        use crate::lcsc_import::Done;
        let convert = |i: easyeda::Imported| kicad::Imported {
            symbols: i.symbols,
            footprints: i.footprints,
            parts: i.parts,
            warnings: i.warnings,
            errors: i.errors,
        };
        match done {
            Done::Window(target, imported) => self.finish_import(target, "LCSC", convert(imported)),
            Done::Agent(request, imported, reply) => {
                let new_name = request.library.as_deref().unwrap_or("LCSC import");
                let target = self.libs().find(|l| l.lib.name() == new_name).map(|l| l.key);
                let parts = convert(imported.clone());
                let result = self.import_into(target, new_name, &parts).map(|(key, added, replaced)| {
                    let library = self.lib(key).map(|l| l.lib.name().to_string()).unwrap_or_default();
                    mcp::Reply::Json(mcp::host::lcsc_import_reply(&library, added, replaced, &imported))
                });
                let _ = reply.send(result);
            }
        }
    }

    /// Insert what the import window imported from `source`, report it and open the first item.
    fn finish_import(&mut self, target: Option<u64>, source: &str, imported: kicad::Imported) {
        match self.import_into(target, &format!("{source} import"), &imported) {
            Ok((key, added, replaced)) => {
                let name = self.lib(key).map(|l| l.lib.name().to_string()).unwrap_or_default();
                self.kicad.target = Some(key);
                match source {
                    #[cfg(not(target_arch = "wasm32"))]
                    "LCSC" => self.kicad.lcsc.finish(),
                    _ => self.kicad.finish(),
                }
                self.import_report = Some(ImportReport::parts(source, &imported, &name, added, replaced));
                self.set_status(format!("Imported from {source} into {name}"));
                let first = (imported.parts.first().map(|p| Open::Part(p.id)))
                    .or(imported.symbols.first().map(|s| Open::Item(Item::Symbol(s.id))))
                    .or(imported.footprints.first().map(|f| Open::Item(Item::Footprint(f.id))));
                match first {
                    Some(open) => _ = self.open_item(key, open, false, true),
                    None => self.show_library_node(key),
                }
            }
            Err(e) => self.import_report = Some(ImportReport::failed(source, e)),
        }
    }

    /// Answer an agent's KiCad import.
    fn agent_kicad_import(&mut self, job: mcp::host::KicadImport) -> Result<serde_json::Value, String> {
        let req = mcp::host::kicad_request(&job, |symbol| self.kicad_libs.suggested(symbol))?;
        let target = job.library.as_deref().and_then(|n| self.libs().find(|l| l.lib.name() == n)).map(|l| l.key);
        let target = target.or_else(|| self.libs().find(|l| l.lib.name() == "KiCad import").map(|l| l.key));
        let new_name = job.library.as_deref().unwrap_or("KiCad import");
        let (key, imported, added, replaced) = self.kicad_import_into(target, new_name, &req)?;
        let library = self.lib(key).map(|l| l.lib.name().to_string()).unwrap_or_default();
        Ok(mcp::host::kicad_import_reply(&library, added, replaced, &imported, &req))
    }

    /// Update project parts from their libraries (`(library index, part)`).
    fn update_parts(&mut self, parts: &[(usize, Id)]) {
        let mut by_lib: Vec<(usize, Vec<Id>)> = Vec::new();
        for &(lib, part) in parts {
            match by_lib.iter_mut().find(|(l, _)| *l == lib) {
                Some((_, v)) => v.push(part),
                None => by_lib.push((lib, vec![part])),
            }
        }
        let mut updated = 0;
        for (lib, parts) in by_lib {
            let command = Command::update_parts(self.session.libraries[lib].doc.library(), &parts);
            match command.and_then(|c| self.doc_mut().execute(c)) {
                Ok(_) => updated += parts.len(),
                Err(e) => return self.set_status(format!("Update failed: {e}")),
            }
        }
        self.set_status(format!("Updated {updated} part(s) from library"));
    }

    // ------------------------------------------------------------------------------------
    // Editing

    fn undo(&mut self) {
        if self.busy() {
            return;
        }
        match self.doc().editor().history().undo_label().map(str::to_string) {
            Some(label) => {
                self.doc_mut().undo();
                self.set_status(format!("Undo: {label}"));
            }
            None => self.set_status("Nothing to undo"),
        }
    }

    fn redo(&mut self) {
        if self.busy() {
            return;
        }
        match self.doc().editor().history().redo_label().map(str::to_string) {
            Some(label) => {
                self.doc_mut().redo();
                self.set_status(format!("Redo: {label}"));
            }
            None => self.set_status("Nothing to redo"),
        }
    }

    /// Start placing a part (it follows the cursor until clicked): in the schematic, or
    /// on the board for a board part. Imports it from library `lib_key` if the project
    /// doesn't have it yet.
    fn place_part(&mut self, lib_key: Option<u64>, part: Id) {
        if !self.doc().project().library.parts.contains(part) {
            let Some(l) = lib_key.and_then(|k| self.loaded_ref(k)) else { return };
            let issues = l.lib.library().validate();
            if !issues.is_empty() {
                return self.set_status(format!("Library has problems: {}", issues[0]));
            }
            let command = Command::import_parts(l.lib.library(), &[part]);
            if let Err(e) = command.and_then(|c| self.doc_mut().execute(c)) {
                return self.set_status(format!("Import failed: {e}"));
            }
        }
        if self.doc().project().library.parts.get(part).is_some_and(Part::is_board_part) {
            self.show_view(ViewId::Board);
            self.set_pcb_tool(PcbTool::Place);
            self.pcb.place(part);
            return;
        }
        self.focus_schematic();
        self.set_sch_tool(SchTool::Place);
        self.sch.place(part);
    }

    /// Start dragging a part from library `owner` (Project tree, Parts panel).
    fn start_part_drag(&mut self, owner: Owner, part: Id) {
        let lib = match owner {
            Owner::Project => Some(&self.session.project),
            Owner::Lib(k) => self.loaded_ref(k).map(|l| l.lib),
        };
        let Some(p) = lib.and_then(|l| l.library().parts.get(part)) else { return };
        let (name, board) = (p.name.clone(), p.is_board_part());
        self.part_drag = Some(PartDrag { owner, part, name, board, over: None, started: None, dropped: false });
    }

    /// Per frame, after the canvases: a dragged part entering a canvas that takes it
    /// starts the Place tool there; its name follows the pointer elsewhere. Released
    /// anywhere but where it started the tool, the tool ends again.
    fn update_part_drag(&mut self, ctx: &egui::Context) {
        let Some(d) = self.part_drag.clone() else { return };
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.part_drag = None;
            if d.started.is_some() && !d.dropped {
                if d.board {
                    self.set_pcb_tool(PcbTool::Select);
                } else {
                    self.set_sch_tool(SchTool::Select);
                }
            }
            return;
        }
        ctx.request_repaint();
        match d.over {
            Some(view) if d.started != Some(view) => {
                self.active = view;
                self.focus = Focus::Project;
                let key = match d.owner {
                    Owner::Project => None,
                    Owner::Lib(k) => Some(k),
                };
                self.place_part(key, d.part);
                // Keys (R, X, Esc) go to the canvas, not a panel's list or field.
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
                if let Some(d) = &mut self.part_drag {
                    d.started = Some(view);
                }
            }
            Some(_) => {}
            None => {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(pos) = ctx.pointer_latest_pos() {
                    egui::Area::new(egui::Id::unique("part_drag"))
                        .order(egui::Order::Tooltip)
                        .fixed_pos(pos + egui::vec2(14.0, 10.0))
                        .interactable(false)
                        .show(ctx, |ui| {
                            egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(&d.name));
                        });
                }
            }
        }
    }

    /// After tab changes (clicks, drag and drop, closing): keyboard focus goes to a view
    /// or item tab that is visible.
    fn follow_visible_tabs(&mut self) {
        let visible: Vec<Tab> =
            self.tree.active_tiles().into_iter().filter_map(|t| self.tree.tiles.get_pane(&t).copied()).collect();
        match self.focus {
            Focus::Item(id) if !visible.contains(&Tab::Item(id)) => self.focus = Focus::Project,
            Focus::Gerber if !visible.contains(&Tab::Gerber) => self.focus = Focus::Project,
            Focus::Simulation(a) if !visible.contains(&Tab::Simulation(a)) => self.focus = Focus::Project,
            _ => {}
        }
        if self.focus.item().is_none() && !visible.contains(&Tab::View(self.active)) {
            match visible.iter().find_map(|t| if let Tab::View(k) = t { Some(*k) } else { None }) {
                Some(kind) => self.active = kind,
                None if self.focus == Focus::Project => {
                    if let Some(id) = visible.iter().find_map(|t| if let Tab::Item(k) = t { Some(*k) } else { None }) {
                        self.focus = Focus::Item(id);
                    }
                }
                None => {}
            }
        }
    }

    /// Schematic and PCB are open in different tab groups (visible at the same time).
    fn is_side_by_side(&self) -> bool {
        let parent = |k| self.tree.tiles.find_pane(&Tab::View(k)).and_then(|t| self.tree.tiles.parent_of(t));
        match (parent(self.sheet_view()), parent(ViewId::Board)) {
            (Some(a), Some(b)) => a != b,
            _ => false,
        }
    }

    /// Is the tab in front of its group?
    fn is_tab_visible(&self, tab: Tab) -> bool {
        self.tree.active_tiles().into_iter().any(|t| self.tree.tiles.get_pane(&t) == Some(&tab))
    }

    /// Does the view have a tab (it may be behind another one)?
    fn is_open(&self, view: ViewId) -> bool {
        self.tree.tiles.find_pane(&Tab::View(view)).is_some()
    }

    /// Close a view's tab. Its camera and selection stay for when it is shown again; a
    /// tool in progress is cancelled.
    fn close_view(&mut self, view: ViewId) {
        let Some(tile) = self.tree.tiles.find_pane(&Tab::View(view)) else { return };
        self.view_groups.retain(|(v, _)| *v != view);
        if let Some(group) = self.tree.tiles.parent_of(tile) {
            self.view_groups.push((view, group));
        }
        self.tree.remove_recursively(tile);
        match view.kind() {
            ViewKind::Schematic => self.set_sch_tool(SchTool::Select),
            ViewKind::Board => self.set_pcb_tool(PcbTool::Select),
        }
        let pane = self.panes.get(view);
        pane.it.reset();
        pane.it.refresh(&mut self.session.project.doc.target(view));
        if self.hovered == Some(view) {
            self.hovered = None;
        }
        self.follow_visible_tabs();
    }

    /// Rearrange: everything as tabs of one area, or schematic (sheets and libraries)
    /// left and the PCB right.
    fn set_layout(&mut self, side_by_side: bool) {
        let root = self.doc().root();
        let sheets = self.doc().sheet_views().map(|v| Tab::View(v.id)).filter(|t| *t != Tab::View(root));
        let items: Vec<Tab> = self.all_tabs().map(|t| Tab::Item(t.id)).collect();
        let others: Vec<Tab> = sheets.chain(items).filter(|t| self.tree.tiles.find_pane(t).is_some()).collect();
        let mut tree = if side_by_side { side_by_side_tree(root) } else { default_tree(root) };
        let group =
            tree.tiles.find_pane(&Tab::View(root)).and_then(|t| tree.tiles.parent_of(t)).expect("schematic tab");
        for tab in others {
            let tile = tree.tiles.insert_pane(tab);
            if let Some(Tile::Container(c)) = tree.tiles.get_mut(group) {
                c.add_child(tile);
            }
        }
        self.tree = tree;
        // Tile ids are sequential: the old tree's groups must not be looked up in the new one.
        self.view_groups.clear();
        self.show_view(self.active);
        for pane in self.panes.iter_mut() {
            pane.canvas.request_fit();
        }
    }

    /// Bring a view's tab to the front and give it keyboard focus, opening it if it was
    /// closed: in the tab group it was in, else next to the schematic, the item tab used
    /// last or the board.
    fn show_view(&mut self, view: ViewId) {
        let sheet = self.sheet_view();
        self.active = view;
        self.focus = Focus::Project;
        if let Some(s) = view.sheet() {
            self.last_sheet = Some(s);
        }
        let tile = match self.tree.tiles.find_pane(&Tab::View(view)) {
            Some(tile) => tile,
            None => {
                let root = self.doc().root();
                let item = self.all_tabs().max_by_key(|t| t.used).map(|t| Tab::Item(t.id));
                let mut near = vec![Tab::View(sheet), Tab::View(root)];
                near.extend(item);
                if view != ViewId::Board {
                    near.push(Tab::View(ViewId::Board));
                }
                let group = self.view_groups.iter().find(|(v, _)| *v == view).map(|(_, g)| *g);
                let tile = insert_tab(&mut self.tree, Tab::View(view), group, &near);
                self.panes.get(view).canvas.request_fit();
                tile
            }
        };
        self.tree.make_active(|id, _| id == tile);
    }

    /// Give the schematic tab (of the sheet worked on) keyboard focus and bring it to the
    /// front.
    fn focus_schematic(&mut self) {
        self.show_view(self.sheet_view());
    }

    fn set_sch_tool(&mut self, tool: SchTool) {
        self.commit_text_edit();
        let view = self.sheet_view();
        let pane = self.panes.get(view);
        if tool != SchTool::Select {
            pane.it.reset();
            pane.it.refresh(&mut self.session.project.doc.target(view));
        }
        self.sch.set_tool(tool);
    }

    /// Cross-probing: the schematic's and the board's selections are kept in sync. When a
    /// view's selection changes (the active one's first), the other kind's views select
    /// its counterpart instead of what they had (symbols ↔ footprints, schematic net
    /// objects ↔ their tracks and vias); a new schematic selection also clears other
    /// sheets'. Switching views changes nothing: the view switched to holds the
    /// counterpart already.
    fn sync_selection(&mut self) {
        let known = |synced: &[(ViewId, Vec<ObjectId>)], view: ViewId| {
            synced.iter().find(|(v, _)| *v == view).map_or(&[][..], |(_, s)| s.as_slice()).to_vec()
        };
        let changed = |p: &Pane| p.it.selection != known(&self.synced, p.view);
        let from = match self.panes.find(self.active).filter(|p| changed(p)) {
            Some(p) => p.view,
            None => match self.panes.iter().find(|p| changed(p)) {
                Some(p) => p.view,
                None => return,
            },
        };
        let selection = self.panes.selection(from);
        let doc = &mut self.session.project.doc;
        let probe = view::probe::cross_probe(doc.project(), doc.connectivity(), doc.copper(), from.kind(), &selection);
        let mut views: Vec<ViewId> = self.panes.iter().map(|p| p.view).filter(|&v| v != from).collect();
        // Sheets not shown yet hold their part too.
        if from == ViewId::Board {
            let sch = &doc.project().schematic;
            for sheet in probe.objects.iter().filter_map(|&id| sch.sheet_of(id)).map(ViewId::Sheet) {
                if !views.contains(&sheet) {
                    views.push(sheet);
                }
            }
        }
        for view in views {
            let ids = view::probe::synced_selection(doc.project(), from, &probe, view);
            let pane = self.panes.get(view);
            if pane.it.selection != ids {
                pane.it.set_selection(&mut doc.target(view), ids);
            }
        }
        self.synced = self.panes.iter().map(|p| (p.view, p.it.selection.clone())).collect();
    }

    /// Net highlights: the nets of the selection (the board's and the sheet's shown last,
    /// in sync), on the board with their pads and zones; or the net being routed.
    fn update_highlights(&mut self) {
        let sheet = self.sheet_view();
        let (board, schematic) = (self.panes.selection(ViewId::Board), self.panes.selection(sheet));
        let routing = self.pcb.routing_net().or(self.pcb.zone_net()).map(str::to_string);
        let key = Some((sheet, board.clone(), schematic.clone(), self.doc().revision, routing.clone()));
        if key == self.probe_key {
            return;
        }
        self.probe_key = key;
        let doc = self.doc_mut();
        let (project, conn, copper) = (doc.project(), doc.connectivity(), doc.copper());
        let mut nets = view::probe::cross_probe(project, conn, copper, ViewKind::Board, &board).nets;
        nets.extend(view::probe::cross_probe(project, conn, copper, ViewKind::Schematic, &schematic).nets);
        nets.sort();
        nets.dedup();
        let nets = routing.map_or(nets, |n| vec![n]);
        doc.highlight_nets(&nets);
    }

    /// Where keyboard shortcuts go.
    fn context(&self) -> Context {
        match (self.focus.item(), self.active.kind()) {
            (Some(_), _) => Context::Library,
            (None, ViewKind::Schematic) => Context::Schematic,
            (None, ViewKind::Board) => Context::Board,
        }
    }

    /// Schematic tool shortcuts. Returns true if handled.
    fn sch_action(&mut self, action: Action) -> bool {
        let tool = match action {
            Action::SchWire => SchTool::Wire,
            Action::SchBus => SchTool::Bus,
            Action::SchBusEntry => SchTool::BusEntry,
            Action::SchLabel => SchTool::Label,
            Action::SchText => SchTool::Text,
            Action::SchLine => SchTool::Draw(Draw::Line),
            Action::SchRect => SchTool::Draw(Draw::Rect),
            Action::SchCircle => SchTool::Draw(Draw::Circle),
            Action::SchArc => SchTool::Draw(Draw::Arc),
            Action::SchPolygon => SchTool::Draw(Draw::Polygon),
            Action::SchPower => SchTool::Power,
            Action::SchJunction => SchTool::Junction,
            Action::SchNoConnect => SchTool::NoConnect,
            Action::SchPowerFlag => SchTool::PowerFlag,
            Action::SchProbe => SchTool::Probe,
            Action::ToolSelect => SchTool::Select,
            Action::Posture => {
                // Turns the arc being drawn; else flips the wire's or track's corner.
                self.sch.flip_arc();
                self.sch.toggle_posture();
                return true;
            }
            Action::NextCorners => {
                if let Some(name) = self.sch.next_corners() {
                    self.set_status(format!("Corners: {name}"));
                }
                return true;
            }
            _ if !self.sch.is_placing() => return false,
            Action::Rotate => {
                self.sch.rotate();
                return true;
            }
            Action::Mirror => {
                self.sch.mirror();
                return true;
            }
            Action::Cancel => {
                self.sch.escape();
                return true;
            }
            _ => return false,
        };
        self.set_sch_tool(tool);
        true
    }

    fn set_pcb_tool(&mut self, tool: PcbTool) {
        self.commit_text_edit();
        let pane = self.panes.get(ViewId::Board);
        if tool != PcbTool::Select {
            pane.it.reset();
            pane.it.refresh(&mut self.session.project.doc.target(ViewId::Board));
        }
        self.pcb.set_tool(tool);
    }

    /// Board tool shortcuts. Returns true if handled.
    fn pcb_action(&mut self, action: Action) -> bool {
        let tool = match action {
            Action::PcbRoute => PcbTool::Route,
            Action::PcbVia => PcbTool::Via,
            Action::PcbOutline => PcbTool::Outline,
            Action::PcbZone => PcbTool::Zone,
            Action::PcbKeepout => PcbTool::Keepout,
            Action::PcbCutout => PcbTool::Cutout,
            Action::PcbText => PcbTool::Text,
            Action::PcbLine => PcbTool::Draw(Draw::Line),
            Action::PcbRect => PcbTool::Draw(Draw::Rect),
            Action::PcbCircle => PcbTool::Draw(Draw::Circle),
            Action::PcbArc => PcbTool::Draw(Draw::Arc),
            Action::PcbPolygon => PcbTool::Draw(Draw::Polygon),
            Action::MeasureClearance => {
                if self.pcb.tool() != PcbTool::Measure {
                    self.set_pcb_tool(PcbTool::Measure);
                }
                let mode = self.pcb.toggle_clearance();
                self.set_status(mode);
                return true;
            }
            Action::ToolMeasure => PcbTool::Measure,
            Action::ToolSelect => PcbTool::Select,
            Action::Posture => {
                // Turns the arc being drawn; else flips the wire's or track's corner.
                self.pcb.flip_arc();
                self.pcb.toggle_posture();
                return true;
            }
            Action::NextCorners => {
                if let Some(name) = self.pcb.next_corners() {
                    self.set_status(format!("Corners: {name}"));
                }
                return true;
            }
            Action::PcbNextLayer => {
                // Shift+L: the via even where it breaks a rule.
                self.pcb.force = self.egui_ctx.input(|i| i.modifiers.shift);
                let r = self.pcb.next_layer(&mut self.session.project.doc);
                self.pcb.force = false;
                if let Err(e) = r {
                    self.set_status(e);
                }
                return true;
            }
            Action::NextRouteMode => {
                let s = &mut self.pcb.settings;
                s.route_mode = s.route_mode.next();
                let label = s.route_mode.label();
                self.set_status(format!("Routing: {label}"));
                return true;
            }
            Action::Cancel if self.pcb.is_placing() => {
                self.pcb.escape();
                return true;
            }
            Action::Rotate | Action::Rotate45
                if matches!(self.pcb.tool(), PcbTool::Place | PcbTool::Text | PcbTool::Image) =>
            {
                self.pcb.rotate_by(if action == Action::Rotate { Angle::DEG90 } else { Angle::deg(45.0) });
                return true;
            }
            Action::Flip
                if matches!(self.pcb.tool(), PcbTool::Place | PcbTool::Text | PcbTool::Draw(_) | PcbTool::Image) =>
            {
                self.pcb.flip();
                return true;
            }
            _ => return false,
        };
        self.set_pcb_tool(tool);
        true
    }

    // ------------------------------------------------------------------------------------
    // Clipboard

    /// Cut, copy, paste and duplicate in the focused library item or the active view.
    fn clipboard_action(&mut self, action: Action) {
        if action == Action::Copy
            && let Some(text) = self.measure_reading()
        {
            self.copy_out = Some(text);
            return self.set_status("Copied the measurement");
        }
        if self.gerber_focused() || matches!(self.focus, Focus::Simulation(_)) {
            return;
        }
        let result = if let Some(id) = self.focus.item() {
            let before = self.tab_revision(id);
            let r = self.lib_clipboard(id, action);
            self.keep_if_edited(id, before);
            r
        } else if self.is_open(self.active) {
            self.view_clipboard(action)
        } else {
            Ok(None)
        };
        if let Ok(Some(m)) | Err(m) = result {
            self.set_status(m);
        }
    }

    /// The measurement of the Measure tool in the focused editor, if it shows one.
    fn measure_reading(&mut self) -> Option<String> {
        let text = |r: view::measure::Reading| r.text(units::fmt);
        if self.gerber_focused() {
            return self.gerber.measure.reading().filter(|_| self.gerber.measuring).map(text);
        }
        if self.focus.item().is_some() {
            let t = self.focused_tab()?;
            return t.placer.measure.reading().filter(|_| t.placer.tool == Tool::Measure).map(text);
        }
        if self.active != ViewId::Board || self.pcb.tool() != PcbTool::Measure {
            return None;
        }
        if self.pcb.settings.clearance {
            return self.pcb.gap.as_ref().map(|g| view::measure::gap_text(g, units::fmt));
        }
        self.pcb.measure.reading().map(text)
    }

    /// The clip on the system clipboard.
    fn clip_from_clipboard(&mut self) -> Result<Clip, String> {
        let text = self.paste_text.take().or_else(clipboard::read).unwrap_or_default();
        Clip::from_text(&text).unwrap_or_else(|| Err("The clipboard holds no objects to paste".into()))
    }

    fn lib_clipboard(&mut self, tab: u64, action: Action) -> Result<Option<String>, String> {
        let pasted = if action == Action::Paste { Some(self.clip_from_clipboard()?) } else { None };
        let mut l = self.editor(tab).ok_or("The tab is gone")?;
        match action {
            Action::Paste => l.paste(&pasted.expect("read above"))?,
            Action::Duplicate => {
                let clip = l.copy(false)?;
                l.paste(&clip)?;
            }
            _ => {
                let clip = l.copy(action == Action::Cut)?;
                let n = clip.content.len();
                self.copy_out = Some(clip.to_text());
                return Ok(Some(copied(action, n)));
            }
        }
        Ok(None)
    }

    fn view_clipboard(&mut self, action: Action) -> Result<Option<String>, String> {
        if action == Action::Paste {
            let clip = self.clip_from_clipboard()?;
            self.paste_into_view(clip)?;
            return Ok(None);
        }
        let view = self.active;
        let it = &self.panes.get(view).it;
        let (grid, snap) = (it.grid, it.snap);
        let selection = it.selection.clone();
        let mut snapper = Interaction::<ObjectId>::new(grid);
        snapper.snap = snap;
        let (clip, note) = view::clipboard::copy(self.doc().project(), &selection, |p| snapper.snap(p))?;
        if action == Action::Duplicate {
            self.paste_into_view(clip)?;
            return Ok(note);
        }
        if action == Action::Cut {
            let doc = &mut self.session.project.doc;
            self.panes.get(view).it.key(&mut doc.target(view), KeyAction::Delete);
        }
        let n = clip.content.len();
        self.copy_out = Some(clip.to_text());
        Ok(Some(note.unwrap_or_else(|| copied(action, n))))
    }

    /// Paste into the view under the pointer (else the active one); the objects follow
    /// the pointer until a click.
    fn paste_into_view(&mut self, clip: Clip) -> Result<(), String> {
        if self.busy() {
            return Ok(());
        }
        let view = self.hovered.filter(|v| self.is_open(*v)).unwrap_or(self.active);
        if view.kind() == ViewKind::Schematic {
            self.sch.set_tool(SchTool::Select);
        } else {
            self.pcb.set_tool(PcbTool::Select);
        }
        self.carry_clip = Some((view, clip.clone()));
        let pointer = self.panes.get(view).canvas.cursor_world.map(|[x, y]| Point::mm(x, y));
        paste_and_carry(&mut self.session.project.doc, self.panes.get(view), view, clip, pointer)?;
        self.active = view;
        self.focus = Focus::Project;
        Ok(())
    }

    /// Keys of the Gerber tab: its tools and fitting. Returns true if handled.
    fn gerber_action(&mut self, action: Action) -> bool {
        match action {
            Action::ToolMeasure => self.gerber.set_measuring(true),
            Action::ToolSelect => self.gerber.set_measuring(false),
            Action::Cancel => self.gerber.escape(),
            Action::FitView => self.gerber.canvas.request_fit(),
            _ => return false,
        }
        true
    }

    /// Round the corners between the selected tracks with the route tool's radius.
    /// Delete a corner of a zone, keepout or polygon drawing (from its handle).
    fn delete_corner(&mut self, id: ObjectId, grip: view::handles::Grip) {
        let Some(o) = self.doc().project().get(id) else { return };
        let result = view::handles::without_corner(&o, grip)
            .and_then(|o| self.doc_mut().execute(Command::Update { objects: vec![o] }).map_err(|e| e.to_string()));
        match result {
            Ok(_) => self.panes.get(ViewId::Board).grip_hover = None,
            Err(e) => self.set_status(e),
        }
    }

    /// The selected rectangle drawing (the board outline) as a polygon, whose corners can
    /// then be added and deleted.
    fn convert_to_polygon(&mut self) {
        let sel = self.panes.selection(ViewId::Board);
        let converted: Vec<Object> = sel
            .iter()
            .filter_map(|&id| self.doc().project().get(id))
            .filter_map(|o| view::handles::rect_to_polygon(&o))
            .collect();
        if converted.is_empty() {
            return self.set_status("Select a rectangle on the board to convert");
        }
        if let Err(e) = self.doc_mut().execute(Command::Update { objects: converted }) {
            self.set_status(e.to_string());
        }
    }

    fn round_corners(&mut self) {
        let tracks: Vec<Id> = self
            .panes
            .selection(ViewId::Board)
            .iter()
            .filter_map(|id| if let ObjectId::Track(t) = id { Some(*t) } else { None })
            .collect();
        if tracks.is_empty() {
            return self.set_status("Select the tracks whose corners to round (on the board)".to_string());
        }
        let total = editor_core::fillet::corners(self.doc().project(), &tracks).len();
        let radius = self.pcb.settings.corner_radius;
        let arcs = |p: &Project| p.board.tracks.iter().filter(|t| t.mid.is_some()).count();
        let before = arcs(self.doc().project());
        match self.session.project.doc.execute(Command::RoundCorners { tracks, radius }) {
            Ok(_) => {
                let n = arcs(self.doc().project()) - before;
                self.set_status(format!("Rounded {n} of {total} corners ({} mm radius)", radius as f64 / 1e6));
            }
            Err(e) => self.set_status(e.to_string()),
        }
    }

    /// Keys, typing and the clipboard go to the text being edited in place.
    fn text_edit_input(&mut self, ctx: &egui::Context) {
        use view::text_edit::{EditKey, Mods};
        enum Input {
            Key(EditKey, Mods),
            Text(String),
            Copy,
            Cut,
        }
        let mut out: Vec<Input> = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                match e {
                    egui::Event::Key { key, pressed, modifiers, .. } => {
                        let m = Mods { shift: modifiers.shift, word: modifiers.alt, line: modifiers.command };
                        let k = match key {
                            egui::Key::ArrowLeft => Some(EditKey::Left),
                            egui::Key::ArrowRight => Some(EditKey::Right),
                            egui::Key::ArrowUp => Some(EditKey::Up),
                            egui::Key::ArrowDown => Some(EditKey::Down),
                            egui::Key::Home => Some(EditKey::Home),
                            egui::Key::End => Some(EditKey::End),
                            egui::Key::Backspace => Some(EditKey::Backspace),
                            egui::Key::Delete => Some(EditKey::Delete),
                            egui::Key::Enter => Some(EditKey::Enter),
                            egui::Key::Escape => Some(EditKey::Escape),
                            egui::Key::A if modifiers.command => Some(EditKey::SelectAll),
                            _ => None,
                        };
                        if let (true, Some(k)) = (*pressed, k) {
                            out.push(Input::Key(k, m));
                        }
                        // Other keys with ⌘ (save, undo, …) stay shortcuts; plain ones are typing.
                        let edit_key =
                            matches!(key, egui::Key::Z | egui::Key::Y | egui::Key::C | egui::Key::X | egui::Key::V);
                        !(k.is_some() || !modifiers.command || edit_key)
                    }
                    egui::Event::Text(t) | egui::Event::Paste(t) => {
                        out.push(Input::Text(t.clone()));
                        false
                    }
                    egui::Event::Copy => {
                        out.push(Input::Copy);
                        false
                    }
                    egui::Event::Cut => {
                        out.push(Input::Cut);
                        false
                    }
                    _ => true,
                }
            });
        });
        for input in out {
            let Some(doc) = self.editing_doc() else { break };
            let r = match input {
                Input::Key(k, m) => doc.text_edit_key(k, m),
                Input::Text(t) => {
                    doc.with_text_edit(|e| e.insert(&t));
                    Ok(())
                }
                Input::Copy => {
                    self.copy_out = doc.text_edit().map(|(_, e)| e.selected_text()).filter(|s| !s.is_empty());
                    Ok(())
                }
                Input::Cut => {
                    self.copy_out = doc.with_text_edit(|e| e.cut()).flatten();
                    Ok(())
                }
            };
            if let Err(e) = r {
                self.set_status(e);
            }
        }
    }

    /// Finish the text being edited (before other actions and tool changes).
    fn commit_text_edit(&mut self) {
        if let Some(doc) = self.editing_doc()
            && let Err(e) = doc.commit_text_edit()
        {
            self.set_status(e);
        }
    }

    fn run_action(&mut self, action: Action) {
        self.commit_text_edit();
        if let Some(panel) = Panel::of_action(action) {
            return self.dock.toggle(panel);
        }
        match action {
            Action::RunSimulation => return self.run_simulation(None),
            Action::RunAllSimulations => return self.run_all_simulations(),
            Action::StopSimulation => return self.session.sim.stop(),
            Action::ShowSimNetlist => return self.sim.show_window(false),
            Action::ShowSimPlot => return self.show_sim_output(),
            Action::ToggleCrosshair => {
                self.settings.crosshair = !self.settings.crosshair;
                canvas::set_crosshair(self.settings.crosshair);
                return self.save_settings();
            }
            _ => {}
        }
        if matches!(action, Action::SchFindPart | Action::PcbFindPart) {
            self.dock.show(Panel::Parts);
            return self.parts.focus_search();
        }
        if matches!(action, Action::Cut | Action::Copy | Action::Paste | Action::Duplicate) {
            return self.clipboard_action(action);
        }
        if let Some(id) = self.focus.item() {
            let before = self.tab_revision(id);
            let handled = self.lib_action(id, action);
            if !matches!(action, Action::Undo | Action::Redo) {
                self.keep_if_edited(id, before);
            }
            if handled {
                return;
            }
        }
        let gerber = self.gerber_focused();
        if gerber && self.gerber_action(action) {
            return;
        }
        let plot = match self.focus {
            Focus::Simulation(a) => self.tree.tiles.find_pane(&Tab::Simulation(a)).map(|_| a),
            _ => None,
        };
        if let Some(a) = plot {
            let state = self.sim.plot_state(a);
            match action {
                Action::FitView => return state.fit(),
                Action::Cancel => return state.clear_cursors(),
                _ => {}
            }
        }
        let plot = plot.is_some();
        // A closed view takes no keys (only the project-level actions below), nor does
        // one without focus while the Gerber tab has it.
        let view_keys = !gerber && !plot && (self.focus.item().is_some() || self.is_open(self.active));
        if view_keys && self.context() == Context::Schematic && self.sch_action(action) {
            return;
        }
        if view_keys && self.context() == Context::Board && self.pcb_action(action) {
            return;
        }
        if view_keys
            && action == Action::Delete
            && self.active == ViewId::Board
            && let Some((id, grip)) = self.panes.get(ViewId::Board).grip_hover
            && matches!(grip, view::handles::Grip::Corner { .. })
        {
            return self.delete_corner(id, grip);
        }
        let key_action = match action {
            Action::New => return self.new_document(),
            Action::NewWindow => return self.new_window(),
            Action::Settings => {
                self.settings_win.show(None, &mut self.settings);
                return;
            }
            Action::Open => return self.open(),
            Action::Save => {
                self.save(false, None);
                return;
            }
            Action::SaveAs => {
                self.save(true, None);
                return;
            }
            Action::ExportGerber => return self.export_gerber(),
            Action::ExportSchematicPdf => return self.export_schematic_pdf(),
            Action::RoundCorners => return self.round_corners(),
            Action::ConvertToPolygon => return self.convert_to_polygon(),
            Action::MoveToSheet => return self.move_to_sheet(),
            Action::CreateArray => {
                return self.set_status("Select one pad or pin in a footprint or symbol to make an array of");
            }
            Action::Cut | Action::Copy | Action::Paste | Action::Duplicate => return,
            Action::Undo => return self.undo(),
            Action::Redo => return self.redo(),
            _ if !view_keys => return,
            Action::FitView => return self.panes.get(self.active).canvas.request_fit(),
            Action::SelectAll => KeyAction::SelectAll,
            Action::Rotate => KeyAction::Rotate,
            Action::Rotate45 if self.context() == Context::Board => KeyAction::Rotate45,
            Action::Rotate45 => return self.set_status("The schematic turns in quarter turns (R)"),
            Action::Mirror => KeyAction::Mirror,
            Action::Flip => KeyAction::Flip,
            Action::Delete => KeyAction::Delete,
            Action::Cancel => KeyAction::Escape,
            Action::ToolSelect
            | Action::ToolPin
            | Action::ToolLine
            | Action::ToolRect
            | Action::ToolCircle
            | Action::ToolArc
            | Action::ToolPolygon
            | Action::ToolText
            | Action::ToolMeasure
            | Action::SchWire
            | Action::SchBus
            | Action::SchBusEntry
            | Action::SchLabel
            | Action::SchText
            | Action::SchLine
            | Action::SchRect
            | Action::SchCircle
            | Action::SchArc
            | Action::SchPolygon
            | Action::SchPower
            | Action::SchJunction
            | Action::SchNoConnect
            | Action::SchPowerFlag
            | Action::SchProbe
            | Action::Posture
            | Action::NextCorners
            | Action::PcbRoute
            | Action::PcbVia
            | Action::PcbOutline
            | Action::PcbZone
            | Action::PcbKeepout
            | Action::PcbCutout
            | Action::MeasureClearance
            | Action::PcbText
            | Action::PcbLine
            | Action::PcbRect
            | Action::PcbCircle
            | Action::PcbArc
            | Action::PcbPolygon
            | Action::PcbNextLayer
            | Action::NextRouteMode
            | Action::PanelProject
            | Action::PanelMessages
            | Action::PanelProperties
            | Action::PanelToolSettings
            | Action::PanelBoardSetup
            | Action::PanelSchematicSetup
            | Action::PanelOverview
            | Action::PanelNets
            | Action::PanelParts
            | Action::SchFindPart
            | Action::PcbFindPart
            | Action::PanelActivity
            | Action::PanelSimulation
            | Action::PanelFiles
            | Action::RunSimulation
            | Action::RunAllSimulations
            | Action::StopSimulation
            | Action::ShowSimNetlist
            | Action::ShowSimPlot
            | Action::ToggleCrosshair => return,
        };
        let view = self.active;
        if key_action == KeyAction::Delete {
            let sel = self.panes.selection(view);
            self.confirm_sheet_delete(&sel, move |a| {
                let pane = a.panes.get(view);
                pane.it.key(&mut a.session.project.doc.target(view), KeyAction::Delete);
            });
            return;
        }
        let pane = self.panes.get(view);
        pane.it.key(&mut self.session.project.doc.target(view), key_action);
    }

    /// Ask before deleting sheets that have contents (they go along), then run `then`.
    fn confirm_sheet_delete(&mut self, ids: &[ObjectId], then: impl FnOnce(&mut Self) + 'static) {
        let s = &self.doc().project().schematic;
        let full: Vec<String> = ids
            .iter()
            .filter_map(|&id| if let ObjectId::Sheet(sh) = id { s.sheets.get(sh) } else { None })
            .filter(|sh| !s.objects_on(sh.id).is_empty())
            .map(|sh| sh.name.clone())
            .collect();
        if full.is_empty() {
            return then(self);
        }
        let what = match &full[..] {
            [one] => format!("Sheet \"{one}\" is not empty."),
            many => format!(
                "Sheets {} are not empty.",
                many.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ")
            ),
        };
        let question = format!("{what} Deleting removes everything on it and its sub-sheets (undo brings it back).");
        self.ask_confirm("Delete sheet", question, "Delete", then);
    }

    /// Handle an action for the focused item tab `tab`. Returns false for project-level
    /// actions.
    fn lib_action(&mut self, tab: u64, action: Action) -> bool {
        let Some(key) = self.lib_of_tab(tab).map(|l| l.key) else { return false };
        match action {
            Action::New
            | Action::NewWindow
            | Action::Open
            | Action::Settings
            | Action::ExportGerber
            | Action::ExportSchematicPdf => {
                return false;
            }
            Action::Save | Action::SaveAs => {
                self.save_library(key, action == Action::SaveAs, None);
                return true;
            }
            _ => {}
        }
        if let Some(ed) = self.editor(tab)
            && matches!(action, Action::Undo | Action::Redo)
        {
            let mut ed = ed;
            let done = if action == Action::Undo { ed.undo() } else { ed.redo() };
            if let Some((msg, changed)) = done {
                self.set_status(msg);
                self.front_tab_of(key, &changed);
            }
            return true;
        }
        let Some(mut l) = self.editor(tab) else { return false };
        let msg = match action {
            Action::Undo | Action::Redo => None,
            Action::FitView => {
                l.tab.canvas.request_fit();
                None
            }
            Action::SelectAll => key_msg(&mut l, KeyAction::SelectAll),
            Action::Rotate => key_msg(&mut l, KeyAction::Rotate),
            Action::Rotate45 => key_msg(&mut l, KeyAction::Rotate45),
            Action::Mirror | Action::Flip => key_msg(&mut l, KeyAction::Mirror),
            Action::Delete => match l.delete_hovered_corner() {
                Some(r) => r.err(),
                None => key_msg(&mut l, KeyAction::Delete),
            },
            Action::ConvertToPolygon => l.convert_to_polygon().err(),
            Action::CreateArray => {
                if l.start_array() {
                    let group = self.dock.group_of(Panel::Properties);
                    if !self.dock.is_open(Panel::Properties) {
                        self.array_dock = Some((tab, self.dock.open(group)));
                    }
                    self.dock.show(Panel::Properties);
                    None
                } else {
                    l.message.take()
                }
            }
            Action::Cancel => key_msg(&mut l, KeyAction::Escape),
            Action::ToolSelect => tool_msg(&mut l, Tool::Select),
            Action::ToolPin => tool_msg(&mut l, Tool::Pin),
            Action::ToolLine => tool_msg(&mut l, Tool::Line),
            Action::ToolRect => tool_msg(&mut l, Tool::Rect),
            Action::ToolCircle => tool_msg(&mut l, Tool::Circle),
            Action::ToolArc => tool_msg(&mut l, Tool::Arc),
            Action::ToolPolygon => tool_msg(&mut l, Tool::Polygon),
            Action::Posture => {
                l.tab.placer.flip_arc();
                None
            }
            Action::ToolText => tool_msg(&mut l, Tool::Text),
            Action::ToolMeasure => tool_msg(&mut l, Tool::Measure),
            Action::Cut | Action::Copy | Action::Paste | Action::Duplicate => None,
            Action::New
            | Action::NewWindow
            | Action::Open
            | Action::Save
            | Action::SaveAs
            | Action::Settings
            | Action::ExportGerber
            | Action::ExportSchematicPdf => None,
            Action::SchWire
            | Action::SchBus
            | Action::SchBusEntry
            | Action::SchLabel
            | Action::SchText
            | Action::SchLine
            | Action::SchRect
            | Action::SchCircle
            | Action::SchArc
            | Action::SchPolygon
            | Action::SchPower
            | Action::SchJunction
            | Action::SchNoConnect
            | Action::SchPowerFlag
            | Action::SchProbe
            | Action::NextCorners
            | Action::RoundCorners
            | Action::MoveToSheet => None,
            Action::PcbRoute
            | Action::PcbVia
            | Action::PcbOutline
            | Action::PcbZone
            | Action::PcbKeepout
            | Action::PcbCutout
            | Action::MeasureClearance
            | Action::PcbText
            | Action::PcbLine
            | Action::PcbRect
            | Action::PcbCircle
            | Action::PcbArc
            | Action::PcbPolygon
            | Action::PcbNextLayer
            | Action::NextRouteMode => None,
            Action::PanelProject
            | Action::PanelMessages
            | Action::PanelProperties
            | Action::PanelToolSettings
            | Action::PanelBoardSetup
            | Action::PanelSchematicSetup
            | Action::PanelOverview
            | Action::PanelNets
            | Action::PanelParts
            | Action::SchFindPart
            | Action::PcbFindPart
            | Action::PanelActivity
            | Action::PanelSimulation
            | Action::PanelFiles
            | Action::RunSimulation
            | Action::RunAllSimulations
            | Action::StopSimulation
            | Action::ShowSimNetlist
            | Action::ShowSimPlot
            | Action::ToggleCrosshair => None,
        };
        if let Some(m) = msg {
            self.set_status(m);
        }
        true
    }

    // ------------------------------------------------------------------------------------
    // Panels

    /// The main menu: in the system menu bar on macOS, else a bar atop the window.
    fn main_menu(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, gap: i8) {
        let margin = |top| {
            egui::Frame::NONE.fill(theme::window_bg()).inner_margin(egui::Margin {
                left: 8,
                right: 8,
                top,
                bottom: gap,
            })
        };
        let panel = egui::Panel::top("menu").show_separator_line(false);
        if cfg!(target_os = "macos") {
            #[cfg(target_os = "macos")]
            {
                self.native_menu.sync(self.menus(true));
                // Our own title strip, unless full screen hides the title bar.
                let chrome = title_bar::chrome(frame).unwrap_or(title_bar::Chrome::DEFAULT);
                let fullscreen = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
                if !fullscreen && chrome.height > 0.0 {
                    let edited = self.doc().is_modified();
                    title_bar::set_document_edited(frame, edited);
                    let name = self.project_name();
                    self.title_bar.show(ui, frame, chrome, &name, edited);
                    return;
                }
            }
            let _ = frame;
            panel.frame(margin(0)).exact_size(f32::from(gap)).show(ui, |_| {});
        } else {
            let menus = self.menus(false);
            // Windows: the menus in our own title strip (`win_title_bar.rs`).
            #[cfg(windows)]
            let picked = {
                let (name, edited) = (self.project_name(), self.doc().is_modified());
                self.title_bar.show(ui, frame, &menus, &name, edited, f32::from(gap))
            };
            #[cfg(not(windows))]
            let picked = panel.frame(margin(2)).show(ui, |ui| menu::bar_ui(ui, &menus).0).inner;
            if let Some(cmd) = picked {
                self.run_menu_cmd(ui.ctx(), cmd);
            }
        }
    }

    fn menus(&self, native: bool) -> Vec<Menu> {
        let h = match self.focused_lib_ref() {
            Some(l) => l.lib.doc.editor().history(),
            None => self.doc().editor().history(),
        };
        menu::menus(&MenuState {
            native,
            keymap: &self.keymap,
            library_focus: self.focused_lib_key().is_some_and(|k| k != PROJECT_LIB),
            recent: &self.settings.recent,
            undo: h.undo_label().map(|l| format!("Undo {l}")),
            redo: h.redo_label().map(|l| format!("Redo {l}")),
            side_by_side: self.is_side_by_side(),
            theme: view::style::app_theme(),
            agent_running: self.agent.is_running(),
            agent_error: self.agent.error.clone(),
            agent_url: self.agent.url(),
            agent_port: self.agent.port,
            headless_command: self.headless_command(),
            move_to_sheet: !self.movable_to_sheet().is_empty(),
            sim_running: self.session.sim.session.running().is_some(),
            crosshair: self.settings.crosshair,
        })
    }

    fn run_menu_cmd(&mut self, ctx: &egui::Context, cmd: Cmd) {
        match cmd {
            Cmd::Action(a) => self.run_action(a),
            Cmd::OpenRecent(p) => self.open_project(&p),
            Cmd::ClearRecent => {
                self.settings.recent.clear();
                self.save_settings();
            }
            Cmd::OpenExample(example) => {
                self.ask_open_where(example.label(), move |a, new_window| {
                    if new_window {
                        a.spawn_window(&["--example".into(), example.name().into()]);
                    } else {
                        a.confirm_discard(move |a| a.replace_document(example_document(example)));
                    }
                });
            }
            Cmd::NewLibrary => self.new_library(),
            Cmd::AddLibrary => self.open_library(),
            Cmd::ImportKicad => self.kicad.open_on(Origin::Kicad),
            Cmd::ImportKicadProject => self.import_kicad_project(),
            Cmd::ExportKicadProject => self.export_kicad_project(),
            Cmd::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Layout { side_by_side } => {
                if side_by_side != self.is_side_by_side() {
                    self.set_layout(side_by_side);
                }
            }
            Cmd::Theme(t) => {
                if t != view::style::app_theme() {
                    self.set_theme(ctx, t);
                }
            }
            Cmd::Drc => {
                let n = self.doc_mut().run_drc().violations.len();
                self.set_status(match n {
                    0 => "DRC: no violations".to_string(),
                    n => format!("DRC: {n} violation(s), listed in the board properties"),
                });
            }
            Cmd::ToggleAgent => {
                if self.agent.is_running() {
                    self.agent.stop();
                } else {
                    self.agent.port = self.mcp_port.unwrap_or(self.settings.mcp.port);
                    self.agent.start(ctx);
                }
            }
            Cmd::Copy(text) => ctx.copy_text(text),
            Cmd::ResetPanels => {
                let d = &self.dock;
                let sizes = (d.left_width, d.right_width, d.bottom_height);
                self.dock = Dock::default();
                (self.dock.left_width, self.dock.right_width, self.dock.bottom_height) = sizes;
            }
            Cmd::ShowShortcuts => self.settings_win.show(Some(SettingsPage::Keymap), &mut self.settings),
            Cmd::OpenDocs => ctx.open_url(egui::OpenUrl::new_tab(crate::about::DOCS_URL)),
            Cmd::About => self.about = Some(crate::about::About::default()),
        }
    }

    fn headless_command(&self) -> String {
        let exe = std::env::current_exe().map_or("pcb-designer".into(), |p| p.display().to_string());
        let project = self.doc().path.as_ref().map_or(String::new(), |p| format!(" \"{}\"", p.display()));
        format!("claude mcp add pcb-designer -- \"{exe}\" --mcp-stdio{project}")
    }

    /// The Settings window (saved in the settings file).
    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_win.open {
            return;
        }
        let status = AgentStatus {
            url: self.agent.url(),
            error: self.agent.error.clone(),
            note: self.agent.note.clone(),
            headless_command: self.headless_command(),
        };
        let remembered: Vec<String> = self.tools.keys().cloned().collect();
        let c = self.settings_win.ui(
            ctx,
            &mut self.settings,
            &self.keymap,
            &status,
            &mut KicadUi::of(&mut self.kicad_libs, &mut self.kicad),
            &remembered,
        );
        if let Some(t) = c.theme {
            self.set_theme(ctx, t);
        }
        if c.editor_theme.is_some() {
            // Each editor whose setting changed (one, or all on a reset).
            for e in view::style::Editor::ALL {
                let t = self.settings.editor_themes.get(&e).copied();
                if view::style::editor_theme_setting(e) != t {
                    view::style::set_editor_theme(e, t);
                    self.restyle_editor(e);
                }
            }
        }
        if c.ui_scale {
            ctx.set_zoom_factor(self.settings.ui_scale());
        }
        if c.layer_colors {
            view::style::set_layer_colors(self.settings.layer_colors());
            self.restyle(ctx);
        }
        if c.keymap {
            self.keymap = self.settings.keymap();
        }
        match c.agent {
            Some(AgentCmd::Start) => {
                self.agent.port = self.settings.mcp.port;
                self.agent.start(ctx);
            }
            Some(AgentCmd::Stop) => self.agent.stop(),
            Some(AgentCmd::Restart) => {
                self.agent.stop();
                self.agent.port = self.settings.mcp.port;
                self.agent.start(ctx);
            }
            None => {}
        }
        if c.forget_tools {
            self.set_tools(Default::default());
            self.save_workspace();
        }
        if c.library_tabs {
            self.limit_item_tabs(&[]);
        }
        if c.library_cache {
            self.kicad_libs.set_root(self.settings.kicad_dir());
            #[cfg(not(target_arch = "wasm32"))]
            if self.settings.lcsc_cache().is_some_and(|dir| dir != self.lcsc.cache_dir()) {
                self.lcsc = lcsc_service(&self.settings);
                self.kicad.lcsc.set_service(self.lcsc.clone());
            }
        }
        if c.kicad_folders {
            self.kicad_libs.set_folders(&self.settings.kicad_folders);
        }
        if c.ngspice {
            self.session.sim.forget_ngspice();
        }
        if c.lcsc {
            self.kicad.set_lcsc(!self.settings.no_lcsc);
        }
        if c.save {
            self.save_settings();
        }
    }

    /// The main window's size and position (kept while maximized or fullscreen).
    fn track_window(&mut self, ctx: &egui::Context) {
        let info = ctx.input(|i| i.viewport().clone());
        let (Some(outer), Some(inner)) = (info.outer_rect, info.inner_rect) else { return };
        let maximized = info.maximized.unwrap_or(false);
        let fullscreen = info.fullscreen.unwrap_or(false);
        let mut state = self.window_state.unwrap_or(crate::settings::WindowState {
            pos: None,
            size: [inner.width(), inner.height()],
            maximized: false,
            fullscreen: false,
        });
        if !maximized && !fullscreen {
            state.pos = Some([outer.min.x, outer.min.y]);
            state.size = [inner.width(), inner.height()];
        }
        state.maximized = maximized;
        state.fullscreen = fullscreen;
        self.window_state = Some(state);
    }

    /// Takes `tools` as the remembered tool settings: the tools' settings become them, or
    /// the defaults for a family missing (the routing layer, rotations and names stay).
    fn set_tools(&mut self, tools: std::collections::BTreeMap<String, serde_json::Value>) {
        use view::tool_memory::recall;
        self.tools = tools;
        self.sch.settings = recall(self.tools.get("schematic"));
        self.pcb.settings = PcbSettings {
            layer: self.pcb.settings.layer,
            layer_focus: self.pcb.settings.layer_focus,
            ..recall(self.tools.get("board"))
        };
        let tools = &self.tools.clone();
        for t in self.all_tabs_mut() {
            t.forget_tools();
            t.recall(tools);
        }
        self.tools_changed = None;
    }

    /// Remember the tools' style choices (saved a second after the last change), and hand
    /// a library editor's changes to the other library editors.
    fn sync_tool_memory(&mut self) {
        use view::tool_memory::remember;
        // (family, value, default)
        let mut current = vec![
            ("schematic", remember(&self.sch.settings), remember(&SchSettings::default())),
            ("board", remember(&self.pcb.settings), remember(&PcbSettings::default())),
        ];
        if let Some(ed) = self.focused_tab() {
            let defaults = ItemTab::default_remembered();
            current.extend(ed.remembered().into_iter().zip(defaults).map(|((k, v), (_, d))| (k, v, d)));
        }
        let tools = &mut self.tools;
        let mut changed = false;
        for (key, v, default) in current {
            let unchanged = match tools.get(key) {
                Some(old) => *old == v,
                None => v == default,
            };
            if !unchanged {
                tools.insert(key.to_string(), v);
                changed = true;
            }
        }
        // Editors opened since, and the others after a change, take the remembered ones.
        let tools = &self.tools.clone();
        let tabs = self.all_tabs_mut();
        for t in tabs {
            t.recall(tools);
        }
        if changed {
            self.tools_changed = Some(Instant::now());
        }
        if self.tools_changed.is_some_and(|t| t.elapsed() > Duration::from_secs(1)) {
            self.tools_changed = None;
            self.save_workspace();
        }
    }

    /// While a shortcut is being recorded, the next key press (with modifiers) becomes it.
    /// Returns true if input was consumed.
    fn record_shortcut(&mut self, ctx: &egui::Context) -> bool {
        let Some(action) = self.settings_win.recording else { return false };
        let pressed = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                _ => None,
            })
        });
        let Some((key, m)) = pressed else { return true };
        self.settings_win.recording = None;
        if key == egui::Key::Escape {
            return true;
        }
        let shortcut = Shortcut { command: m.command, shift: m.shift, alt: m.alt, key };
        let mut keys = self.keymap.shortcuts(action).to_vec();
        if !keys.contains(&shortcut) {
            keys.push(shortcut);
            self.keymap.set(action, keys);
            self.settings.set_keymap(&self.keymap);
            self.save_settings();
        }
        true
    }

    // ------------------------------------------------------------------------------------
    // Project panel

    /// The Project panel's tree, built from the project and the loaded libraries.
    fn tree_nodes(&self) -> Vec<TreeNode> {
        use project_panel::Info;
        let p = self.doc().project();
        let refs: Vec<&Library> = self.libs().map(|l| l.lib.library()).collect();
        let statuses = part_statuses(p, &refs);
        let changed = statuses.iter().filter(|s| s.state == PartState::LibraryChanged).count();

        let project_info = Info {
            strong: true,
            detail: self.doc().path.as_deref().map_or("not saved".into(), project_panel::short_path),
            path: self.doc().path.clone(),
            ..Info::icon(Icon::Project)
        };
        let used = |part: Id| p.schematic.components.iter().any(|c| c.part == part);
        let unused = p.library.parts.iter().filter(|part| !used(part.id)).count();
        let lib_info = Info {
            detail: project_panel::count(p.library.parts.len(), "part"),
            count: changed,
            unused,
            editable: true,
            tip: "The parts this design uses (copies, edited here for this project only)".into(),
            ..Info::icon(Icon::Library)
        };
        let project_lib = TreeNode::new(NodeId::Library(Owner::Project), "Project Library", lib_info).with_children(
            project_panel::library_children(Owner::Project, &p.library, true, |id| {
                let s = statuses.iter().find(|s| s.part == id)?;
                let (text, warn) = match s.state {
                    PartState::UpToDate => ("", false),
                    PartState::LibraryChanged => ("library changed", true),
                    PartState::ModifiedLocally => ("modified", false),
                    PartState::BothChanged => ("modified · library changed", true),
                    PartState::LibraryMissing => ("library not loaded", false),
                    PartState::RemovedFromLibrary => ("removed from library", true),
                    PartState::Local => ("local", false),
                };
                let mut text = text.to_string();
                if !used(id) {
                    text = if text.is_empty() { "unused".into() } else { format!("unused · {text}") };
                }
                let tip = s.library_name.as_deref().map_or(String::new(), |n| format!("From {n}"));
                let update = matches!(s.state, PartState::LibraryChanged | PartState::BothChanged);
                Some(project_panel::PartDetail { text, warn, update, dim: !used(id), tip })
            }),
        );
        let schematic = p.schematic.root_sheet().map(|root| sheet_node(p, root));
        let project = TreeNode::new(NodeId::Project, p.name.clone(), project_info).with_children(
            vec![
                schematic,
                Some(TreeNode::new(NodeId::Board, "PCB", Info::icon(Icon::Board))),
                Some(project_panel::simulation_node(&p.schematic.simulation, |a| {
                    crate::sim_ui::tree_detail(&self.session.sim, a)
                })),
                Some(project_lib),
                Some(self.outputs.node(self.outputs_outdated)),
            ]
            .into_iter()
            .flatten()
            .collect(),
        );

        let listed = &p.libraries;
        let library = |l: LibraryRef, label: String| {
            let path = l.lib.path.clone();
            let is_listed = path.as_deref().is_some_and(|p| listed.contains(&project_libs::absolute(p)));
            let mut detail = match &path {
                None if l.is_builtin() => "read-only".to_string(),
                None => "not saved".to_string(),
                Some(p) if is_listed => p.parent().map_or(String::new(), project_panel::short_path),
                Some(_) => "not in the project".to_string(),
            };
            if l.lib.is_modified() {
                detail = format!("modified · {detail}");
            }
            let info = Info {
                detail,
                warn: l.lib.is_modified(),
                editable: !l.is_builtin(),
                flag: is_listed,
                path,
                ..Info::icon(Icon::Library)
            };
            TreeNode::new(NodeId::Library(Owner::Lib(l.key)), label, info).with_children(
                project_panel::library_children(Owner::Lib(l.key), l.lib.library(), !l.is_builtin(), |_| None),
            )
        };
        let builtin = self.libs().find(|l| l.is_builtin()).map(|l| library(l, "Built-in Library".into()));

        // External libraries in the project's order, then unsaved / unlisted ones.
        let mut external: Vec<TreeNode> = Vec::new();
        for path in listed {
            let loaded =
                self.libs().find(|l| l.lib.path.as_deref().is_some_and(|p| project_libs::absolute(p) == *path));
            if let Some(l) = loaded {
                external.push(library(l, l.lib.name().to_string()));
            } else if let Some(m) = self.session.libraries.missing.iter().find(|m| m.path == *path) {
                let name = m.path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                let info = Info {
                    detail: "missing".into(),
                    warn: true,
                    dim: true,
                    tip: format!("{}\n{}", m.path.display(), m.error),
                    path: Some(m.path.clone()),
                    ..Info::icon(Icon::Missing)
                };
                external.push(TreeNode::new(NodeId::Missing(project_panel::path_hash(&m.path)), name, info));
            }
        }
        for l in self.libs() {
            let is_listed = l.lib.path.as_deref().is_some_and(|p| listed.contains(&project_libs::absolute(p)));
            if !l.is_builtin() && !is_listed {
                external.push(library(l, l.lib.name().to_string()));
            }
        }
        let external_info = Info {
            detail: if external.is_empty() { String::new() } else { external.len().to_string() },
            ..Info::icon(Icon::Folder)
        };
        let external =
            TreeNode::new(NodeId::ExternalLibraries, "External Libraries", external_info).with_children(external);
        std::iter::once(project).chain(builtin).chain(std::iter::once(external)).collect()
    }

    /// The tree node of the focused tab (the item open in a library tab).
    fn focus_node(&self) -> Option<NodeId> {
        if let Focus::Simulation(a) = self.focus {
            return Some(NodeId::Analysis(a));
        }
        match self.focused_lib_ref().zip(self.focused_tab()) {
            Some((l, t)) => {
                let owner = if l.is_project() { Owner::Project } else { Owner::Lib(l.key) };
                Some(NodeId::Item(owner, t.open.object_id()))
            }
            None if !self.is_open(self.active) => None,
            None => Some(match self.active {
                ViewId::Sheet(s) => NodeId::Sheet(s),
                ViewId::Board => NodeId::Board,
            }),
        }
    }

    fn project_panel_ui(&mut self, ui: &mut egui::Ui, roots: &[TreeNode]) {
        self.project_tree.expand_defaults(self.doc().root().sheet());
        self.project_tree.follow(roots, self.focus_node());
        if let Some(act) = self.project_tree.ui(ui, roots) {
            self.tree_act(act);
        }
    }

    /// Carry out something asked for in the Project panel.
    /// What the Files panel asked for.
    #[cfg(target_arch = "wasm32")]
    fn files_act(&mut self, act: crate::files_panel::Act) {
        use crate::files_panel::Act;
        let name = |p: &std::path::Path| p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        match act {
            Act::OpenProject(dir) => self.confirm_discard(move |a| a.open_path(&dir)),
            Act::ImportKicad(file) => self.confirm_discard(move |a| a.import_kicad_file(&file)),
            Act::NewFolder(dir) => {
                let text = crate::file_browser::unused(&dir.join("New folder"))
                    .file_name()
                    .map_or("New folder".into(), |n| n.to_string_lossy().into_owned());
                self.rename = Some(Rename { what: Naming::NewFolder(dir), text, focused: false });
            }
            Act::Rename(path) => {
                let text = name(&path);
                self.rename = Some(Rename { what: Naming::RenamePath(path), text, focused: false });
            }
            Act::Delete(path) => {
                let folder = model::fs::is_dir(&path);
                let open = self.doc().path.as_deref().is_some_and(|p| p.starts_with(&path));
                let mut question = if folder {
                    format!("Delete the folder \"{}\" and everything in it?", name(&path))
                } else {
                    format!("Delete \"{}\"?", name(&path))
                };
                if open {
                    question.push_str(" The open project is in it: it stays open, and saving writes it again.");
                }
                self.ask_confirm("Delete", question, "Delete", move |a| {
                    let removed = if folder { model::fs::remove_dir_all(&path) } else { model::fs::remove_file(&path) };
                    if let Err(e) = removed {
                        a.set_status(format!("Delete failed: {e}"));
                    }
                });
            }
            Act::Upload(dir, folder) => self.files.upload(dir, folder),
            Act::Download(path) => self.files.download(&path),
        }
    }

    fn tree_act(&mut self, act: project_panel::Act) {
        use project_panel::Act;
        match act {
            Act::ShowView(view) => self.show_view(view),
            Act::NewSheet(parent) => {
                let parent = parent.or(self.sheet_view().sheet());
                if let Some(parent) = parent {
                    let text = self.new_sheet_name(parent);
                    self.rename = Some(Rename { what: Naming::NewSheet(parent), text, focused: false });
                }
            }
            Act::RenameProject => {
                let text = self.doc().project().name.clone();
                self.rename = Some(Rename { what: Naming::Project, text, focused: false });
            }
            Act::RenameSheet(sheet) => {
                if let Some(sh) = self.doc().project().schematic.sheets.get(sheet) {
                    self.rename = Some(Rename { what: Naming::Sheet(sheet), text: sh.name.clone(), focused: false });
                }
            }
            Act::MoveSheet { sheet, to } => {
                let group = view::interaction::new_group();
                match self.move_to_sheet_cmd(vec![ObjectId::Sheet(sheet)], to, group) {
                    Ok(renamed) => {
                        self.doc_mut().close_group();
                        let sch = &self.doc().project().schematic;
                        let msg = format!("Moved to {}{}", sch.display_path(sheet), renamed_note(renamed));
                        self.set_status(msg);
                    }
                    Err(e) => self.set_status(e),
                }
            }
            Act::DeleteSheet(sheet) => {
                self.confirm_sheet_delete(&[ObjectId::Sheet(sheet)], move |a| {
                    if let Err(e) = a.doc_mut().execute(Command::Delete { ids: vec![ObjectId::Sheet(sheet)] }) {
                        a.set_status(e.to_string());
                    }
                });
            }
            Act::SaveProject => {
                self.save(false, None);
            }
            Act::ExportGerber => self.export_gerber(),
            Act::AddAnalysis(kind) => {
                self.commit_text_edit();
                let mut setup = self.doc().project().schematic.simulation.clone();
                let added = self.sim.add(&mut setup, self.session.project.doc.project(), kind);
                match added {
                    Ok(id) => match self.doc_mut().set_simulation(setup) {
                        Ok(_) => {
                            self.select_analysis(id);
                            self.dock.show(Panel::Simulation);
                        }
                        Err(e) => self.set_status(e.to_string()),
                    },
                    Err(e) => self.set_status(e),
                }
            }
            Act::PreviewAnalysis(id) => {
                self.sim.current = Some(id);
                self.open_analysis(id, true, false);
            }
            Act::OpenAnalysis(id) => {
                self.sim.current = Some(id);
                self.open_analysis(id, false, true);
            }
            Act::RunAnalysis(id) => {
                self.sim.current = Some(id);
                self.run_simulation(Some(id));
            }
            Act::RunAllSimulations => self.run_all_simulations(),
            Act::RenameAnalysis(id) => {
                let setup = &self.doc().project().schematic.simulation;
                if let Some(a) = setup.analyses.iter().find(|a| a.id == id) {
                    self.rename = Some(Rename { what: Naming::Analysis(id), text: a.name.clone(), focused: false });
                }
            }
            Act::DuplicateAnalysis(id) => {
                let mut setup = self.doc().project().schematic.simulation.clone();
                let Some(copy) = crate::sim_ui::duplicate(&mut setup, id) else { return };
                match self.doc_mut().set_simulation(setup) {
                    Ok(_) => self.select_analysis(copy),
                    Err(e) => self.set_status(e.to_string()),
                }
            }
            Act::DeleteAnalysis(id) => {
                let mut setup = self.doc().project().schematic.simulation.clone();
                setup.analyses.retain(|a| a.id != id);
                if let Err(e) = self.doc_mut().set_simulation(setup) {
                    self.set_status(e.to_string());
                }
                self.close_deleted_analyses();
            }
            Act::ExportSchematicPdf => self.export_schematic_pdf(),
            Act::OpenGerber(file) => self.open_gerber(file),
            Act::DeleteOutputs => self.delete_outputs(),
            Act::SaveProjectAs => {
                self.save(true, None);
            }
            Act::OpenFile(path) => {
                if let Err(e) = project_panel::open_file(&path) {
                    self.set_status(format!("Could not open {}: {e}", path.display()));
                }
            }
            Act::Reveal(path) => {
                if let Err(e) = project_panel::reveal(&path) {
                    self.set_status(format!("Could not show {}: {e}", path.display()));
                }
            }
            Act::NewLibrary => self.new_library(),
            Act::AddLibrary => self.open_library(),
            Act::ImportKicad => self.kicad.open_on(Origin::Kicad),
            Act::OpenItem(key, open) => _ = self.open_item(key, open, false, true),
            Act::PreviewItem(key, open) => _ = self.open_item(key, open, true, false),
            Act::SaveLibrary(key) => {
                self.save_library(key, false, None);
            }
            Act::SaveLibraryAs(key) => {
                self.save_library(key, true, None);
            }
            Act::ExportKicadLibrary(key) => self.export_kicad_library(key),
            Act::CloseLibrary(key) => self.close_library(key),
            Act::RemoveLibrary(key) => self.remove_library(key),
            Act::Locate(path) => self.locate_missing_library(path),
            Act::Forget(path) => self.remove_missing_library(path),
            Act::NewItem(key, group) => {
                let Some(l) = self.lib(key) else { return };
                let created = match group {
                    Group::Parts => l.lib.new_part("New part", None, None).map(Open::Part),
                    Group::Symbols => l.lib.new_symbol("New symbol").map(|s| Open::Item(Item::Symbol(s))),
                    Group::Footprints => l.lib.new_footprint("New footprint").map(|f| Open::Item(Item::Footprint(f))),
                };
                self.show_created(key, created);
            }
            Act::PartFrom(key, item) => {
                let Some(l) = self.lib(key) else { return };
                let lib = l.lib.library();
                let (symbol, footprint, name) = match item {
                    ObjectId::LibSymbol(s) => (Some(s), None, lib.symbols.get(s).map(|s| s.name.clone())),
                    ObjectId::LibFootprint(f) => (None, Some(f), lib.footprints.get(f).map(|f| f.name.clone())),
                    _ => return,
                };
                let created = l.lib.new_part(&name.unwrap_or("New part".into()), symbol, footprint).map(Open::Part);
                self.show_created(key, created);
            }
            Act::Duplicate(key, item) => {
                let Some(l) = self.lib(key) else { return };
                let created = l.lib.duplicate(item).map(project_panel::open_of);
                self.show_created(key, created);
            }
            Act::Rename(key, item) => {
                let lib = self.lib(key).map(|l| l.lib.library());
                let name = lib.and_then(|lib| match item {
                    ObjectId::LibPart(p) => lib.parts.get(p).map(|p| p.name.clone()),
                    ObjectId::LibSymbol(s) => lib.symbols.get(s).map(|s| s.name.clone()),
                    ObjectId::LibFootprint(f) => lib.footprints.get(f).map(|f| f.name.clone()),
                    _ => None,
                });
                if let Some(name) = name {
                    self.rename = Some(Rename { what: Naming::Item(key, item), text: name, focused: false });
                }
            }
            Act::RenameCategory(key, group, name) => {
                let text = name.clone();
                self.rename = Some(Rename { what: Naming::Category(key, group, name), text, focused: false });
            }
            Act::Delete(key, item) => {
                let Some(l) = self.lib(key) else { return };
                if let Err(e) = l.lib.delete(item) {
                    self.set_status(e);
                }
            }
            Act::DragPart(owner, part) => self.start_part_drag(owner, part),
            Act::Place(Owner::Project, part) => self.place_part(None, part),
            Act::Place(Owner::Lib(key), part) => self.place_part(Some(key), part),
            Act::CopyToProject(key, part) => {
                let Some(l) = self.loaded_ref(key) else { return };
                let issues = l.lib.library().validate();
                if let Some(first) = issues.first() {
                    return self.set_status(format!("Library has problems: {first}"));
                }
                let command = Command::import_parts(l.lib.library(), &[part]);
                match command.and_then(|c| self.doc_mut().execute(c)) {
                    Ok(_) => self.set_status("Copied to the Project Library"),
                    Err(e) => self.set_status(format!("Copy failed: {e}")),
                }
            }
            Act::Update(part) => {
                let refs: Vec<&Library> = self.libs().map(|l| l.lib.library()).collect();
                let statuses = part_statuses(self.doc().project(), &refs);
                // All: the parts only the library changed. One part: also one edited here,
                // after asking.
                let wanted = |s: &editor_core::query::PartStatus| match part {
                    None => s.state == PartState::LibraryChanged,
                    Some(p) => s.part == p && matches!(s.state, PartState::LibraryChanged | PartState::BothChanged),
                };
                let chosen: Vec<_> = statuses.into_iter().filter(wanted).collect();
                let parts: Vec<(usize, Id)> = chosen.iter().filter_map(|s| Some((s.library?, s.part))).collect();
                if chosen.iter().any(|s| s.state == PartState::BothChanged) {
                    let question = format!(
                        "\"{}\" was also changed in this project. Updating replaces those changes with the library's version.",
                        chosen[0].name
                    );
                    self.ask_confirm("Update from library", question, "Update", move |a| a.update_parts(&parts));
                } else {
                    self.update_parts(&parts);
                }
            }
            Act::RemoveUnused => {
                let ids = editor_core::query::unused_library_objects(self.doc().project());
                let n = ids.iter().filter(|id| matches!(id, ObjectId::LibPart(_))).count();
                match self.doc_mut().execute(Command::Delete { ids }) {
                    Ok(_) => self.set_status(format!(
                        "Removed {} from the Project Library",
                        project_panel::count(n, "unused part")
                    )),
                    Err(e) => self.set_status(e.to_string()),
                }
            }
        }
    }

    /// Show a newly created library item in a tab of its own.
    fn show_created(&mut self, key: u64, created: Result<Open, String>) {
        match created {
            Ok(open) => _ = self.open_item(key, open, false, true),
            Err(e) => self.set_status(e),
        }
    }

    /// The rename dialog (from the Project panel).
    /// "Sheet", "Sheet 2", …: the first name not taken below `parent`.
    fn new_sheet_name(&self, parent: Id) -> String {
        let s = &self.doc().project().schematic;
        (1..)
            .map(|i| if i == 1 { "Sheet".to_string() } else { format!("Sheet {i}") })
            .find(|n| s.sheet_name_issue(Some(parent), n, None).is_none())
            .unwrap_or_default()
    }

    fn rename_ui(&mut self, ctx: &egui::Context) {
        let Some(r) = &mut self.rename else { return };
        let (title, button) = match r.what {
            Naming::NewSheet(_) => ("New sheet", "Place"),
            Naming::Sheet(_) => ("Rename sheet", "Rename"),
            Naming::Project => ("Rename project", "Rename"),
            Naming::Item(..) => ("Rename", "Rename"),
            Naming::Category(..) => ("Rename category", "Rename"),
            Naming::Analysis(_) => ("Rename simulation", "Rename"),
            #[cfg(target_arch = "wasm32")]
            Naming::NewFolder(_) => ("New folder", "Create"),
            #[cfg(target_arch = "wasm32")]
            Naming::RenamePath(_) => ("Rename", "Rename"),
        };
        // Sheet names are checked as they are typed.
        let schematic = &self.session.project.doc.project().schematic;
        let issue = match r.what {
            Naming::NewSheet(parent) => schematic.sheet_name_issue(Some(parent), &r.text, None),
            Naming::Sheet(s) => {
                schematic.sheet_name_issue(schematic.sheets.get(s).and_then(|s| s.parent), &r.text, Some(s))
            }
            Naming::Analysis(id) => {
                let taken = schematic
                    .simulation
                    .analyses
                    .iter()
                    .any(|a| a.id != id && a.name.trim().eq_ignore_ascii_case(r.text.trim()));
                if r.text.trim().is_empty() {
                    Some("A simulation needs a name".to_string())
                } else if taken {
                    Some("Another simulation has this name".to_string())
                } else {
                    None
                }
            }
            Naming::Project if r.text.trim().is_empty() => Some("A project needs a name".to_string()),
            Naming::Item(..) | Naming::Category(..) | Naming::Project => None,
            #[cfg(target_arch = "wasm32")]
            Naming::NewFolder(ref dir) => crate::files_panel::name_issue(dir, &r.text, None),
            #[cfg(target_arch = "wasm32")]
            Naming::RenamePath(ref path) => {
                let open = self.session.project.doc.path.as_deref().is_some_and(|p| p.starts_with(path));
                if open {
                    Some("The open project is in it: Save As puts it elsewhere".into())
                } else {
                    let dir = path.parent().unwrap_or(path);
                    crate::files_panel::name_issue(dir, &r.text, Some(path))
                }
            }
        };
        let mut done = None;
        let modal = theme::dialog(ctx, egui::Id::unique("rename_item"), title, 320.0, |ui| {
            let id = egui::Id::unique("rename_text");
            let edit = ui.add(egui::TextEdit::singleline(&mut r.text).id(id).desired_width(f32::INFINITY));
            if !r.focused {
                edit.request_focus();
                r.focused = true;
                // A file's or folder's name is selected: typing replaces it.
                #[cfg(target_arch = "wasm32")]
                if matches!(r.what, Naming::NewFolder(_) | Naming::RenamePath(_))
                    && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id)
                {
                    let all = egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(r.text.chars().count()),
                    );
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), id);
                }
            }
            if let Some(issue) = &issue {
                ui.add_space(4.0);
                ui.label(RichText::new(issue).color(theme::warn()).small());
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && issue.is_none() {
                done = Some(true);
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(issue.is_none(), egui::Button::new(button)).clicked() {
                    done = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
        if modal.should_close() && done.is_none() {
            done = Some(false);
        }
        let Some(ok) = done else { return };
        let Rename { what, text, .. } = self.rename.take().unwrap();
        if !ok {
            return;
        }
        match what {
            Naming::Item(key, item) => {
                let Some(l) = self.lib(key) else { return };
                if let Err(e) = l.lib.rename(item, &text) {
                    self.set_status(e);
                }
            }
            Naming::Category(key, group, from) => {
                let Some(l) = self.lib(key) else { return };
                let kind = match group {
                    project_panel::Group::Parts => model::ObjectKind::LibPart,
                    project_panel::Group::Symbols => model::ObjectKind::LibSymbol,
                    project_panel::Group::Footprints => model::ObjectKind::LibFootprint,
                };
                if let Err(e) = l.lib.rename_category(kind, &from, &text) {
                    self.set_status(e);
                }
            }
            Naming::Sheet(sheet) => {
                let Some(mut sh) = self.doc().project().schematic.sheets.get(sheet).cloned() else { return };
                sh.name = text;
                let objects = vec![Object::Sheet(sh)];
                if let Err(e) = self.doc_mut().execute(Command::Update { objects }) {
                    self.set_status(e.to_string());
                }
            }
            Naming::Project => {
                if let Err(e) = self.doc_mut().execute(Command::SetProjectName { name: text }) {
                    self.set_status(e.to_string());
                }
            }
            Naming::Analysis(id) => {
                let mut setup = self.doc().project().schematic.simulation.clone();
                let Some(a) = setup.analyses.iter_mut().find(|a| a.id == id) else { return };
                a.name = text.trim().to_string();
                if let Err(e) = self.doc_mut().set_simulation(setup) {
                    self.set_status(e.to_string());
                }
            }
            Naming::NewSheet(parent) => {
                // The symbol follows the cursor on the parent sheet; a click adds the sheet.
                self.show_view(ViewId::Sheet(parent));
                self.set_sch_tool(SchTool::Select);
                self.sch.place_sheet(text);
            }
            #[cfg(target_arch = "wasm32")]
            Naming::NewFolder(dir) => {
                let path = dir.join(text.trim());
                match model::fs::create_dir_all(&path) {
                    Ok(()) => self.files.reveal(&path),
                    Err(e) => self.set_status(format!("New folder failed: {e}")),
                }
            }
            #[cfg(target_arch = "wasm32")]
            Naming::RenamePath(from) => {
                let to = from.parent().unwrap_or(&from).join(text.trim());
                match model::fs::rename(&from, &to) {
                    Ok(()) => self.files.reveal(&to),
                    Err(e) => self.set_status(format!("Rename failed: {e}")),
                }
            }
        }
    }

    /// A window edge's bar of panel buttons: its top and bottom groups; the left one
    /// also holds the bottom area's group at its foot. Buttons drag to other places.
    fn dock_bar(&mut self, ui: &mut egui::Ui, side: Side) {
        let frame = egui::Frame::NONE.fill(theme::window_bg()).inner_margin(egui::Margin::symmetric(0, 2));
        let panel = match side {
            Side::Left => egui::Panel::left("dock_bar_left"),
            _ => egui::Panel::right("dock_bar_right"),
        };
        let mut clicked = None;
        let mut zones = Vec::new();
        let dragging = self.dock_drag;
        panel.exact_size(DOCK_BAR).resizable(false).show_separator_line(false).frame(frame).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let mut group_ui = |ui: &mut egui::Ui, group: DockGroup, zones: &mut Vec<DropZone>| {
                    let mut buttons = Vec::new();
                    for &panel in self.dock.panels(group) {
                        let badge = match panel {
                            Panel::Messages if !self.dock.is_open(panel) => Some(Badge::Problems {
                                new: self.unseen.new,
                                total: self.unseen.total,
                                errors: self.unseen.errors,
                            }),
                            Panel::Activity => self.agent.url().map(Badge::Live),
                            _ => None,
                        };
                        let open = self.dock.is_open(panel);
                        let r = dock_button(ui, panel, open, badge, &self.keymap, dragging == Some(panel));
                        if r.clicked() {
                            clicked = Some(panel);
                        }
                        if r.drag_started() {
                            self.dock_drag = Some(panel);
                        }
                        buttons.push(r.rect);
                    }
                    // An empty group is still a place to drop on while dragging.
                    let rect = match (buttons.first(), buttons.last()) {
                        (Some(a), Some(b)) => a.union(*b),
                        _ => {
                            let h = if dragging.is_some() { DOCK_BUTTON } else { 4.0 };
                            ui.allocate_exact_size(egui::vec2(DOCK_BUTTON, h), egui::Sense::hover()).0
                        }
                    };
                    zones.push(DropZone { group, rect, buttons });
                };
                let divider = |ui: &mut egui::Ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 9.0), egui::Sense::hover());
                    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, theme::border()));
                };
                let [top, bottom] = match side {
                    Side::Left => [DockGroup::LeftTop, DockGroup::LeftBottom],
                    _ => [DockGroup::RightTop, DockGroup::RightBottom],
                };
                group_ui(ui, top, &mut zones);
                divider(ui);
                group_ui(ui, bottom, &mut zones);
                if side == Side::Left {
                    // The bottom area's panels sit at the bar's foot.
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                        let start = ui.cursor().bottom();
                        let n = self.dock.panels(DockGroup::Bottom).len().max(1) as f32;
                        let height = n * DOCK_BUTTON + (n - 1.0) * 4.0;
                        let (r, _) = ui.allocate_exact_size(egui::vec2(DOCK_BUTTON, height), egui::Sense::hover());
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(egui::Rect::from_min_max(egui::pos2(r.left(), start - height), r.max))
                                .layout(egui::Layout::top_down(egui::Align::Center)),
                        );
                        child.spacing_mut().item_spacing.y = 4.0;
                        group_ui(&mut child, DockGroup::Bottom, &mut zones);
                        divider(ui);
                    });
                }
            });
        });
        self.drop_zones.extend(zones);
        if let Some(p) = clicked {
            self.dock.toggle(p);
        }
    }

    /// While a panel button is dragged: the button under the pointer and where it would go;
    /// on release, move it there. Call after both bars are drawn.
    fn dock_drag_ui(&mut self, ctx: &egui::Context) {
        let zones = std::mem::take(&mut self.drop_zones);
        let Some(panel) = self.dock_drag else { return };
        let (pos, down) = ctx.input(|i| (i.pointer.interact_pos(), i.pointer.primary_down()));
        let Some(pos) = pos else { return };
        let target = crate::dock::drop_target(&zones, pos);
        if !down {
            self.dock_drag = None;
            if let Some((group, index)) = target {
                self.dock.move_panel(panel, group, index);
            }
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dock_drag")));
        if let Some((group, index)) = target
            && let Some(z) = zones.iter().find(|z| z.group == group)
        {
            let y = match (z.buttons.get(index), z.buttons.last()) {
                (Some(b), _) => b.top() - 2.0,
                (None, Some(b)) => b.bottom() + 2.0,
                (None, None) => z.rect.center().y,
            };
            painter.hline(z.rect.x_range().expand(2.0), y, egui::Stroke::new(2.0, theme::accent()));
        }
        let rect = egui::Rect::from_center_size(pos, egui::vec2(DOCK_BUTTON, DOCK_BUTTON));
        painter.rect_filled(rect, 6.0, theme::accent().gamma_multiply(0.35));
        icons::paint(&painter, rect.shrink(DOCK_ICON_INSET), panel.icon(), theme::accent());
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    /// The panels shown on `side` (two stack with a draggable split), each with a title bar
    /// to hide it.
    fn dock_panel(&mut self, ui: &mut egui::Ui, side: Side) {
        let shown = self.dock.shown(side);
        if shown.is_empty() {
            return;
        }
        let gap = theme::GAP;
        let container = match side {
            Side::Left => egui::Panel::left("dock_left"),
            Side::Right => egui::Panel::right("dock_right"),
            Side::Bottom => egui::Panel::bottom("dock_bottom"),
        };
        let margin = match side {
            Side::Bottom => egui::Margin { left: gap, right: gap, top: gap, bottom: 0 },
            _ => egui::Margin::default(),
        };
        let mut hide = None;
        let mut split = None;
        let r = container
            .frame(egui::Frame::NONE.outer_margin(margin))
            .show_separator_line(false)
            .resizable(true)
            .default_size(self.dock.size(side))
            .size_range(if side == Side::Bottom { 80.0..=800.0 } else { 160.0..=700.0 })
            .show(ui, |ui| {
                // The panel's size is the user's: overflowing content is clipped.
                crate::dock::fixed_size(ui, |ui| {
                    let all = ui.available_rect_before_wrap();
                    let rects = match shown.len() {
                        1 => vec![all],
                        _ => {
                            let g = f32::from(gap);
                            let top_h = ((all.height() - g) * self.dock.split(side)).round();
                            let top = egui::Rect::from_min_size(all.min, egui::vec2(all.width(), top_h));
                            let handle = egui::Rect::from_min_max(
                                egui::pos2(all.left(), top.bottom()),
                                egui::pos2(all.right(), top.bottom() + g),
                            );
                            let bottom = egui::Rect::from_min_max(egui::pos2(all.left(), handle.bottom()), all.max);
                            let id = ui.make_persistent_id(("dock_split", side as u8));
                            let r = ui.interact(handle, id, egui::Sense::drag());
                            if r.hovered() || r.dragged() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                            }
                            if r.dragged()
                                && let Some(p) = r.interact_pointer_pos()
                            {
                                split = Some((p.y - all.top()) / (all.height() - g).max(1.0));
                            }
                            vec![top, bottom]
                        }
                    };
                    for ((group, panel), rect) in shown.iter().copied().zip(rects) {
                        ui.painter().rect_filled(rect, theme::RADIUS, theme::panel());
                        // The title row's shade, sized once the row is laid out.
                        let header = ui.painter().add(egui::Shape::Noop);
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect.shrink(8.0))
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        child.set_clip_rect(rect.shrink(4.0));
                        let (hidden, title_bottom) = self.panel_frame_ui(&mut child, group, panel);
                        if hidden {
                            hide = Some(group);
                        }
                        // As tall as the tab bars, or more with the Messages tabs below the title.
                        let bottom = (title_bottom + 5.0).max(rect.top() + theme::TITLE_ROW_HEIGHT);
                        let band = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), bottom));
                        let r = theme::RADIUS;
                        let corners = egui::CornerRadius { nw: r, ne: r, sw: 0, se: 0 };
                        ui.painter().set(header, egui::Shape::rect_filled(band, corners, theme::panel_header()));
                    }
                    ui.advance_cursor_after_rect(all);
                })
            });
        if let Some(g) = hide {
            self.dock.hide(g);
        }
        if let Some(s) = split {
            self.dock.set_split(side, s);
        }
        let rect = r.response.rect;
        let size = if side == Side::Bottom { rect.height() } else { rect.width() };
        self.dock.set_size(side, size);
    }

    /// A panel's title bar and contents. Returns whether its hide button was clicked and
    /// the bottom of the title row.
    fn panel_frame_ui(&mut self, ui: &mut egui::Ui, group: DockGroup, panel: Panel) -> (bool, f32) {
        let mut hide = false;
        let mut header_act = None;
        #[cfg(target_arch = "wasm32")]
        let mut files_act = None;
        let mut toggle_agent = false;
        // The Messages tabs sit in the title bar, or below it in a narrow panel.
        let message_tabs = (panel == Panel::Messages)
            .then(|| {
                messages::status(
                    &self.session.project.doc,
                    &mut library::editors(&mut self.session.libraries, &mut self.lib_tabs),
                    self.session.sim.session.attempt(),
                )
            })
            .map(|status| (status, ui.available_width() >= messages::TABS_WIDTH + 120.0));
        let title = ui.horizontal(|ui| {
            theme::bold_label(ui, panel.title(), theme::TITLE_SIZE, ui.visuals().strong_text_color());
            if let Some((status, true)) = &message_tabs {
                ui.add_space(8.0);
                messages::tabs_ui(ui, &mut self.message_tab, status);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (rect, r) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                if r.hovered() {
                    ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                icons::paint(ui.painter(), rect.shrink(4.0), Icon::Minus, theme::text_dim());
                hide = r.on_hover_text("Hide").clicked();
                #[cfg(target_arch = "wasm32")]
                if panel == Panel::Files {
                    ui.add_space(6.0);
                    files_act = self.files.header_ui(ui);
                }
                if panel == Panel::Project {
                    ui.add_space(6.0);
                    let roots = self.tree_nodes();
                    header_act = self.project_tree.header_ui(ui, &roots);
                }
                if panel == Panel::Activity {
                    // After a gap behind the title, up to the hide button.
                    ui.add_space(6.0);
                    let port = self.mcp_port.unwrap_or(self.settings.mcp.port);
                    let (url, error) = (self.agent.url(), self.agent.error.clone());
                    let calls = self.agent.activity.len();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(16.0);
                        toggle_agent =
                            crate::agent_switch::header_ui(ui, url.as_deref(), port, error.as_deref(), calls);
                    });
                }
            });
        });
        if let Some(act) = header_act {
            self.tree_act(act);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(act) = files_act {
            self.files_act(act);
        }
        if toggle_agent {
            self.run_menu_cmd(ui.ctx(), Cmd::ToggleAgent);
        }
        let mut title_bottom = title.response.rect.bottom();
        if let Some((status, false)) = &message_tabs {
            ui.add_space(2.0);
            title_bottom =
                ui.horizontal(|ui| messages::tabs_ui(ui, &mut self.message_tab, status)).response.rect.bottom();
        }
        ui.add_space(8.0);
        // These scroll themselves.
        // One label column per panel (`fields::form_scope`).
        if matches!(panel, Panel::Messages | Panel::Nets | Panel::Activity) {
            crate::fields::form_scope(ui, panel, |ui| self.panel_ui(ui, panel));
        } else {
            egui::ScrollArea::vertical()
                .id_salt(("dock", group))
                .auto_shrink([false, false])
                .show(ui, |ui| crate::fields::form_scope(ui, panel, |ui| self.panel_ui(ui, panel)));
        }
        (hide, title_bottom)
    }

    /// The Parts panel, over the project's library, the loaded libraries (Built-in last)
    /// and for the editor last active.
    fn parts_ui(&mut self, ui: &mut egui::Ui) -> Option<crate::parts_ui::PartsAct> {
        let kind = match self.active.kind() {
            ViewKind::Schematic => crate::parts_ui::Kind::Schematic,
            ViewKind::Board => crate::parts_ui::Kind::Board,
        };
        // Board parts are made from footprints, schematic parts from symbols.
        let board = kind == crate::parts_ui::Kind::Board;
        let kicad = KicadUi::of(&mut self.kicad_libs, &mut self.kicad).match_count(ui.ctx(), self.parts.query(), board);
        let lcsc = self.kicad.lcsc_matches(ui.ctx(), self.parts.query());
        let issues: Vec<Option<String>> =
            self.all_libs_mut().map(|mut l| l.issues().first().map(|(_, m)| m.clone())).collect();
        // The fields, not `all_libs`: the panel is borrowed mutably alongside.
        let project = LibraryRef { lib: &self.session.project, ui: &self.project_tabs };
        let mut sources: Vec<crate::parts_ui::Source> = std::iter::once(project)
            .chain(library::refs(&self.session.libraries, &self.lib_tabs))
            .zip(issues)
            .map(|(l, issue)| crate::parts_ui::Source {
                key: l.key,
                title: if l.is_project() {
                    "Project Library".into()
                } else if l.is_builtin() {
                    "Built-in Library".into()
                } else {
                    l.lib.name().to_string()
                },
                doc: l.lib,
                issue,
            })
            .collect();
        // Project Library first, Built-in last.
        sources.sort_by_key(|s| (s.key != PROJECT_LIB, s.doc.is_builtin()));
        self.parts.ui(ui, kind, &sources, kicad, lcsc)
    }

    fn panel_ui(&mut self, ui: &mut egui::Ui, panel: Panel) {
        let mut message = None;
        match panel {
            Panel::Project => {
                let roots = self.tree_nodes();
                self.project_panel_ui(ui, &roots);
            }
            // While a tool other than select is active: its settings.
            Panel::Properties if self.focus.item().is_none() && self.tool_active() => match self.active.kind() {
                ViewKind::Schematic => sch_ui::settings(ui, &mut self.sch, &self.session.project.doc),
                _ => pcb_ui::settings(ui, &mut self.pcb, &self.session.project.doc),
            },
            Panel::Properties => {
                if let Some(id) = self.focus.item() {
                    let before = self.tab_revision(id);
                    if let Some(mut ed) = self.editor(id) {
                        ed.properties_ui(ui);
                    }
                    return self.keep_if_edited(id, before);
                }
                let view = self.active;
                let mut selection = if self.is_open(view) { self.panes.selection(view) } else { Vec::new() };
                // Nothing selected on a sheet: the sheet itself (its page and the title block).
                if let (true, Some(s)) = (selection.is_empty() && self.is_open(view), view.sheet())
                    && self.doc().project().schematic.sheets.contains(s)
                {
                    selection = vec![ObjectId::Sheet(s)];
                }
                self.properties.ui(ui, &mut self.session.project.doc, &selection, &mut message);
            }
            Panel::ToolSettings => {}
            Panel::BoardSetup => pcb_ui::board_setup(ui, self.doc_mut(), &mut message),
            Panel::SchematicSetup => crate::checks_ui::schematic_setup(ui, self.doc_mut(), &mut message),
            Panel::Overview => match self.focused_lib_key().and_then(|k| self.lib(k)) {
                Some(mut l) => l.overview_ui(ui),
                None => crate::properties::project_summary(ui, self.doc()),
            },
            Panel::Messages => {
                let tab = self.message_tab;
                let attempt = self.session.sim.session.attempt();
                let mut libs = library::editors(&mut self.session.libraries, &mut self.lib_tabs);
                if let Some(show) = messages::ui(ui, tab, &mut self.session.project.doc, &mut libs, attempt) {
                    self.show_message(show);
                }
            }
            Panel::Parts => match self.parts_ui(ui) {
                Some(crate::parts_ui::PartsAct::Tree(act)) => self.tree_act(act),
                Some(crate::parts_ui::PartsAct::Import(origin)) => {
                    let board = self.active.kind() == ViewKind::Board;
                    let query = self.parts.query().to_string();
                    self.kicad.open_searching(origin, &query, board);
                }
                None => {}
            },
            Panel::Nets => match self.nets.ui(ui, &self.session.project.doc) {
                Some(NetsAct::Select(net)) => self.select_net(&net, false),
                Some(NetsAct::Zoom(net)) => self.select_net(&net, true),
                Some(NetsAct::SetClass(net, class)) => {
                    if let Err(e) = self.doc_mut().execute(Command::AssignNetClass { net, class }) {
                        self.set_status(e.to_string());
                    }
                }
                None => {}
            },
            Panel::Simulation => {
                // Look for ngspice once the panel shows (its hint shows when missing).
                _ = self.session.sim.engine(&self.settings.engine());
                let circuit = self.project_tree.state.selected == Some(NodeId::Simulations);
                match SimUi::of(&mut self.session.sim, &mut self.sim).ui(
                    ui,
                    &mut self.session.project.doc,
                    circuit,
                    &mut message,
                ) {
                    Some(SimAct::Run(id)) => self.run_simulation(Some(id)),
                    Some(SimAct::RunAll) => self.run_all_simulations(),
                    Some(SimAct::Stop) => self.session.sim.stop(),
                    Some(SimAct::ShowNetlist) => self.sim.show_window(false),
                    Some(SimAct::ShowLog) => self.sim.show_window(true),
                    Some(SimAct::OpenSettings) => {
                        self.settings_win.show(Some(SettingsPage::Simulation), &mut self.settings)
                    }
                    Some(SimAct::ShowMessages) => {
                        self.message_tab = messages::Category::Simulation;
                        self.messages_open = true;
                        self.dock.show(Panel::Messages);
                    }
                    Some(SimAct::SelectNet(net)) => self.select_net(&net, false),
                    Some(SimAct::ShowPlot(id)) => self.open_analysis(id, false, true),
                    None => {}
                }
            }
            Panel::Files =>
            {
                #[cfg(target_arch = "wasm32")]
                if let Some(act) = self.files.ui(ui) {
                    self.files_act(act);
                }
            }
            Panel::Activity => {
                match crate::activity_ui::ui(
                    ui,
                    &self.agent.activity,
                    self.agent.url().as_deref(),
                    self.agent.error.as_deref(),
                ) {
                    Some(crate::activity_ui::Act::Clear) => self.agent.activity.clear(),
                    None => {}
                }
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        }
        if let Some(m) = message {
            self.status = Some((m, Instant::now()));
        }
    }

    /// Runs an analysis (`None`: the one the Simulation panel shows; an operating point
    /// is added when there is none) and shows the panel.
    /// Replaces the tuner's rows (one undo step).
    fn set_tune_rows(&mut self, rows: Vec<TuneRow>) {
        let mut setup = self.doc().project().schematic.simulation.clone();
        setup.tune = rows;
        if let Err(e) = self.doc_mut().set_simulation(setup) {
            self.set_status(e.to_string());
        }
    }

    /// Writes tuned values into the schematic (one parameter's, else all), one undo step.
    fn apply_tune(&mut self, param: Option<TuneParam>) {
        let project = self.doc().project();
        let tuned: Vec<(TuneParam, f64)> = self
            .session
            .sim
            .tuned(project)
            .into_iter()
            .filter(|(p, _)| param.as_ref().is_none_or(|q| q == p))
            .collect();
        let overrides = sim::tune::Overrides::new(project, &tuned);
        let objects: Vec<Object> = overrides.components().cloned().map(Object::Component).collect();
        if objects.is_empty() {
            return;
        }
        match self.doc_mut().execute(Command::Update { objects }) {
            Ok(_) => {
                for (p, _) in &tuned {
                    self.session.sim.tuner.forget(p);
                }
            }
            Err(e) => self.set_status(e.to_string()),
        }
    }

    /// "Tune R1": adds the component's value (a source: its level; a switch or
    /// potentiometer: its state or position) to the tuner
    /// and shows the Simulation tab.
    fn tune_component(&mut self, component: Id) {
        let project = self.doc().project();
        let setup = &project.schematic.simulation;
        let Some(c) = project.schematic.components.get(component) else { return };
        let mut params = sim::tune::tunable_of(project, c);
        // A source's level first: its DC value, amplitude, high level.
        let rank = |p: &TuneParam| match p {
            TuneParam::Source { field, .. } => {
                ["value", "amplitude", "high", "v2"].iter().position(|f| f == field).unwrap_or(9)
            }
            // A switch's state, a potentiometer's position before its value.
            TuneParam::Param { .. } => 0,
            TuneParam::Value { .. } => 1,
        };
        params.sort_by_key(rank);
        if !params.iter().any(|p| setup.tune.iter().any(|r| &r.param == p))
            && let Some(row) = params.first().and_then(|p| sim::tune::default_row(project, p))
        {
            let mut rows = setup.tune.clone();
            rows.push(row);
            self.set_tune_rows(rows);
        }
        self.show_sim_output();
    }

    /// Show the output of the current simulation (else the first) in a tab of its own.
    fn show_sim_output(&mut self) {
        let setup = &self.doc().project().schematic.simulation;
        let Some(id) = self.sim.current(setup).or(setup.analyses.first()).map(|a| a.id) else {
            return self.set_status("No simulation yet: add one in the project tree");
        };
        self.sim.current = Some(id);
        self.open_analysis(id, false, true);
    }

    /// Run every simulation, one after the other.
    fn run_all_simulations(&mut self) {
        self.commit_text_edit();
        let setup = &self.session.project.doc.project().schematic.simulation;
        if setup.analyses.is_empty() {
            return self.set_status("No simulation yet: add one in the project tree");
        }
        self.session.sim.run_all(setup);
    }

    fn run_simulation(&mut self, analysis: Option<Id>) {
        self.commit_text_edit();
        self.dock.show(Panel::Simulation);
        let setup = &self.doc().project().schematic.simulation;
        let id = match analysis.or(self.sim.current(setup).map(|a| a.id)) {
            Some(id) => id,
            None if setup.analyses.is_empty() => {
                let mut setup = setup.clone();
                let a = Analysis::new("Operating point", AnalysisKind::Op);
                let id = a.id;
                setup.analyses.push(a);
                if let Err(e) = self.doc_mut().set_simulation(setup) {
                    return self.set_status(e.to_string());
                }
                self.select_analysis(id);
                id
            }
            None => return self.set_status("Select the simulation to run in the project tree"),
        };
        self.sim.current = Some(id);
        let engine = self.settings.engine();
        match self.session.sim.run(&mut self.session.project.doc, id, &engine) {
            // Its output comes to the front (in the preview tab when it has no tab).
            Ok(()) => self.open_analysis(id, true, false),
            Err(e) => self.set_status(e),
        }
    }

    /// Make a simulation the current one, selected in the project tree.
    fn select_analysis(&mut self, id: Id) {
        self.sim.current = Some(id);
        self.project_tree.state.set_expanded(NodeId::Simulations, true);
        self.project_tree.reveal(NodeId::Analysis(id));
    }

    /// Select a net (Nets panel): its wires, labels and junctions on the sheet worked on
    /// (or the first sheet it is on; its parts if it has no wires), which highlights its
    /// copper on the board. `zoom`: also show all of it in the active view.
    fn select_net(&mut self, name: &str, zoom: bool) {
        let doc = &self.session.project.doc;
        let Some(net) = doc.connectivity().net(name) else { return };
        let sch = &doc.project().schematic;
        let mut objects: Vec<(Id, ObjectId, Vec<Point>)> = Vec::new();
        for &w in &net.wires {
            if let Some(w) = sch.wires.get(w) {
                objects.push((w.sheet, ObjectId::Wire(w.id), vec![w.a, w.b]));
            }
        }
        for &l in &net.labels {
            if let Some(l) = sch.labels.get(l) {
                objects.push((l.sheet, ObjectId::Label(l.id), vec![l.pos]));
            }
        }
        for &j in &net.junctions {
            if let Some(j) = sch.junctions.get(j) {
                objects.push((j.sheet, ObjectId::Junction(j.id), vec![j.pos]));
            }
        }
        if objects.is_empty() {
            for p in &net.pins {
                if let Some(s) = sch.symbols.get(p.symbol) {
                    objects.push((s.sheet, ObjectId::Symbol(s.id), vec![s.pos]));
                }
            }
        }
        let here = self.sheet_view().sheet();
        let Some(sheet) = here.filter(|s| objects.iter().any(|o| o.0 == *s)).or(objects.first().map(|o| o.0)) else {
            return;
        };
        let view = ViewId::Sheet(sheet);
        let on_sheet: Vec<&(Id, ObjectId, Vec<Point>)> = objects.iter().filter(|o| o.0 == sheet).collect();
        let mut ids: Vec<ObjectId> = on_sheet.iter().map(|o| o.1).collect();
        ids.dedup();
        let points: Vec<Point> = on_sheet.iter().flat_map(|o| o.2.iter().copied()).collect();
        let board_bounds = zoom
            .then(|| {
                let copper = self.doc().copper();
                let i = copper.net_index(name)?;
                copper.items_of_net(i).map(|c| c.geo.bounds()).reduce(|a, b| a.union(b))
            })
            .flatten();
        let board_active = self.active == ViewId::Board;
        if !board_active {
            self.show_view(view);
        }
        let pane = self.panes.get(view);
        pane.it.set_selection(&mut self.session.project.doc.target(view), ids.clone());
        if board_active {
            // The board selects the net's copper; both sides are set, so nothing to sync.
            let doc = &mut self.session.project.doc;
            let probe =
                view::probe::cross_probe(doc.project(), doc.connectivity(), doc.copper(), ViewKind::Schematic, &ids);
            let board = view::probe::synced_selection(doc.project(), view, &probe, ViewId::Board);
            self.panes.get(ViewId::Board).it.set_selection(&mut doc.target(ViewId::Board), board);
            self.synced = self.panes.iter().map(|p| (p.view, p.it.selection.clone())).collect();
        }
        if !zoom {
            return;
        }
        let fit = |pane: &mut Pane, r: Rect| {
            let b = [to_mm(r.min.x), to_mm(r.min.y), to_mm(r.max.x), to_mm(r.max.y)];
            let pad = 5.0;
            let vp = pane.canvas.viewport();
            pane.canvas.camera.fit([b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad], vp, 32.0);
        };
        if self.active == ViewId::Board {
            if let Some(r) = board_bounds {
                fit(self.panes.get(ViewId::Board), r);
            }
        } else if let Some(r) = points.iter().map(|&p| Rect::from_points(p, p)).reduce(|a, b| a.union(b)) {
            fit(self.panes.get(view), r);
        }
    }

    /// Bring what a clicked message is about into view.
    fn show_message(&mut self, show: messages::Show) {
        match show {
            messages::Show::Objects(view, ids, pos) => {
                self.show_view(view);
                let pane = self.panes.get(view);
                if !ids.is_empty() {
                    pane.it.set_selection(&mut self.session.project.doc.target(view), ids);
                }
                if let Some(pos) = pos {
                    let cam = &mut pane.canvas.camera;
                    cam.center = [to_mm(pos.x), to_mm(pos.y)];
                    if view == ViewId::Board {
                        cam.zoom = cam.zoom.max(25.0);
                    }
                }
            }
            messages::Show::LibraryPart(key, part) => _ = self.open_item(key, Open::Part(part), false, true),
        }
    }

    /// Per frame: the Messages badge, saving the dock.
    fn update_dock(&mut self, ctx: &egui::Context) {
        if let Some((tab, before)) = self.array_dock
            && !self.lib_of_tab(tab).and_then(|l| l.tab(tab)).is_some_and(|t| t.in_array())
        {
            self.array_dock = None;
            if self.dock.is_open(Panel::Properties) {
                match before {
                    Some(p) => self.dock.show(p),
                    None => self.dock.hide(self.dock.group_of(Panel::Properties)),
                }
            }
        }
        // Opening the Messages panel on a fine category shows the first one with problems.
        let open = self.dock.is_open(Panel::Messages);
        if open && !self.messages_open {
            let status = messages::status(
                &self.session.project.doc,
                &mut library::editors(&mut self.session.libraries, &mut self.lib_tabs),
                self.session.sim.session.attempt(),
            );
            self.message_tab = messages::tab_to_open(self.message_tab, &status);
        }
        self.messages_open = open;
        let keys = messages::keys(
            &self.session.project.doc,
            &mut library::editors(&mut self.session.libraries, &mut self.lib_tabs),
            self.session.sim.session.attempt(),
        );
        self.unseen.update(keys, open);
        // The bar button's badge (shown while the panel is closed) is red with errors.
        if !open && self.unseen.total > 0 {
            let status = messages::status(
                &self.session.project.doc,
                &mut library::editors(&mut self.session.libraries, &mut self.lib_tabs),
                self.session.sim.session.attempt(),
            );
            self.unseen.errors = status.iter().any(|s| s.errors > 0);
        }
        // Save once a resize is done.
        if self.dock != self.saved_dock && !ctx.input(|i| i.pointer.any_down()) {
            self.saved_dock = self.dock.clone();
            self.save_workspace();
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Nothing about an editor when none is showing (all view tabs closed).
            let selected = match self.focused_tab() {
                Some(t) => Some(t.it.selection.len()),
                None if !self.is_open(self.active) => None,
                None => Some(self.panes.selection(self.active).len()),
            };
            let has_editor = selected.is_some();
            let hint = self.status_hint();
            if let Some(selected) = selected {
                ui.label(format!("{selected} selected"));
            }
            let msg = self.panes.iter().find_map(|p| p.it.message.clone());
            let status = self.status.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_secs(6));
            if let Some(m) = msg.as_deref().or(status.map(|s| s.0.as_str())) {
                if has_editor {
                    ui.separator();
                }
                ui.label(RichText::new(m).color(theme::warn()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                unit_picker(ui);
                toolbar::text_separator(ui);
                if let Some(text) = SimUi::of(&mut self.session.sim, &mut self.sim).running_text() {
                    let r = ui
                        .add(egui::Label::new(RichText::new(text).color(theme::accent())).sense(egui::Sense::click()))
                        .on_hover_text("Show the Simulation panel (⌘. stops it)");
                    ui.spinner();
                    if r.clicked() {
                        self.dock.show(Panel::Simulation);
                    }
                    ui.separator();
                }
                if let Some(hint) = hint {
                    let color = if hint.warn { theme::warn() } else { theme::text_dim() };
                    // Truncated to the room the left side leaves.
                    ui.add(egui::Label::new(RichText::new(hint.text).color(color)).truncate());
                }
            });
        });
    }

    /// The usage hint of the editor in focus: the focused item tab's, else the project
    /// view under the pointer's, else the Gerber tab's or the active view's.
    fn status_hint(&self) -> Option<Hint> {
        if let Some((l, t)) = self.focused_lib_ref().zip(self.focused_tab()) {
            return matches!(t.open, Open::Item(_)).then(|| t.status_hint(l));
        }
        let view = match (self.hovered, self.focus) {
            (Some(v), _) => v,
            (None, Focus::Gerber) => return self.gerber.status_hint(),
            (None, Focus::Simulation(_)) => return None,
            (None, _) if !self.is_open(self.active) => return None,
            (None, _) => self.active,
        };
        let selecting = match view.kind() {
            ViewKind::Schematic => self.sch.tool() == view::sch_tools::SchTool::Select,
            ViewKind::Board => self.pcb.tool() == view::pcb_tools::PcbTool::Select,
        };
        if let Some(n) = self
            .panes
            .find(view)
            .map(|p| p.it.under.len())
            .filter(|&n| selecting && n > 1 && self.hovered == Some(view))
        {
            return Some(view::hint::stacked(n));
        }
        Some(match view.kind() {
            ViewKind::Schematic => Hint::new(self.sch.tool().hint()),
            ViewKind::Board => self.pcb.status_hint(self.doc()),
        })
    }

    /// Every editor's grid rounded for the display unit, after it changed.
    fn round_grids(&mut self) {
        for p in &mut self.panes.list {
            let kind = if p.view.kind() == ViewKind::Schematic { GridKind::Schematic } else { GridKind::Board };
            toolbar::round_grid(&mut p.it.grid, &mut p.canvas.background, kind);
            p.it.fine = kind.nearest_preset(p.it.fine, units::unit());
        }
        for l in self.all_libs_mut() {
            for t in &mut l.ui.tabs {
                let kind = match t.open {
                    Open::Item(Item::Symbol(_)) => GridKind::Schematic,
                    Open::Item(Item::Footprint(_)) => GridKind::Board,
                    Open::Part(_) => continue,
                };
                toolbar::round_grid(&mut t.it.grid, &mut t.canvas.background, kind);
                t.it.fine = kind.nearest_preset(t.it.fine, units::unit());
            }
        }
        let g = &mut self.gerber;
        toolbar::round_grid(&mut g.grid, &mut g.canvas.background, GridKind::Board);
        g.fine = GridKind::Board.nearest_preset(g.fine, units::unit());
    }

    /// The project's folder name, or its name while unsaved.
    fn project_name(&self) -> String {
        match &self.doc().path {
            Some(p) => p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()),
            None => self.doc().project().name.clone(),
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let name = self.project_name();
        let title = format!("{}{} — PCB Designer", name, if self.doc().is_modified() { " •" } else { "" });
        if title != self.title {
            #[cfg(not(target_arch = "wasm32"))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            #[cfg(target_arch = "wasm32")]
            {
                let _ = ctx;
                crate::web::set_title(&title);
            }
            self.title = title;
        }
    }

    fn handle_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.allow_close {
            return;
        }
        let has_modified_lib = self.libs().any(|l| l.lib.is_modified());
        if !self.doc().is_modified() && !has_modified_lib {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // If the window was minimized or unfocused when closed, surface it so the user
        // sees the unsaved-changes dialog.
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        if !ctx.input(|i| i.focused) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if self.closing.is_some() && (self.ask.is_some() || self.file_dialog.is_open()) {
            return;
        }
        self.ask_close();
    }

    /// The project and libraries with unsaved changes, with their names for a question.
    fn unsaved(&self) -> Vec<(Unsaved, String)> {
        let project = self.doc().is_modified().then(|| (Unsaved::Project, self.doc().project().name.clone()));
        let libs =
            self.libs().filter(|l| l.lib.is_modified()).map(|l| (Unsaved::Library(l.key), l.lib.name().to_string()));
        project.into_iter().chain(libs).collect()
    }

    /// An unsaved item in the list of [`Self::ask_close`]: its name, what it is, and
    /// where a save asks for a file.
    fn unsaved_label(&self, item: Unsaved, name: &str) -> String {
        match item {
            Unsaved::Project if self.doc().path.is_none() => format!("{name} (project, not saved yet)"),
            Unsaved::Project => format!("{name} (project)"),
            Unsaved::Library(key) => match self.loaded_ref(key) {
                Some(l) if l.is_builtin() => format!("{name} (library, saves a copy)"),
                Some(l) if l.lib.path.is_none() => format!("{name} (library, not saved yet)"),
                _ => format!("{name} (library)"),
            },
        }
    }

    /// Ask what to save before the window closes: one question for one unsaved item, a
    /// list with a checkbox each for several. Then saves those ([`Self::continue_close`]).
    fn ask_close(&mut self) {
        use crate::ask::{Answer, Prompt};
        let unsaved = self.unsaved();
        let items: Vec<Unsaved> = unsaved.iter().map(|(u, _)| *u).collect();
        let on_answer: OnAsk = Box::new(move |a, answer| {
            let to_save = match answer {
                Answer::Primary => items,
                Answer::Selected(ticked) => ticked.into_iter().filter_map(|i| items.get(i).copied()).collect(),
                Answer::Secondary => Vec::new(),
                Answer::Cancel => return a.closing = None,
            };
            a.closing = Some(CloseFlow { to_save: to_save.into() });
            a.continue_close();
        });
        let prompt = match &unsaved[..] {
            [(Unsaved::Project, name)] => Prompt::save(format!("Save changes to \"{name}\"?"), on_answer),
            [(Unsaved::Library(_), name)] => Prompt::save(format!("Save changes to library \"{name}\"?"), on_answer),
            _ => Prompt::save_several(
                unsaved.iter().map(|(u, name)| self.unsaved_label(*u, name)).collect::<Vec<_>>(),
                on_answer,
            ),
        };
        self.closing = Some(CloseFlow { to_save: Default::default() });
        self.show_ask(prompt);
    }

    /// Advance an in-progress window close: save the next item the user chose (through
    /// its Save As file dialog if it has no file yet, continuing once that's answered),
    /// or close once all are saved. A failed or cancelled save stops the close.
    fn continue_close(&mut self) {
        loop {
            let Some(flow) = self.closing.as_mut() else { return };
            let Some(next) = flow.to_save.pop_front() else { break };
            let then: Then = Box::new(Self::continue_close);
            let outcome = match next {
                Unsaved::Project if self.doc().is_modified() => self.save(false, Some(then)),
                Unsaved::Library(key) if self.loaded_ref(key).is_some_and(|l| l.lib.is_modified()) => {
                    self.save_library(key, false, Some(then))
                }
                // Saved or closed meanwhile.
                _ => continue,
            };
            // Saved: `then` went on already; a file dialog: it goes on once answered.
            if outcome == SaveOutcome::Failed {
                self.closing = None;
            }
            return;
        }
        self.closing = None;
        self.allow_close = true;
        self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn ask_ui(&mut self, ctx: &egui::Context) {
        let Some(answer) = self.ask.as_mut().and_then(|p| p.ui(ctx)) else { return };
        let prompt = self.ask.take().unwrap();
        (prompt.into_callback())(self, answer);
    }

    fn screenshot_tick(&mut self, ctx: &egui::Context) {
        if self.script.is_some() {
            ctx.request_repaint();
        }
        if self.script.as_ref().is_some_and(|s| !s.is_done()) {
            return;
        }
        let Some((path, frames)) = &mut self.screenshot else {
            return;
        };
        ctx.request_repaint();
        if *frames > 0 {
            *frames -= 1;
            return;
        }
        let path = path.clone();
        self.screenshot = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let rgba = img.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            let image = render::offscreen::Image { width: img.size[0] as u32, height: img.size[1] as u32, rgba };
            match image.save_png(&path) {
                Ok(()) => println!("screenshot saved to {path}"),
                Err(e) => eprintln!("screenshot failed: {e}"),
            }
            std::process::exit(0);
        })));
    }
}

/// Paste `clip` into `view` under `pointer` (else where it was copied from) and let it
/// follow the pointer.
fn paste_and_carry(
    doc: &mut Document,
    pane: &mut Pane,
    view: ViewId,
    clip: Clip,
    pointer: Option<Point>,
) -> Result<(), String> {
    let at = pointer.map_or(clip.anchor, |p| pane.it.snap(p));
    let group = view::interaction::new_group();
    let placed = view::clipboard::paste(doc, view, clip, at, Some(group))?;
    pane.it.carry(&mut doc.target(view), placed, at, pointer.unwrap_or(at), group);
    Ok(())
}

fn copied(action: Action, n: usize) -> String {
    let verb = if action == Action::Cut { "Cut" } else { "Copied" };
    if n == 1 { format!("{verb} 1 object") } else { format!("{verb} {n} objects") }
}

fn key_msg(l: &mut ItemEditor, action: KeyAction) -> Option<String> {
    l.key(action);
    None
}

fn tool_msg(l: &mut ItemEditor, tool: Tool) -> Option<String> {
    l.set_tool(tool);
    None
}

/// Width of the panel button bars (points).
const DOCK_BAR: f32 = 40.0;
/// The size of a tool window button in the dock bars: a 24 pt icon, [`DOCK_ICON_INSET`]
/// around it.
const DOCK_BUTTON: f32 = 32.0;
/// Space between a dock button's edge and its icon.
const DOCK_ICON_INSET: f32 = 4.0;

/// A mark on a panel's bar button.
enum Badge {
    /// Problems: a count bubble for new ones, a dot if only old ones remain; red with
    /// errors among them, else amber (as the Messages panel's tabs).
    Problems { new: usize, total: usize, errors: bool },
    /// A server is on (the MCP server, its URL): a green dot.
    Live(String),
}

/// A panel's bar button: its icon, accent-tinted while the panel is open, and its badge.
fn dock_button(
    ui: &mut egui::Ui,
    panel: Panel,
    open: bool,
    badge: Option<Badge>,
    keymap: &Keymap,
    dragged: bool,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(DOCK_BUTTON, DOCK_BUTTON), egui::Sense::click_and_drag());
    let painter = ui.painter();
    if dragged {
        painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, theme::border()), egui::StrokeKind::Inside);
        return r;
    }
    if open {
        painter.rect_filled(rect, 6.0, theme::accent().gamma_multiply(0.28));
    } else if r.hovered() {
        painter.rect_filled(rect, 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let color = if open { theme::accent() } else { ui.visuals().text_color() };
    icons::paint(painter, rect.shrink(DOCK_ICON_INSET), panel.icon(), color);
    let mut tip = panel.title().to_string();
    match &badge {
        Some(Badge::Problems { new, errors, .. }) if *new > 0 => {
            let new = *new;
            let text = if new > 99 { "99+".to_string() } else { new.to_string() };
            let color = if *errors { theme::error() } else { theme::warn() };
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(10.5), color);
            let w = (galley.size().x + 8.0).max(16.0);
            let center = rect.right_top() + egui::vec2(-4.0, 5.0);
            let bubble = egui::Rect::from_center_size(center, egui::vec2(w, 15.0));
            // Opaque: the icon is underneath.
            painter.rect_filled(bubble, 7.5, theme::badge_fill(color, theme::window_bg()));
            painter.galley(bubble.center() - galley.size() / 2.0, galley, color);
        }
        Some(Badge::Problems { total, errors, .. }) if *total > 0 => {
            let color = if *errors { theme::error() } else { theme::warn() };
            painter.circle_filled(rect.right_top() + egui::vec2(-5.0, 5.0), 3.5, color);
        }
        Some(Badge::Live(url)) => {
            painter.circle_filled(rect.right_top() + egui::vec2(-5.0, 5.0), 3.5, theme::success());
            tip = format!("{tip} (MCP server on: {url})");
        }
        _ => {}
    }
    let shortcut = ui.ctx().format_shortcut(
        &keymap
            .shortcuts(panel.action())
            .first()
            .map(|s| s.to_egui())
            .unwrap_or(egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::F35)),
    );
    if !keymap.shortcuts(panel.action()).is_empty() {
        tip = format!("{tip}  {shortcut}");
    }
    r.on_hover_text(tip)
}

struct TreeBehavior<'a> {
    /// Tab containers: drawn as rounded panels.
    tab_groups: Vec<TileId>,
    project: LibraryEditor<'a>,
    panes: &'a mut Panes,
    libraries: Vec<LibraryEditor<'a>>,
    active: &'a mut ViewId,
    focus: &'a mut Focus,
    carry_clip: &'a mut Option<(ViewId, Clip)>,
    part_drag: &'a mut Option<PartDrag>,
    hovered: &'a mut Option<ViewId>,
    deferred: &'a mut Vec<Deferred>,
    sch: &'a mut SchPlacer,
    pcb: &'a mut PcbPlacer,
    status: &'a mut Option<(String, Instant)>,
    keymap: &'a Keymap,
    gerber: &'a mut GerberPane,
    gerber_outdated: bool,
    sim: SimUi<'a>,
    /// The Simulation panel or tab is open.
    sim_shown: bool,
}

/// The operating point of a part with more than two pins, as a tooltip at the pointer:
/// each pin's voltage and current (into the pin) and the power.
fn device_tip(ui: &egui::Ui, d: &sim::report::Device, stale: bool) {
    egui::Tooltip::always_open(
        ui.ctx().clone(),
        ui.layer_id(),
        egui::Id::unique("device_tip"),
        egui::PopupAnchor::Pointer,
    )
    .gap(14.0)
    .show(|ui| {
        ui.label(egui::RichText::new(&d.refdes).strong());
        let f = |v: Option<f64>, unit| v.map_or("–".to_string(), |v| model::si::format(v, unit));
        egui::Grid::new("device_tip_grid").spacing([12.0, 2.0]).show(ui, |ui| {
            for t in ["Pin", "Voltage", "Current in"] {
                ui.label(egui::RichText::new(t).color(theme::text_dim()).small());
            }
            ui.end_row();
            for p in &d.pins {
                ui.label(&p.key);
                ui.label(egui::RichText::new(f(p.voltage, "V")).monospace());
                ui.label(egui::RichText::new(f(p.current, "A")).monospace());
                ui.end_row();
            }
        });
        ui.label(format!("Power {}", f(d.power, "W")));
        if stale {
            ui.label(egui::RichText::new("Changed since the run").color(theme::warn()).small());
        }
    });
}

/// The messages of the findings under the pointer (ERC, DRC, flagged copper), as a
/// tooltip once the pointer rests for the tooltip delay.
fn findings_tip(ui: &egui::Ui, found: &[view::findings::Finding]) {
    if found.is_empty() {
        return;
    }
    let (still, delay) = (ui.input(|i| i.pointer.time_since_last_movement()), ui.style().interaction.tooltip_delay);
    if still < delay {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32(delay - still));
        return;
    }
    egui::Tooltip::always_open(
        ui.ctx().clone(),
        ui.layer_id(),
        egui::Id::unique("findings_tip"),
        egui::PopupAnchor::Pointer,
    )
    .gap(14.0)
    .show(|ui| {
        ui.set_max_width(360.0);
        for f in found {
            let color = if f.severity == model::Severity::Error { theme::error() } else { theme::warn() };
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("●").color(color));
                ui.label(&f.message);
            });
        }
    });
}

/// Make `sheet` the one the schematic tools work on, clearing their preview on the sheet
/// they worked on before.
fn switch_sheet(sch: &mut SchPlacer, doc: &mut Document, sheet: Id) {
    if let Some(old) = sch.set_sheet(sheet) {
        let (project, view) = doc.project_and_view(ViewId::Sheet(old));
        view.set_preview(project, &[]);
    }
}

/// The Probe tool on a sheet: the target under the pointer is highlighted with a tip; a
/// click adds or removes its probe.
#[allow(clippy::too_many_arguments)]
fn probe_ui(
    ui: &egui::Ui,
    doc: &mut Document,
    pane: &Pane,
    sim: &mut SimUi,
    status: &mut Option<(String, Instant)>,
    view: ViewId,
    response: &egui::Response,
    on_edit: bool,
) {
    let tol = (6.0 / pane.canvas.camera.zoom * 1e6) as Coord;
    let power = ui.input(|i| i.modifiers.alt);
    let under = response.hover_pos().and_then(|p| {
        let [x, y] = pane.canvas.screen_to_world(p);
        sim_overlay::probe_target(doc.project(), doc.connectivity(), doc.view(view), Point::mm(x, y), tol, power)
    });
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let (pressed, down, released) =
        ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
    if pressed && response.hovered() && !on_edit {
        sim.state.probe_drag = under.clone().zip(response.hover_pos());
    }
    // A drag from a net to another: the first net's voltage to the second.
    let target = match (&sim.state.probe_drag, &under) {
        (Some((ProbeTarget::Net { net, at }, _)), Some(ProbeTarget::Net { net: other, at: other_at }))
            if net != other =>
        {
            Some(ProbeTarget::Diff { net: net.clone(), at: *at, reference: other.clone(), ref_at: *other_at })
        }
        (Some((start, _)), _) => Some(start.clone()),
        (None, _) => under,
    };
    if let Some((ProbeTarget::Net { .. }, from)) = &sim.state.probe_drag
        && down
        && let Some(to) = ui.input(|i| i.pointer.latest_pos())
    {
        let color = theme::accent();
        ui.painter().line_segment([*from, to], egui::Stroke::new(1.5, color));
        ui.painter().circle_filled(*from, 3.0, color);
    }
    if released && let Some(t) = sim.state.probe_drag.take().and(target.clone()) {
        if let Err(e) = sim.state.toggle_probe(doc, t.probe()) {
            *status = Some((e, Instant::now()));
        }
        return;
    }
    let Some(target) = target else { return };
    let probed = sim.state.is_probed(doc, &target);
    let dragging_net = matches!(sim.state.probe_drag, Some((ProbeTarget::Net { .. }, from))
        if ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| p.distance(from) > 4.0));
    let hint = if dragging_net && matches!(target, ProbeTarget::Net { .. }) {
        " · drop on another net for the voltage between them"
    } else if probed {
        " · click removes the probe"
    } else if matches!(target, ProbeTarget::Net { .. }) && sim.state.probe_drag.is_none() {
        " · drag to another net for the voltage between them"
    } else {
        ""
    };
    let tip = format!("{}{hint}", target.describe(doc.project()));
    egui::Tooltip::always_open(
        ui.ctx().clone(),
        ui.layer_id(),
        egui::Id::unique("probe_tip"),
        egui::PopupAnchor::Pointer,
    )
    .gap(14.0)
    .show(|ui| ui.label(tip));
    sim.state.hover = Some(target);
}

impl<'a> TreeBehavior<'a> {
    fn view_ui(&mut self, ui: &mut egui::Ui, view: ViewId) {
        let kind = view.kind();
        let doc = &mut self.project.lib.doc;
        if view == ViewId::Board {
            doc.set_layer_focus(self.pcb.settings.layer, self.pcb.settings.layer_focus);
        }
        // The canvas fills the tab; the tool bars float over it.
        let rect = ui.max_rect();
        let pane = self.panes.get(view);
        let scene = &mut doc.view_mut(view).scene;
        let canvas = &mut pane.canvas;
        // Cmd+wheel steps the Route tool's width.
        canvas.command_wheel = kind == ViewKind::Board && self.pcb.tool() == PcbTool::Route;
        let response = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| canvas.ui(ui, scene)).inner;
        if view == ViewId::Board {
            let [x0, y0, x1, y1] = canvas.camera.visible_world(canvas.viewport());
            let visible = Rect::from_points(Point::mm(x0, y0), Point::mm(x1, y1));
            if doc.update_net_labels(visible, canvas.camera.zoom) {
                ui.ctx().request_repaint();
            }
        }
        let picked = view.sheet().and_then(|_| sch_ui::toolbar(ui, rect, self.sch, self.keymap, self.sim_shown));
        if picked == Some(sch_ui::Pick::Run) {
            self.deferred.push(Deferred::Action(Action::RunSimulation));
        }
        if let Some(sheet) = view.sheet()
            && let Some(sch_ui::Pick::Tool(tool)) = picked
        {
            let pane = self.panes.get(view);
            if tool != SchTool::Select {
                pane.it.reset();
                pane.it.refresh(&mut doc.target(view));
            }
            switch_sheet(self.sch, doc, sheet);
            self.sch.set_tool(tool);
            if tool == SchTool::Image {
                self.deferred.push(Deferred::PickImage { board: false });
            }
            *self.active = view;
            *self.focus = Focus::Project;
        }
        if kind == ViewKind::Board {
            if let Some(tool) = pcb_ui::toolbar(ui, rect, self.pcb, doc, self.keymap) {
                let pane = self.panes.get(view);
                if tool != PcbTool::Select {
                    pane.it.reset();
                    pane.it.refresh(&mut doc.target(view));
                }
                self.pcb.set_tool(tool);
                if tool == PcbTool::Image {
                    self.deferred.push(Deferred::PickImage { board: true });
                }
                *self.active = view;
                *self.focus = Focus::Project;
            }
            if doc.set_layer_focus(self.pcb.settings.layer, self.pcb.settings.layer_focus) {
                ui.ctx().request_repaint();
            }
        }
        let pane = self.panes.get(view);
        pane.it.keys = canvas::snap_keys(ui);
        let entries = doc.view(view).layer_menu();
        let scene = &mut doc.view_mut(view).scene;
        let grid_kind = if kind == ViewKind::Schematic { GridKind::Schematic } else { GridKind::Board };
        let (grid, fine, snap) = (pane.it.grid, pane.it.fine, pane.it.snap);
        let fit = toolbar::view_buttons(
            ui,
            rect,
            egui::Id::unique(("view_buttons", view)),
            self.keymap,
            |ui| toolbar::layer_menu(ui, scene, &entries),
            |ui| {
                let it = &mut pane.it;
                toolbar::grid_menu(ui, &mut it.grid, &mut it.fine, &mut it.snap, &mut pane.canvas.background, grid_kind)
            },
        );
        if fit {
            pane.canvas.request_fit();
        }
        // A tool's position only on the canvas under the pointer (sheets share the tool).
        let placing = match kind {
            ViewKind::Schematic => self.sch.position(),
            ViewKind::Board => self.pcb.position(),
        }
        .filter(|_| pane.canvas.cursor_world.is_some());
        let dragged = pane.grip_drag.as_ref().and_then(|d| d.at).or_else(|| pane.it.drag_position()).or(placing);
        toolbar::canvas_readout(ui, rect, pane.canvas.cursor_world, dragged, pane.it.step(), pane.it.snaps());
        if (pane.it.grid, pane.it.fine, pane.it.snap) != (grid, fine, snap) {
            self.panes.share_grid(view);
        }
        if response.hovered() {
            *self.hovered = Some(view);
        }
        if response.hovered() && ui.input(|i| i.pointer.any_pressed()) {
            *self.active = view;
            *self.focus = Focus::Project;
        }
        // A part dragged here from a panel: the canvas doesn't count as hovered while
        // another widget is dragged, so the pointer is taken while it's over it.
        let drop_here = response.contains_pointer()
            && self.part_drag.as_ref().is_some_and(|d| d.board == (kind == ViewKind::Board));
        if drop_here && let Some(d) = self.part_drag.as_mut() {
            d.over = Some(view);
        }
        let hover_pos =
            response.hover_pos().or_else(|| drop_here.then(|| ui.input(|i| i.pointer.latest_pos())).flatten());
        // Pressed on the canvas, or a dragged part released over it.
        let place_click = (response.hovered() && ui.input(|i| i.pointer.primary_pressed()))
            || (drop_here
                && self.part_drag.as_ref().is_some_and(|d| d.started == Some(view))
                && ui.input(|i| i.pointer.primary_released()));
        if place_click
            && drop_here
            && let Some(d) = self.part_drag.as_mut()
        {
            d.dropped = true;
        }
        // The schematic tools work on the sheet the pointer is in.
        let sheet = view.sheet();
        if let Some(s) = sheet
            && self.sch.is_placing()
            && (response.hovered() || drop_here)
        {
            switch_sheet(self.sch, doc, s);
        }
        // Pushed tracks shown while routing are only kept while the route goes on.
        if kind == ViewKind::Board && !self.pcb.wants_route_preview() {
            doc.drop_route_preview();
        }
        // Dragging tracks and vias follows the Route tool's mode.
        doc.core.drag_shove = self.pcb.settings.route_mode == view::pcb_tools::RouteMode::Shove;
        let pane = self.panes.get(view);
        // The text being edited takes presses on it; a press elsewhere commits it.
        let pointer = response.hover_pos().map(|p| {
            let [x, y] = pane.canvas.screen_to_world(p);
            Point::mm(x, y)
        });
        let editing_here = doc.text_edit().is_some_and(|(v, _)| v == view::text_edit::EditSite::View(view));
        let (pressed, down, shift) =
            ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.shift));
        let mut on_edit = false;
        if editing_here && let Some(p) = pointer {
            let inside = doc.text_edit().is_some_and(|(_, e)| e.contains(p));
            if pressed && response.hovered() {
                if inside {
                    doc.with_text_edit(|e| e.click(p, shift));
                    pane.text_drag = true;
                } else if let Err(e) = doc.commit_text_edit() {
                    *self.status = Some((e, Instant::now()));
                }
            } else if pane.text_drag && down {
                doc.with_text_edit(|e| e.drag(p));
            }
            if response.double_clicked() && inside {
                doc.with_text_edit(|e| e.select_word(p));
            }
            on_edit = inside || pane.text_drag;
        }
        if !down {
            pane.text_drag = false;
        }
        let tools_here = sheet.is_some() && self.sch.sheet == sheet;
        if sheet.is_some()
            && let Some(p) = response.hover_pos()
            && !doc.sim_overlay().voltages.is_empty()
        {
            let [x, y] = pane.canvas.screen_to_world(p);
            let tol = (4.0 / pane.canvas.camera.zoom * 1e6) as Coord;
            if let Some(ObjectId::Symbol(s)) = doc.view(view).hit(doc.project(), Point::mm(x, y), tol)
                && let Some(c) = doc.project().schematic.symbols.get(s).map(|s| s.component)
                && let Some(d) = self.sim.state.device(c).filter(|d| d.pins.len() > 2)
            {
                device_tip(ui, d, doc.sim_overlay().dim);
            }
        }
        if sheet.is_some() && self.sch.tool() == SchTool::Probe {
            if tools_here {
                probe_ui(ui, doc, pane, &mut self.sim, self.status, view, &response, on_edit);
            }
        } else if sheet.is_some() && self.sch.is_placing() {
            if tools_here {
                let pixel = 1e6 / pane.canvas.camera.zoom;
                // Snaps to pins, wires and labels within a few screen points, like
                // routing does to copper; Alt: the grid only, Ctrl: nowhere.
                let tol = (8.0 * pixel) as Coord;
                let objects = pane.it.keys.objects();
                let world = hover_pos.map(|p| {
                    let [x, y] = pane.canvas.screen_to_world(p);
                    let raw = Point::mm(x, y);
                    self.sch.steer(raw, pixel);
                    let grid = pane.it.snap(raw);
                    if objects { self.sch.snap(doc, raw, grid, tol) } else { grid }
                });
                self.sch.hover(doc, world);
                if let Some(p) = world
                    && place_click
                    && !on_edit
                    && let Err(e) = self.sch.click(doc, p)
                {
                    *self.status = Some((e, Instant::now()));
                }
            }
            if response.hovered() || drop_here {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        } else if kind == ViewKind::Board && self.pcb.is_placing() {
            let world = hover_pos.map(|p| {
                let [x, y] = pane.canvas.screen_to_world(p);
                let raw = Point::mm(x, y);
                (raw, pane.it.snap(raw))
            });
            let tol = (8.0 / pane.canvas.camera.zoom * 1e6) as Coord;
            if let Some((raw, _)) = world {
                self.pcb.steer(raw, 1e6 / pane.canvas.camera.zoom);
            }
            let steps = pane.canvas.take_command_wheel();
            if let Some(w) = self.pcb.step_width(doc, steps) {
                pane.canvas.flash(format!("Width {}", units::fmt(w)));
            }
            self.pcb.keys = pane.it.keys;
            self.pcb.hover(doc, world, tol);
            if world.is_some() && place_click && !on_edit {
                // A second press soon after at the same spot: a double click, which adds
                // what the first click was refused.
                let (now, at) = ui.input(|i| (i.time, i.pointer.interact_pos()));
                let opts = ui.ctx().options(|o| o.input_options);
                self.pcb.again = matches!((pane.last_press, at), (Some((t, q)), Some(p))
                    if now - t < opts.max_double_click_delay && q.distance(p) <= opts.max_click_dist);
                pane.last_press = at.map(|p| (now, p));
                if let Err(e) = self.pcb.click(doc) {
                    *self.status = Some((e, Instant::now()));
                }
            }
            if response.hovered() || drop_here {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        } else {
            // A paste carried on another sheet moves here when the pointer does.
            if response.hovered()
                && kind == ViewKind::Schematic
                && let Some((from, clip)) = self.carry_clip.clone()
                && from != view
                && from.kind() == ViewKind::Schematic
                && self.panes.get(from).it.is_carrying()
            {
                self.panes.get(from).it.key(&mut doc.target(from), KeyAction::Escape);
                let pane = self.panes.get(view);
                let pointer = pane.canvas.cursor_world.map(|[x, y]| Point::mm(x, y));
                match paste_and_carry(doc, pane, view, clip.clone(), pointer) {
                    Ok(()) => {
                        *self.carry_clip = Some((view, clip));
                        *self.active = view;
                    }
                    Err(e) => *self.status = Some((e, Instant::now())),
                }
            }
            let pane = self.panes.get(view);
            let mut on_grip = false;
            if !on_edit {
                let (consumed, err) = corner_handles(ui, &response, pane, doc, kind == ViewKind::Board);
                on_grip = consumed;
                if let Some(e) = err {
                    *self.status = Some((e, Instant::now()));
                }
            }
            if sheet.is_some() && !on_edit && !on_grip && pane.it.is_idle() {
                let (consumed, err) = sim_controls_ui(ui, &response, pane, doc, &mut self.sim, view, self.deferred);
                on_grip = consumed;
                if let Some(e) = err {
                    *self.status = Some((e, Instant::now()));
                }
            }
            let engaged = !pane.it.is_idle();
            let carried_off = pane.it.is_carrying() && !response.hovered();
            if let Some(input) = canvas::pointer_input(ui, &response, &pane.canvas, engaged, pane.it.hover.is_some())
                && !carried_off
                && !on_edit
                && !on_grip
                && pane.pick.is_none()
            {
                pane.it.pointer(&mut doc.target(view), &input);
            }
            // Held still where several objects lie: a list of them to pick from.
            if pane.it.is_pressed() && pane.it.under.len() > 1 {
                let (held, pos) =
                    ui.input(|i| (i.pointer.press_start_time().map(|t| i.time - t), i.pointer.press_origin()));
                if let (Some(held), Some(pos)) = (held, pos) {
                    if held >= LONG_PRESS {
                        if let Some(at) = pane.it.take_press() {
                            let items = pane.it.under.iter().map(|&id| (id, view::describe::name(doc, id))).collect();
                            pane.pick = Some(PickMenu { at, pos, items });
                        }
                    } else {
                        ui.ctx().request_repaint_after(Duration::from_secs_f64(LONG_PRESS - held));
                    }
                }
            }
            pick_menu(ui, pane, doc, view);
            // Double-clicking a text edits it; a sheet symbol opens the sheet; on a wire
            // or track it selects the whole chain.
            if response.double_clicked() && !on_edit && !on_grip {
                let on = pane.it.clicked_on(2);
                let edits = match (on, pointer) {
                    (Some(h), Some(p)) => doc.begin_text_edit(view, h, p),
                    _ => false,
                };
                if edits {
                    pane.it.key(&mut doc.target(view), KeyAction::Escape);
                } else if let Some(ObjectId::Sheet(s)) = on {
                    self.deferred.push(Deferred::EnterSheet(s));
                } else {
                    let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                    pane.it.double_click(&mut doc.target(view), add);
                }
            }
            // A triple click on a wire or track selects everything connected to it.
            if response.triple_clicked() && !on_edit && !on_grip {
                let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                pane.it.triple_click(&mut doc.target(view), add);
            }
            // A right click selects what is under the pointer (unless it is selected
            // already) and opens the context menu.
            if response.secondary_clicked() && pane.it.is_idle() {
                if let Some(h) = pane.it.hover
                    && !pane.it.selection.contains(&h)
                {
                    pane.it.set_selection(&mut doc.target(view), vec![h]);
                } else if pane.it.hover.is_none() {
                    pane.it.set_selection(&mut doc.target(view), Vec::new());
                }
            }
            let selected = !pane.it.selection.is_empty();
            let movable = sheet.is_some_and(|s| !movable_ids(doc.project(), &pane.it.selection, s).is_empty());
            let rect = kind == ViewKind::Board
                && pane
                    .it
                    .selection
                    .iter()
                    .any(|&id| doc.project().get(id).is_some_and(|o| view::handles::rect_to_polygon(&o).is_some()));
            let kind = if sheet.is_some() { menu::CanvasKind::Schematic } else { menu::CanvasKind::Board };
            let entries = menu::canvas_menu(self.keymap, kind, selected, movable, rect, false);
            // One part (or its text) selected on a sheet.
            let component = match pane.it.selection.as_slice() {
                [id @ (ObjectId::Symbol(_) | ObjectId::SymbolField(_))] if sheet.is_some() => {
                    let sch = &doc.project().schematic;
                    let symbol = match *id {
                        ObjectId::SymbolField(f) => sch.fields.get(f).map(|f| f.symbol),
                        ObjectId::Symbol(s) => Some(s),
                        _ => None,
                    };
                    symbol.and_then(|s| sch.symbols.get(s)).and_then(|s| sch.components.get(s.component))
                }
                _ => None,
            };
            // Its values can be tuned: "Tune R1".
            let tune = component
                .filter(|c| !sim::tune::tunable_of(doc.project(), c).is_empty())
                .map(|c| (c.id, c.refdes.clone()));
            // Some of its units aren't placed: "Place remaining units" (U1-D, U1-E).
            let remaining = component.and_then(|c| {
                let project = doc.project();
                let units = editor_core::erc::unplaced(project, c.id);
                let part = project.library.parts.get(c.part)?;
                let names: Vec<String> = units.iter().map(|&u| part.unit_reference(&c.refdes, u)).collect();
                (!names.is_empty()).then(|| (c.id, names.join(", ")))
            });
            response.context_menu(|ui| {
                if let Some(menu::Cmd::Action(a)) = menu::entries_menu_ui(ui, &entries) {
                    self.deferred.push(Deferred::Action(a));
                }
                if remaining.is_some() || tune.is_some() {
                    ui.separator();
                }
                if let Some((c, names)) = &remaining
                    && ui
                        .button("Place remaining units")
                        .on_hover_text(format!("Place {names}, one per click"))
                        .clicked()
                {
                    self.deferred.push(Deferred::PlaceRemaining(*c));
                    ui.close();
                }
                if let Some((c, refdes)) = &tune
                    && ui
                        .button(format!("Tune {refdes}"))
                        .on_hover_text("Try its values in the Simulation tab's tuner")
                        .clicked()
                {
                    self.deferred.push(Deferred::Tune(*c));
                    ui.close();
                }
            });
            if pane.it.is_dragging() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if pane.it.hover.is_some() && response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if let Some((r, crossing)) = pane.it.box_rect() {
                canvas::draw_box(ui, &pane.canvas, response.rect, r, crossing);
            }
            if pane.it.is_idle()
                && response.hovered()
                && !on_edit
                && !on_grip
                && !ui.input(|i| i.pointer.any_down())
                && !egui::Popup::is_any_open(ui.ctx())
                && let Some(p) = pointer
            {
                let tol = (4.0 / pane.canvas.camera.zoom * 1e6) as Coord;
                let found = view::findings::at(doc, view, p, tol, pane.it.hover);
                findings_tip(ui, &found);
            }
        }
        if on_edit && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if tools_here && let Some(ghosts) = self.sch.take_preview() {
            let (project, v) = doc.project_and_view(view);
            v.set_preview(project, &ghosts);
        }
        if kind == ViewKind::Board && self.pcb.tool() == PcbTool::Measure {
            let canvas = &self.panes.get(view).canvas;
            if self.pcb.settings.clearance {
                let (project, copper) = (doc.project(), doc.copper());
                let shapes = |f| editor_core::clearance::geometry(project, copper, f);
                let picked: Vec<_> = self.pcb.clearance.picked().flat_map(shapes).collect();
                let hover: Vec<_> = self.pcb.clearance.hover.into_iter().flat_map(shapes).collect();
                canvas::draw_clearance(ui, canvas, response.rect, &picked, &hover, self.pcb.gap.as_ref());
            } else {
                canvas::draw_measure(ui, canvas, response.rect, &self.pcb.measure);
            }
        }
        if kind == ViewKind::Board
            && let Some(ghosts) = self.pcb.take_preview(doc)
        {
            let (project, v) = doc.project_and_view(ViewId::Board);
            v.set_board_preview(project, &ghosts);
        }
        if !self.panes.get(view).it.is_idle() {
            ui.ctx().request_repaint();
        }
    }

    fn tab_of(tiles: &Tiles<Tab>, tile: TileId) -> Option<Tab> {
        match tiles.get(tile) {
            Some(Tile::Pane(tab)) => Some(*tab),
            _ => None,
        }
    }

    /// The library of an item tab.
    fn lib_of(&self, tab: u64) -> Option<LibraryRef<'_>> {
        std::iter::once(&self.project)
            .chain(self.libraries.iter())
            .find(|l| l.ui.tab(tab).is_some())
            .map(|l| l.as_ref())
    }

    fn lib_of_mut(&mut self, tab: u64) -> Option<&mut LibraryEditor<'a>> {
        std::iter::once(&mut self.project).chain(self.libraries.iter_mut()).find(|l| l.ui.tab(tab).is_some())
    }

    /// An item tab's icon: what it shows.
    fn item_icon(&self, tab: u64) -> Icon {
        let Some(l) = self.lib_of(tab) else { return Icon::Library };
        match l.tab(tab).map(|t| t.open) {
            Some(Open::Item(Item::Symbol(_))) => Icon::Symbol,
            Some(Open::Item(Item::Footprint(_))) => Icon::Footprint,
            Some(Open::Part(p)) if l.lib.library().parts.get(p).is_some_and(Part::is_board_part) => Icon::BoardPart,
            _ => Icon::Part,
        }
    }
}

impl Behavior<Tab> for TreeBehavior<'_> {
    fn tab_title_for_pane(&mut self, tab: &Tab) -> WidgetText {
        match tab {
            Tab::View(view) => PcbApp::view_title(self.project.lib.doc.project(), *view).into(),
            Tab::Item(id) => {
                let Some((l, t)) = self.lib_of(*id).and_then(|l| Some((l, l.tab(*id)?))) else {
                    return "".into();
                };
                let name = l.item_name(t.open).unwrap_or_default();
                let dot = if l.lib.is_modified() && !l.is_project() { " •" } else { "" };
                let text = RichText::new(format!("{name}{dot}"));
                if t.preview { text.italics().into() } else { text.into() }
            }
            Tab::Gerber => "Gerber".into(),
            Tab::Simulation(a) => {
                let setup = &self.project.lib.doc.project().schematic.simulation;
                let name = setup.analyses.iter().find(|x| x.id == *a).map_or("", |x| x.name.as_str());
                let text = RichText::new(name);
                if self.sim.state.preview == Some(*a) { text.italics().into() } else { text.into() }
            }
        }
    }

    fn pane_ui(&mut self, ui: &mut egui::Ui, _tile_id: TileId, tab: &mut Tab) -> UiResponse {
        match *tab {
            Tab::View(view) => self.view_ui(ui, view),
            Tab::Item(id) => {
                let keymap = self.keymap;
                let Some(mut ed) = self.lib_of_mut(id).and_then(|l| l.editor(id)) else { return UiResponse::None };
                let before = ed.lib.doc.revision;
                let pressed = ed.center_ui(ui, keymap);
                // An edit made in a preview tab keeps it.
                if ed.lib.doc.revision != before {
                    ed.tab.preview = false;
                }
                let (picked, navigate) = (ed.tab.picked.take(), ed.tab.navigate.take());
                if pressed || picked.is_some() {
                    *self.focus = Focus::Item(id);
                }
                if let Some(a) = picked {
                    self.deferred.push(Deferred::Action(a));
                }
                if let Some(open) = navigate {
                    self.deferred.push(Deferred::Navigate(id, open));
                }
            }
            Tab::Gerber => {
                if let Some(act) = outputs::gerber_ui(ui, self.gerber, self.gerber_outdated, self.keymap) {
                    self.deferred.push(Deferred::Gerber(act));
                }
            }
            Tab::Simulation(a) => {
                // A press anywhere in the tab makes its simulation the current one.
                if ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.any_pressed()) {
                    self.deferred.push(Deferred::Plot(PlotAct::Focus(a)));
                }
                // All of it in the Simulation theme: the canvas colours, the chrome colours
                // (`theme`) and egui's widgets.
                let _theme = view::style::scope(view::style::Editor::Simulation);
                ui.style_mut().visuals = theme::visuals();
                let act =
                    ui.push_id(a, |ui| crate::plot_ui::ui(ui, &mut self.sim, &self.project.lib.doc, a, self.keymap));
                if let Some(act) = act.inner {
                    self.deferred.push(Deferred::Plot(act));
                }
            }
        }
        UiResponse::None
    }

    fn on_tab_button(&mut self, tiles: &mut Tiles<Tab>, tile_id: TileId, response: egui::Response) -> egui::Response {
        if response.clicked() || response.drag_started() || response.double_clicked() {
            match Self::tab_of(tiles, tile_id) {
                Some(Tab::Item(id)) => {
                    *self.focus = Focus::Item(id);
                    // A double click keeps a preview tab.
                    if response.double_clicked()
                        && let Some(t) = self.lib_of_mut(id).and_then(|l| l.ui.tab_mut(id))
                    {
                        t.preview = false;
                    }
                }
                Some(Tab::View(view)) => {
                    *self.active = view;
                    *self.focus = Focus::Project;
                }
                Some(Tab::Gerber) => {
                    *self.focus = Focus::Gerber;
                }
                Some(Tab::Simulation(a)) => {
                    *self.focus = Focus::Simulation(a);
                    self.sim.state.current = Some(a);
                    // A double click keeps a preview tab.
                    if response.double_clicked() && self.sim.state.preview == Some(a) {
                        self.sim.state.preview = None;
                    }
                }
                None => {}
            }
        }
        response
    }

    fn is_tab_closable(&self, _tiles: &Tiles<Tab>, _tile_id: TileId) -> bool {
        true
    }

    fn on_tab_close(&mut self, tiles: &mut Tiles<Tab>, tile_id: TileId) -> bool {
        // Closed by the app (libraries after asking about unsaved changes).
        if let Some(tab) = Self::tab_of(tiles, tile_id) {
            self.deferred.push(Deferred::Close(tab));
        }
        false
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions { all_panes_must_have_tabs: true, ..Default::default() }
    }

    fn gap_width(&self, _style: &egui::Style) -> f32 {
        f32::from(theme::GAP)
    }

    fn resize_stroke(&self, style: &egui::Style, state: egui_tiles::ResizeState) -> egui::Stroke {
        match state {
            // The gap shows the window background.
            egui_tiles::ResizeState::Idle => egui::Stroke::NONE,
            egui_tiles::ResizeState::Hovering => egui::Stroke::new(2.0, style.visuals.widgets.hovered.bg_fill),
            egui_tiles::ResizeState::Dragging => egui::Stroke::new(2.0, theme::accent()),
        }
    }

    fn tab_bar_height(&self, _style: &egui::Style) -> f32 {
        theme::TITLE_ROW_HEIGHT
    }

    fn tab_bar_color(&self, _visuals: &egui::Visuals) -> egui::Color32 {
        theme::panel_header()
    }

    fn tab_bar_hline_stroke(&self, _visuals: &egui::Visuals) -> egui::Stroke {
        egui::Stroke::new(1.0, theme::border())
    }

    fn paint_on_top_of_tile(&self, painter: &egui::Painter, _style: &egui::Style, tile_id: TileId, rect: egui::Rect) {
        if self.tab_groups.contains(&tile_id) {
            theme::round_corners(painter, rect);
        }
    }

    /// Tabs as rounded pills (the active one filled, others on hover).
    fn tab_ui(
        &mut self,
        tiles: &mut Tiles<Tab>,
        ui: &mut egui::Ui,
        id: egui::Id,
        tile_id: TileId,
        state: &egui_tiles::TabState,
    ) -> egui::Response {
        let text = self.tab_title_for_tile(tiles, tile_id);
        let font_id = egui::FontId::proportional(theme::TITLE_SIZE);
        let galley = text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, font_id);
        let margin = 10.0;
        let close = 14.0;
        // An icon in the colour of what the tab shows: schematic wires, copper, libraries.
        let icon = match Self::tab_of(tiles, tile_id) {
            Some(Tab::View(ViewId::Sheet(_))) => Icon::Schematic,
            Some(Tab::View(ViewId::Board)) => Icon::Board,
            Some(Tab::Gerber) => Icon::Layers,
            Some(Tab::Simulation(a)) => {
                let setup = &self.project.lib.doc.project().schematic.simulation;
                setup
                    .analyses
                    .iter()
                    .find(|x| x.id == a)
                    .map_or(Icon::Simulation, |x| project_panel::kind_icon(&x.kind))
            }
            Some(Tab::Item(id)) => self.item_icon(id),
            None => Icon::Library,
        };
        let icon_color = match icon {
            Icon::Layers => project_panel::icon_color(Icon::Board),
            i => project_panel::icon_color(i),
        };
        let icon_size = 15.0;
        let icon_gap = 6.0;
        let width = icon_size
            + icon_gap
            + galley.size().x
            + theme::BOLD
            + 2.0 * margin
            + if state.closable { close + 4.0 } else { 0.0 };
        let (_, rect) = ui.allocate_space(egui::vec2(width + 4.0, ui.available_height()));
        let pill = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 4.0, rect.top() + 4.0),
            egui::pos2(rect.right(), rect.bottom() - 4.0),
        );
        let mut response =
            ui.interact(pill, id, egui::Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Default);
        if let Some(Tab::Item(tab)) = Self::tab_of(tiles, tile_id)
            && let Some(l) = self.lib_of(tab)
        {
            let preview = l.tab(tab).is_some_and(|t| t.preview);
            let tip = if preview { format!("{}\nPreview — double-click to keep open", l.title()) } else { l.title() };
            response = response.on_hover_text(tip);
        }
        if let Some(Tab::Simulation(a)) = Self::tab_of(tiles, tile_id)
            && self.sim.state.preview == Some(a)
        {
            response = response.on_hover_text("Preview — double-click to keep open");
        }
        if ui.is_rect_visible(rect) && !state.is_being_dragged {
            let v = ui.visuals();
            // The active tab in the content's colour, on the bar's title-row shade.
            let fill = if state.active {
                theme::panel()
            } else if response.hovered() {
                v.widgets.inactive.weak_bg_fill.gamma_multiply(0.5)
            } else {
                egui::Color32::TRANSPARENT
            };
            ui.painter().rect_filled(pill, 6, fill);
            let color = if state.active { v.strong_text_color() } else { theme::text_dim() };
            let icon_color = if state.active { icon_color } else { icon_color.gamma_multiply(0.6) };
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(pill.left() + margin + icon_size / 2.0, pill.center().y),
                egui::vec2(icon_size, icon_size),
            );
            icons::paint(ui.painter(), icon_rect, icon, icon_color);
            let pos = egui::pos2(icon_rect.right() + icon_gap, pill.center().y - galley.size().y / 2.0);
            // The active tab's title bold (faked like `theme::bold_label`).
            let smear: &[f32] = if state.active { &[0.0, theme::BOLD / 2.0, theme::BOLD] } else { &[0.0] };
            for &dx in smear {
                ui.painter().galley(pos + egui::vec2(dx, 0.0), galley.clone(), color);
            }
            if state.closable {
                let r = egui::Rect::from_center_size(
                    egui::pos2(pill.right() - margin - close / 2.0 + 2.0, pill.center().y),
                    egui::vec2(close, close),
                );
                let close_id = ui.auto_id_with(("tab_close", tile_id));
                let c = ui.interact(r, close_id, egui::Sense::click()).on_hover_cursor(egui::CursorIcon::Default);
                if c.hovered() {
                    ui.painter().rect_filled(r, 4, v.widgets.hovered.weak_bg_fill);
                }
                let x = r.shrink(4.0);
                let stroke =
                    egui::Stroke::new(1.2, if c.hovered() { v.strong_text_color() } else { theme::text_dim() });
                ui.painter().line_segment([x.left_top(), x.right_bottom()], stroke);
                ui.painter().line_segment([x.right_top(), x.left_bottom()], stroke);
                if (c.clicked() || response.clicked_by(egui::PointerButton::Middle))
                    && self.on_tab_close(tiles, tile_id)
                {
                    tiles.remove(tile_id);
                }
            }
        }
        self.on_tab_button(tiles, tile_id, response)
    }
}

impl eframe::App for PcbApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::window_bg().to_normalized_gamma_f32()
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(target_os = "macos")]
        for picked in self.native_menu.picked() {
            match picked {
                crate::native_menu::Picked::Key(s) => raw.events.push(s.event()),
                crate::native_menu::Picked::Cmd(cmd) => self.menu_cmds.push(cmd),
            }
        }
        let sheet = self.sheet_view();
        // A `run` step waits for the simulation.
        let simulating = self.session.sim.session.running().is_some();
        if let Some(script) = &mut self.script
            && !(simulating && script.waits_for_run())
        {
            let panes = &self.panes;
            let view = if script.view() == ViewKind::Board { ViewId::Board } else { sheet };
            raw.events.extend(
                script.events(|_, w| panes.find(view).map(|p| p.canvas.world_to_screen(w)).unwrap_or_default()),
            );
        }
        self.pointer_filter.filter(raw);
    }

    fn on_exit(&mut self) {
        // Quitting cleanly: changes were saved or discarded.
        if let Some(slot) = self.recovery.take() {
            slot.close();
        }
        if self.screenshot.is_some() || self.script.is_some() {
            return;
        }
        self.save_workspace();
        // This window closed last (so far): its project opens at the next start.
        self.settings.last_project = self.doc().path.clone();
        if let Err(e) = self.settings.save_changes_always(&mut self.settings_base, &["last_project"]) {
            log::warn!("settings not saved: {e}");
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_close(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // What the last frame changed, stored (the browser has no quitting app).
        #[cfg(target_arch = "wasm32")]
        {
            let unsaved = self.doc().is_modified() || self.libs().any(|l| l.lib.is_modified());
            crate::web::after_frame(unsaved, || self.save_workspace());
            // Uploads land, and a drop goes to the panel (if it's there to take it).
            self.files.receive(self.dock.is_open(Panel::Files));
        }
        self.track_window(&ctx);
        canvas::set_crosshair(self.settings.crosshair);
        self.sync_tool_memory();
        self.sync_libraries();
        self.file_dialog_answer();
        self.keep_recovery_copy(&ctx);
        // The name dialog takes the keys while it is open.
        self.paste_text = ctx.input(|i| {
            i.events.iter().find_map(|e| if let egui::Event::Paste(t) = e { Some(t.clone()) } else { None })
        });
        let modal =
            self.name_prompt.is_some() || self.sheet_picker.is_some() || self.about.is_some() || self.ask.is_some();
        if !modal && !ctx.egui_wants_keyboard_input() && self.editing_doc().is_some() {
            self.text_edit_input(&ctx);
        }
        if !self.record_shortcut(&ctx) && !modal {
            for action in self.keymap.triggered(&ctx, self.context()) {
                self.run_action(action);
            }
        }
        for cmd in std::mem::take(&mut self.menu_cmds) {
            self.run_menu_cmd(&ctx, cmd);
        }
        if let Some(text) = self.copy_out.take() {
            ctx.copy_text(text);
        }
        // The export folder: scanned when the project folder changes and when the window
        // gets focus back (files may have changed outside).
        let focused = ctx.input(|i| i.focused);
        if self.outputs_scanned.as_ref() != Some(&self.doc().path) || (focused && !self.window_focused) {
            self.refresh_outputs();
        }
        self.window_focused = focused;
        self.outputs_outdated = self.outputs.outdated(&self.session.project.doc, self.busy());

        let gap = theme::GAP;
        let bar = |m: egui::Margin| egui::Frame::NONE.fill(theme::window_bg()).inner_margin(m);
        self.main_menu(ui, frame, gap);
        egui::Panel::bottom("status")
            .frame(bar(egui::Margin { left: 10, right: 10, top: 4, bottom: 4 }))
            .show_separator_line(false)
            .show(ui, |ui| self.status_bar(ui));
        self.dock_bar(ui, Side::Left);
        self.dock_bar(ui, Side::Right);
        self.dock_drag_ui(&ctx);
        self.dock_panel(ui, Side::Left);
        self.dock_panel(ui, Side::Right);
        self.dock_panel(ui, Side::Bottom);

        self.hovered = None;
        // Set again by whatever hovers a probe target this frame (the Probe tool, a table).
        self.sim.hover = None;
        let sim_shown = self.dock.is_open(Panel::Simulation) || self.sim_tab_open();
        let central = egui::Frame::NONE.fill(theme::window_bg()).inner_margin(egui::Margin {
            left: gap,
            right: gap,
            ..Default::default()
        });
        let tab_groups: Vec<TileId> = self
            .tree
            .tiles
            .iter()
            .filter(|(_, t)| matches!(t, Tile::Container(Container::Tabs(_))))
            .map(|(&id, _)| id)
            .collect();
        if let Some(d) = &mut self.part_drag {
            d.over = None;
        }
        egui::CentralPanel::default().frame(central).show(ui, |ui| {
            let mut behavior = TreeBehavior {
                tab_groups,
                project: LibraryEditor { lib: &mut self.session.project, ui: &mut self.project_tabs },
                panes: &mut self.panes,
                libraries: library::editors(&mut self.session.libraries, &mut self.lib_tabs),
                active: &mut self.active,
                focus: &mut self.focus,
                carry_clip: &mut self.carry_clip,
                part_drag: &mut self.part_drag,
                hovered: &mut self.hovered,
                deferred: &mut self.deferred,
                sch: &mut self.sch,
                pcb: &mut self.pcb,
                status: &mut self.status,
                keymap: &self.keymap,
                gerber: &mut self.gerber,
                gerber_outdated: self.outputs_outdated,
                sim: SimUi::of(&mut self.session.sim, &mut self.sim),
                sim_shown,
            };
            if self.tree.root.is_none() {
                let shortcut = self.keymap.menu_text(ui.ctx(), Action::PanelProject);
                ui.centered_and_justified(|ui| {
                    ui.colored_label(
                        theme::text_dim(),
                        format!("Double-click a sheet or the PCB in the Project panel ({shortcut}) to open it"),
                    );
                });
            } else {
                self.tree.ui(&mut behavior, ui);
            }
        });
        self.follow_visible_tabs();
        self.update_part_drag(ui.ctx());
        // The status bar and the settings change the display unit.
        if units::unit() != self.settings.unit {
            self.settings.unit = units::unit();
            self.round_grids();
            self.save_settings();
        }
        if let Some(kind) = self.script.as_mut().and_then(Script::take_switch) {
            let view = if kind == ViewKind::Board { ViewId::Board } else { self.doc().root() };
            self.show_view(view);
        }
        for d in std::mem::take(&mut self.deferred) {
            match d {
                Deferred::EnterSheet(sheet) => self.show_view(ViewId::Sheet(sheet)),
                Deferred::Close(Tab::Item(id)) => self.close_item_tab(id),
                Deferred::Navigate(from, open) => {
                    if let Some(key) = self.lib_of_tab(from).map(|l| l.key) {
                        self.open_item(key, open, false, true);
                    }
                }
                Deferred::Close(Tab::View(view)) => self.close_view(view),
                Deferred::Close(Tab::Gerber) => {
                    if let Some(tile) = self.tree.tiles.find_pane(&Tab::Gerber) {
                        self.tree.remove_recursively(tile);
                    }
                }
                Deferred::Gerber(GerberAct::Reexport) => self.export_gerber(),
                Deferred::Gerber(GerberAct::Focus) => self.focus = Focus::Gerber,
                Deferred::Close(Tab::Simulation(a)) => {
                    if let Some(tile) = self.tree.tiles.find_pane(&Tab::Simulation(a)) {
                        self.tree.remove_recursively(tile);
                    }
                    if self.sim.preview == Some(a) {
                        self.sim.preview = None;
                    }
                    self.follow_visible_tabs();
                }
                Deferred::Plot(PlotAct::Focus(a)) => {
                    self.focus = Focus::Simulation(a);
                    self.sim.current = Some(a);
                }
                Deferred::Plot(PlotAct::Run(id)) => self.run_simulation(Some(id)),
                Deferred::Plot(PlotAct::RemoveProbe(analysis, i)) => {
                    if let Err(e) = SimPanel::remove_probe(self.doc_mut(), analysis, i) {
                        self.set_status(e);
                    }
                }
                Deferred::Plot(PlotAct::SetLogic(analysis, i, on)) => {
                    if let Err(e) = SimPanel::set_probe_logic(self.doc_mut(), analysis, i, on) {
                        self.set_status(e);
                    }
                }
                Deferred::Plot(PlotAct::SetTune(rows)) => self.set_tune_rows(rows),
                Deferred::Plot(PlotAct::TuneRun) => {
                    let engine = self.settings.engine();
                    SimUi::of(&mut self.session.sim, &mut self.sim).tune_run(&mut self.session.project.doc, &engine);
                }
                Deferred::Plot(PlotAct::ApplyTune(param)) => self.apply_tune(param),
                Deferred::Tune(component) => self.tune_component(component),
                Deferred::PlaceRemaining(component) => {
                    self.set_sch_tool(SchTool::Place);
                    self.sch.place_remaining(self.session.project.doc.project(), component);
                }
                Deferred::Action(a) => self.run_action(a),
                Deferred::PickImage { board } => self.pick_image(board),
            }
        }
        let overlay = SimUi::of(&mut self.session.sim, &mut self.sim).overlay(&self.session.project.doc, sim_shown);
        self.session.project.doc.set_sim_overlay(overlay);
        self.maintain_item_tabs();
        if let ViewId::Sheet(s) = self.active {
            self.last_sheet = Some(s);
        }
        let message = self.all_libs_mut().find_map(|l| l.ui.message.take());
        if let Some(m) = message {
            self.set_status(m);
        }
        let save_copy = self.libs_mut().into_iter().find_map(|l| std::mem::take(&mut l.ui.save_copy).then_some(l.key));
        if let Some(key) = save_copy {
            self.save_library(key, true, None);
        }

        // Agent requests are answered between user interactions.
        if !self.busy() {
            let jobs = self.agent.process(
                &ctx,
                &mut self.session,
                &mut self.panes,
                &mut self.kicad_libs,
                #[cfg(not(target_arch = "wasm32"))]
                &self.lcsc,
                (&mut self.sim, self.settings.engine()),
            );
            for job in jobs {
                match job {
                    Job::Kicad(job, reply) => {
                        let result = self.agent_kicad_import(job).map(mcp::Reply::Json);
                        let _ = reply.send(result);
                    }
                    Job::ReplaceProject(import, reply) => {
                        self.agent_replace_project(*import, reply);
                    }
                }
            }
            self.sync_libraries();
        }
        self.agent.poll_answers(&ctx);

        // Junction dots and unconnected pins follow the schematic.
        // Drags in the Project Library's editors count: they change the project.
        // So does routing with shove: every step edits the board.
        let busy = self.panes.iter().any(|p| !p.it.is_idle())
            || self.project_tabs.tabs.iter().any(ItemTab::busy)
            || self.pcb.wants_route_preview();
        if self.session.project.doc.update_connectivity(busy) {
            self.probe_key = None;
            ctx.request_repaint();
        }

        self.sync_selection();
        self.update_highlights();

        // Model changed (any source): drop stale selections, refresh highlights.
        if self.doc().revision != self.revision {
            self.revision = self.doc().revision;
            self.close_missing_sheets();
            self.close_deleted_analyses();
            for pane in self.panes.iter_mut() {
                pane.it.refresh(&mut self.session.project.doc.target(pane.view));
            }
        }
        if let Some(name) = self.script.as_mut().and_then(Script::take_run) {
            let setup = &self.doc().project().schematic.simulation;
            // No name: the current simulation, else the first.
            let id = match name.as_str() {
                "" => self.sim.current(setup).or(setup.analyses.first()),
                _ => setup.analyses.iter().find(|a| a.name == name),
            }
            .map(|a| a.id);
            if id.is_none() && !name.is_empty() {
                eprintln!("script: no analysis {name:?}");
            }
            self.run_simulation(id);
        }
        let polled = SimUi::of(&mut self.session.sim, &mut self.sim).poll(&self.session.project.doc);
        if let Some(Err(m)) = polled {
            self.set_status(m);
        }
        let engine = self.settings.engine();
        if let Some(done) = self.session.sim.next_in_queue(&mut self.session.project.doc, &engine) {
            self.set_status(done);
        }
        // The tree's outdated marks (at most once a second; not while dragging).
        let marks = self.sim_tab_open()
            || self.dock.is_open(Panel::Simulation)
            || (self.dock.is_open(Panel::Project) && self.project_tree.state.is_expanded(NodeId::Simulations));
        if marks && !self.busy() && self.doc().is_connectivity_current() {
            self.session.sim.check_stale(&self.session.project.doc);
        }
        // A tuned value changed while the last run went: run it with the newest.
        if self.sim.tune_pending && self.session.sim.session.running().is_none() {
            let engine = self.settings.engine();
            SimUi::of(&mut self.session.sim, &mut self.sim).tune_run(&mut self.session.project.doc, &engine);
        }
        if self.session.sim.session.running().is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        SimUi::of(&mut self.session.sim, &mut self.sim).window_ui(&ctx, &self.session.project.doc);
        self.update_dock(&ctx);
        self.name_prompt_ui(&ctx);
        self.sheet_picker_ui(&ctx);
        self.rename_ui(&ctx);
        self.settings_window(&ctx);
        self.import_report_ui(&ctx);
        self.recovery_ui(&ctx);
        self.ask_ui(&ctx);
        if let Some(about) = &mut self.about
            && !about.ui(&ctx)
        {
            self.about = None;
        }
        let libs: Vec<(u64, String)> = self.libs().map(|l| (l.key, l.lib.name().to_string())).collect();
        if let Some(result) = self.kicad_libs.poll() {
            self.agent.kicad_downloaded(&result);
        }
        // An agent's LCSC import whose parts are fetched: inserted and answered.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(done) = self.agent.lcsc_fetched(&ctx) {
            self.lcsc_done(done);
        }
        match KicadUi::of(&mut self.kicad_libs, &mut self.kicad).ui(&ctx, &libs) {
            Some(ImportAction::Import(target, req)) => self.run_kicad_import(target, req),
            #[cfg(not(target_arch = "wasm32"))]
            Some(ImportAction::Lcsc(done)) => self.lcsc_done(done),
            Some(ImportAction::Settings) => {
                self.settings_win.show(Some(SettingsPage::Libraries), &mut self.settings);
            }
            None => {}
        }
        self.update_title(&ctx);
        self.screenshot_tick(&ctx);
    }
}

/// LCSC's parts as a source, keeping fetched parts in the settings' cache folder.
#[cfg(not(target_arch = "wasm32"))]
fn lcsc_service(settings: &Settings) -> std::sync::Arc<session::lcsc::Lcsc> {
    let default = || crate::settings::default_library_cache().unwrap_or_else(std::env::temp_dir).join("lcsc");
    let cache = settings.lcsc_cache().unwrap_or_else(default);
    std::sync::Arc::new(session::lcsc::Lcsc::new(easyeda::api::Client::default(), cache))
}

/// What a KiCad project import reported, for its window.
/// Result of a KiCad project or parts import, shown in a dialog.
struct ImportReport {
    title: String,
    /// One line on what was imported (parts import).
    summary: Option<String>,
    /// Requested items that failed.
    errors: Vec<String>,
    report: kicad::Report,
    /// The report of an export (else of an import).
    export: bool,
}

impl ImportReport {
    fn new(path: &std::path::Path, report: kicad::Report) -> Self {
        let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        ImportReport { title: format!("Imported {name}"), summary: None, errors: Vec::new(), report, export: false }
    }

    /// The result of importing parts into library `target`.
    fn parts(source: &str, imported: &kicad::Imported, target: &str, added: usize, replaced: usize) -> Self {
        let summary = format!(
            "{} part(s), {} symbol(s), {} footprint(s) into {target}: {added} added, {replaced} updated.",
            imported.parts.len(),
            imported.symbols.len(),
            imported.footprints.len()
        );
        ImportReport {
            title: format!("Imported {source} parts"),
            summary: Some(summary),
            errors: imported.errors.clone(),
            report: kicad::Report { notes: imported.warnings.clone(), ..Default::default() },
            export: false,
        }
    }

    fn failed(source: &str, error: String) -> Self {
        ImportReport {
            title: format!("{source} import failed"),
            summary: None,
            errors: vec![error],
            report: kicad::Report::default(),
            export: false,
        }
    }
}

/// A sheet's node in the Project panel, with its sub-sheets (by name) below it.
fn sheet_node(p: &Project, id: Id) -> TreeNode {
    use project_panel::Info;
    let s = &p.schematic;
    let root = s.sheets.get(id).is_none_or(|sh| sh.is_root());
    let mut components: Vec<Id> = s.symbols.iter().filter(|y| y.sheet == id).map(|y| y.component).collect();
    components.sort();
    components.dedup();
    let info = Info {
        detail: if components.is_empty() { String::new() } else { project_panel::count(components.len(), "component") },
        tip: if root { "The root sheet".into() } else { s.display_path(id) },
        editable: !root,
        ..Info::icon(Icon::Schematic)
    };
    let mut children: Vec<&model::Sheet> = s.children(id).collect();
    children.sort_by(|a, b| model::natural_cmp(&a.name, &b.name));
    let label =
        if root { "Schematic".to_string() } else { s.sheets.get(id).map_or(String::new(), |sh| sh.name.clone()) };
    TreeNode::new(NodeId::Sheet(id), label, info)
        .with_children(children.into_iter().map(|c| sheet_node(p, c.id)).collect())
}

/// An example project. The LED demo gets a demo library file (written to the temp
/// folder) in its External Libraries.
/// A new project nobody worked on: opening one replaces it without asking where.
fn is_blank(doc: &Document) -> bool {
    let p = doc.project();
    doc.path.is_none()
        && !doc.is_modified()
        && p.name == UNTITLED
        && p.schematic.symbols.is_empty()
        && p.schematic.wires.is_empty()
        && p.schematic.labels.is_empty()
        && p.board.footprints.is_empty()
        && p.board.tracks.is_empty()
        && p.board.graphics.is_empty()
        && p.board.texts.is_empty()
}

fn example_document(example: view::demo::Example) -> Document {
    let mut project = example.project();
    if example != view::demo::Example::Led {
        return Document::new(project);
    }
    let path = model::fs::temp_dir().join("pcb-designer-demo").join("Demo parts.pcblib");
    let written = model::fs::create_dir_all(path.parent().unwrap())
        .map_err(|e| e.to_string())
        .and_then(|()| model::io::save_library(&view::demo::demo_library(), &path).map_err(|e| e.to_string()));
    match written {
        Ok(()) => project.libraries.push(project_libs::absolute(&path)),
        Err(e) => log::warn!("demo library not written: {e}"),
    }
    Document::new(project)
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || matches!((model::fs::canonicalize(a), model::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// Schematic and board as tabs of one full-size area (schematic in front). Tabs can be
/// dragged apart to work side by side.
/// Add `tab` to a tab group: `group` if it is still in the tree, else the group of the
/// first open tab of `near`, else any tab group, else a new one (all tabs were closed).
fn insert_tab(tree: &mut Tree<Tab>, tab: Tab, group: Option<TileId>, near: &[Tab]) -> TileId {
    let tiles = &tree.tiles;
    let is_tabs = |id: TileId| matches!(tiles.get(id), Some(Tile::Container(Container::Tabs(_))));
    let in_tree = |id: TileId| tree.root == Some(id) || tiles.parent_of(id).is_some();
    let group = group
        .filter(|&g| is_tabs(g) && in_tree(g))
        .or_else(|| near.iter().find_map(|t| tiles.find_pane(t)).and_then(|t| tiles.parent_of(t)))
        .or_else(|| tiles.iter().find(|(id, _)| is_tabs(**id) && in_tree(**id)).map(|(id, _)| *id));
    let tile = tree.tiles.insert_pane(tab);
    match group {
        Some(g) => {
            if let Some(Tile::Container(c)) = tree.tiles.get_mut(g) {
                c.add_child(tile);
            }
        }
        None => {
            let g = tree.tiles.insert_tab_tile(vec![tile]);
            match tree.root.and_then(|r| tree.tiles.get_mut(r)) {
                Some(Tile::Container(c)) => c.add_child(g),
                _ => tree.root = Some(g),
            }
        }
    }
    tile
}

/// How many tabs a tab group has (0 if it isn't one).
fn tabs_count(tree: &Tree<Tab>, group: TileId) -> usize {
    match tree.tiles.get(group) {
        Some(Tile::Container(Container::Tabs(t))) => t.children.len(),
        _ => 0,
    }
}

/// Splits tab group `group` (showing `front`): it becomes a horizontal split of its
/// tabs, left, and a new group with `tab`, right. Returns the new tab's tile.
fn split_right(tree: &mut Tree<Tab>, group: TileId, front: TileId, tab: Tab) -> TileId {
    let children = match tree.tiles.get(group) {
        Some(Tile::Container(Container::Tabs(t))) => t.children.clone(),
        _ => Vec::new(),
    };
    let mut left = egui_tiles::Tabs::new(children);
    left.set_active(front);
    let left = tree.tiles.insert_new(Tile::Container(Container::Tabs(left)));
    let pane = tree.tiles.insert_pane(tab);
    let right = tree.tiles.insert_tab_tile(vec![pane]);
    tree.tiles
        .insert(group, Tile::Container(Container::new_linear(egui_tiles::LinearDir::Horizontal, vec![left, right])));
    pane
}

/// The root sheet and the PCB as tabs of one group.
fn default_tree(root: ViewId) -> Tree<Tab> {
    let mut tiles = Tiles::default();
    let sch = tiles.insert_pane(Tab::View(root));
    let pcb = tiles.insert_pane(Tab::View(ViewId::Board));
    let root = tiles.insert_tab_tile(vec![sch, pcb]);
    let mut tree = Tree::new(egui::Id::unique("main_tree"), root, tiles);
    tree.make_active(|id, _| id == sch);
    tree
}

/// The corner handles of the one selected zone, keepout or board drawing: drawn, and
/// dragged (one undo step per drag; Alt: no snapping, Shift: 0°/45°/90° to the next
/// corners). A double click on a corner deletes it. Returns whether the pointer input
/// went to a handle (the selection interaction skips it) and an error to show.
/// The switches' toggles and potentiometers' sliders on a sheet while simulating: a
/// click toggles a switch, a drag moves a wiper (runs follow it when they're quick),
/// ← / → step a hovered wiper by 1 % (Shift: 10 %). Each change is an undo step and
/// runs the simulation again. Returns whether it took the pointer, and an error.
fn sim_controls_ui(
    ui: &egui::Ui,
    response: &egui::Response,
    pane: &mut Pane,
    doc: &mut Document,
    sim: &mut SimUi,
    view: ViewId,
    deferred: &mut Vec<Deferred>,
) -> (bool, Option<String>) {
    let (pressed, down) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
    let pointer = response.hover_pos().or_else(|| ui.input(|i| i.pointer.latest_pos())).map(|p| {
        let [x, y] = pane.canvas.screen_to_world(p);
        Point::mm(x, y)
    });
    let mut set = |sim: &mut SimUi, doc: &mut Document, component, kind, v| {
        let err = sim.set_control(doc, component, kind, v).err();
        deferred.push(Deferred::Plot(PlotAct::TuneRun));
        err
    };
    // A slider being dragged: follow the pointer, write the position on release.
    if let Some((component, v)) = sim.runner.control_drag {
        if !down {
            return (true, set(sim, doc, component, SimControl::Position, v));
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let area = doc.view(view).sim_controls.iter().find(|a| a.component == component).cloned();
        if let (Some(area), Some(p)) = (area, pointer) {
            let nv = round_position(area.value_at(p));
            if nv != v {
                sim.runner.control_drag = Some((component, nv));
                if sim.tune_live(doc.project()) {
                    deferred.push(Deferred::Plot(PlotAct::TuneRun));
                }
            }
        }
        return (true, None);
    }
    if !response.hovered() {
        return (false, None);
    }
    let Some(p) = pointer else { return (false, None) };
    let Some(area) = doc.view(view).sim_control_at(p).cloned() else { return (false, None) };
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    let current = doc.sim_overlay().controls.iter().find(|c| c.component == area.component).map_or(0.0, |c| c.value);
    let mut err = None;
    match area.kind {
        SimControl::Switch => {
            if pressed {
                err = set(sim, doc, area.component, SimControl::Switch, 1.0 - current);
            }
        }
        SimControl::Position => {
            if pressed {
                sim.runner.control_drag = Some((area.component, round_position(area.value_at(p))));
                if sim.tune_live(doc.project()) {
                    deferred.push(Deferred::Plot(PlotAct::TuneRun));
                }
            } else {
                // Shift is read from the key events (`consume_key` ignores it).
                let mut delta = 0.0;
                ui.input_mut(|i| {
                    i.events.retain(|e| match e {
                        egui::Event::Key { key, pressed: true, modifiers, .. }
                            if matches!(key, egui::Key::ArrowLeft | egui::Key::ArrowRight)
                                && !modifiers.command
                                && !modifiers.alt =>
                        {
                            let step = if modifiers.shift { 0.1 } else { 0.01 };
                            delta += if *key == egui::Key::ArrowRight { step } else { -step };
                            false
                        }
                        _ => true,
                    })
                });
                if delta != 0.0 {
                    let v = round_position((current + delta).clamp(0.0, 1.0));
                    err = set(sim, doc, area.component, SimControl::Position, v);
                }
            }
        }
    }
    (true, err)
}

/// A wiper position to whole per mille (what the component keeps).
fn round_position(v: f64) -> f64 {
    (v.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
}

fn corner_handles(
    ui: &egui::Ui,
    response: &egui::Response,
    pane: &mut Pane,
    doc: &mut Document,
    board: bool,
) -> (bool, Option<String>) {
    use view::handles;
    let nm_per_pt = 1e6 / pane.canvas.camera.zoom;
    let tol = (6.0 * nm_per_pt) as Coord;
    let (pos, pressed, down) =
        ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_pressed(), i.pointer.primary_down()));
    let world = |p: egui::Pos2| {
        let [x, y] = pane.canvas.screen_to_world(p);
        Point::mm(x, y)
    };
    if let Some(d) = &mut pane.grip_drag {
        if !down {
            if d.moved {
                doc.close_group();
            }
            pane.grip_drag = None;
            return (true, None);
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        ui.ctx().request_repaint();
        let Some(pos) = pos else { return (true, None) };
        if !d.moved && pos.distance(d.start) < 4.0 {
            return (true, None);
        }
        d.moved = true;
        let raw = world(pos) + d.offset;
        // Pads, corners and track ends, else 0°/45°/90° to the neighbours, else the grid.
        let grid = pane.it.snap(raw);
        let on = match &d.snap {
            Some(snap) => Some(snap.snap(raw, grid, tol, true)).filter(|s| s.1).map(|s| s.0),
            None => None,
        };
        let neighbours = handles::neighbours(&d.original, d.grip);
        let p = handles::snap_handle(raw, grid, on, &neighbours, tol, pane.it.keys);
        d.at = Some(p);
        let Some(o) = handles::moved(&d.original, d.grip, p) else { return (true, None) };
        let err = doc.execute_grouped(Command::Update { objects: vec![o] }, Some(d.group)).err().map(|e| e.to_string());
        return (true, err);
    }
    let target = match pane.it.selection.as_slice() {
        [id] if pane.it.is_idle() => doc.project().get(*id).filter(handles::has_handles).map(|o| (*id, o)),
        _ => None,
    };
    let Some((id, obj)) = target else {
        pane.grip_hover = None;
        return (false, None);
    };
    let hs = handles::handles(&obj);
    let at = pos.filter(|_| response.hovered()).map(world);
    let hit = at.and_then(|p| handles::hit(&hs, p, tol));
    pane.grip_hover = hit.map(|h| (id, h.grip));
    canvas::draw_handles(ui, &pane.canvas, response.rect, &hs, hit.map(|h| h.grip));
    let Some(h) = hit else { return (false, None) };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    if response.double_clicked() {
        if !h.is_corner() {
            return (true, None);
        }
        let err = handles::without_corner(&obj, h.grip)
            .and_then(|o| doc.execute(Command::Update { objects: vec![o] }).map(|_| ()).map_err(|e| e.to_string()))
            .err();
        pane.grip_hover = None;
        return (true, err);
    }
    if pressed && let (Some(p), Some(start)) = (at, pos) {
        let snap = board.then(|| view::measure::BoardSnap::build(doc.project(), doc.revision));
        let group = view::interaction::new_group();
        pane.grip_drag = Some(GripDrag {
            original: obj,
            grip: h.grip,
            offset: h.pos - p,
            group,
            snap,
            moved: false,
            start,
            at: None,
        });
        return (true, None);
    }
    (false, None)
}

/// "; N nets were renamed" for the status after a move to another sheet.
fn renamed_note(renamed: usize) -> String {
    match renamed {
        0 => String::new(),
        1 => "; 1 net was renamed".into(),
        n => format!("; {n} nets were renamed"),
    }
}

/// The objects of `selection` that lie on sheet `from` ("Move to sheet…" moves them).
/// A selected reference or value text stands for its symbol (fields go with their symbol).
fn movable_ids(project: &Project, selection: &[ObjectId], from: Id) -> Vec<ObjectId> {
    let sch = &project.schematic;
    let mut ids: Vec<ObjectId> = selection
        .iter()
        .map(|&id| match id {
            ObjectId::SymbolField(f) => sch.fields.get(f).map_or(id, |f| ObjectId::Symbol(f.symbol)),
            _ => id,
        })
        .filter(|id| sch.sheet_of(*id) == Some(from))
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Schematic left, PCB right (each in its own tab group).
fn side_by_side_tree(root: ViewId) -> Tree<Tab> {
    let mut tiles = Tiles::default();
    let sch = tiles.insert_pane(Tab::View(root));
    let pcb = tiles.insert_pane(Tab::View(ViewId::Board));
    let left = tiles.insert_tab_tile(vec![sch]);
    let right = tiles.insert_tab_tile(vec![pcb]);
    let root = tiles.insert_horizontal_tile(vec![left, right]);
    Tree::new(egui::Id::unique("main_tree"), root, tiles)
}

/// "Units: mm" at the status bar's right: a click opens the choice of display unit, which
/// applies to the whole app.
fn unit_picker(ui: &mut egui::Ui) {
    let current = units::unit();
    let button = ui
        .add(
            // A frame on hover: it's clickable.
            egui::Button::new(RichText::new(format!("Units: {}", current.label())).color(theme::text_dim()))
                .frame_when_inactive(false),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Display unit of lengths, everywhere in the app");
    egui::Popup::menu(&button).align(egui::RectAlign::TOP_END).show(|ui| {
        ui.set_min_width(80.0);
        for u in units::Unit::ALL {
            if ui.selectable_label(u == current, u.label()).clicked() {
                units::set_unit(u);
                ui.close();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: ViewId = ViewId::Sheet(Id::from_u128(1));

    #[test]
    fn only_a_new_untouched_project_is_blank() {
        assert!(is_blank(&Document::new(Project::new(UNTITLED))));
        assert!(!is_blank(&example_document(view::demo::Example::Led)));
        let mut named = Document::new(Project::new(UNTITLED));
        named.core.path = Some("/tmp/somewhere".into());
        assert!(!is_blank(&named));
    }

    fn visible(tree: &Tree<Tab>) -> Vec<Tab> {
        tree.active_tiles().into_iter().filter_map(|t| tree.tiles.get_pane(&t).copied()).collect()
    }

    #[test]
    fn default_layout_is_tabs_with_the_schematic_in_front() {
        let mut tree = default_tree(ROOT);
        let root = tree.root.unwrap();
        assert!(matches!(tree.tiles.get(root), Some(Tile::Container(Container::Tabs(t))) if t.children.len() == 2));
        assert_eq!(visible(&tree), vec![Tab::View(ROOT)]);
        let pcb = tree.tiles.find_pane(&Tab::View(ViewId::Board)).unwrap();
        tree.make_active(|id, _| id == pcb);
        assert_eq!(visible(&tree), vec![Tab::View(ViewId::Board)]);
        assert_eq!(visible(&side_by_side_tree(ROOT)).len(), 2, "both views visible side by side");
    }

    /// Close a tab as the app does, then let the tree tidy up as it does when drawn.
    fn close(tree: &mut Tree<Tab>, tab: Tab) -> Option<TileId> {
        let tile = tree.tiles.find_pane(&tab).unwrap();
        let group = tree.tiles.parent_of(tile);
        tree.remove_recursively(tile);
        tree.simplify(&SimplificationOptions { all_panes_must_have_tabs: true, ..Default::default() });
        group
    }

    fn group_of(tree: &Tree<Tab>, tab: Tab) -> Option<TileId> {
        tree.tiles.find_pane(&tab).and_then(|t| tree.tiles.parent_of(t))
    }

    #[test]
    fn closed_views_reopen_where_they_were() {
        let (sch, pcb) = (Tab::View(ROOT), Tab::View(ViewId::Board));

        // Tabs: back into the same group.
        let mut tree = default_tree(ROOT);
        let group = close(&mut tree, pcb);
        insert_tab(&mut tree, pcb, group, &[sch]);
        assert_eq!(group_of(&tree, pcb), group);

        // Side by side: the PCB's group went away with it, so it joins the schematic.
        let mut tree = side_by_side_tree(ROOT);
        let group = close(&mut tree, pcb);
        insert_tab(&mut tree, pcb, group, &[sch]);
        assert_eq!(group_of(&tree, pcb), group_of(&tree, sch));

        // Everything closed: a new tab group becomes the root.
        let mut tree = default_tree(ROOT);
        close(&mut tree, pcb);
        let group = close(&mut tree, sch);
        assert_eq!(tree.root, None);
        let tile = insert_tab(&mut tree, sch, group, &[pcb]);
        tree.make_active(|id, _| id == tile);
        assert_eq!(visible(&tree), vec![sch]);
    }
}
