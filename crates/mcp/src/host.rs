//! The application side of the MCP bridge.
//!
//! Tool calls arrive as [`Call`]s on the thread that owns the document (the GUI thread, or
//! the headless host). [`handle`] answers them using a [`Host`], which provides the
//! document plus the bits of UI state agents may look at (selection, cameras, window
//! screenshots).

use std::path::PathBuf;

use editor_core::query::{PartState, PinEnd, pad_positions, part_statuses, pin_pad_names, pin_positions};
use editor_core::{ChangeSet, Command};
use model::*;
use render::gpu::Background;
use render::offscreen::Offscreen;
use render::{Camera, Scene};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use view::{DocCore, ViewId, ViewKind};

use crate::library::LibraryRequest;
use crate::simulation::{SimJob, SimulateRequest};

/// What a tool asks the application to do.
#[derive(Debug)]
pub enum Request {
    Project,
    /// Parts of the open libraries: in short, or with `query` the matching ones in full.
    LibraryParts {
        query: Option<String>,
    },
    ImportParts {
        parts: Vec<Id>,
    },
    /// Update project parts from their libraries (empty: all that changed).
    UpdateParts {
        parts: Vec<Id>,
    },
    ListObjects {
        kind: Option<ObjectKind>,
        offset: usize,
        limit: usize,
    },
    GetObjects {
        ids: Vec<ObjectId>,
    },
    Component {
        refdes: String,
    },
    /// Nets of the schematic.
    Netlist(NetlistRequest),
    /// Board routing state: ratsnest, shorts, layers, rules.
    Routing,
    /// Design rule check (also marks the violations in the GUI).
    Drc {
        limit: usize,
        include_excluded: bool,
    },
    /// Exclude ERC or DRC findings by key (or include them again).
    ExcludeFindings {
        keys: Vec<String>,
        comment: String,
        include: bool,
    },
    /// Change ERC and DRC severities and pin conflict matrix cells.
    SetCheckSettings(CheckSettings),
    /// A track laid by the router (pushing or going round what's in the way).
    Route {
        layer: LayerId,
        points: Vec<Point>,
        width: Option<Coord>,
        mode: editor_core::router::RouteMode,
    },
    /// Straighten and clean up existing board tracks or schematic wires/buses.
    Straighten {
        ids: Option<Vec<ObjectId>>,
        view: Option<ViewSpec>,
        rect: Option<Rect>,
        crossing: bool,
        options: editor_core::straighten::StraightenOptions,
    },
    /// The gap between two board features.
    MeasureClearance {
        a: editor_core::clearance::Feature,
        b: editor_core::clearance::Feature,
    },
    /// The schematic as a PDF into the project's output folder.
    ExportSchematicPdf,
    /// Gerber and drill files into the project folder.
    ExportGerber {
        /// Lay the BOM and position files out for this service (and keep it as the
        /// board's preset).
        assembly: Option<model::AssemblyPreset>,
    },
    /// Commands as JSON: they may name sheets and pins (see [`resolve_command`]).
    Execute {
        commands: Vec<Value>,
        /// Answer the ids of all changed objects and the created ones in full.
        verbose: bool,
    },
    Undo,
    Redo,
    GetSelection {
        view: ViewSpec,
    },
    SetSelection {
        view: ViewSpec,
        ids: Vec<ObjectId>,
    },
    /// The last Gerber export, read back from disk; `layers`: file names or labels;
    /// `board`: as the finished board, seen from there.
    GerberScreenshot {
        layers: Option<Vec<String>>,
        board: Option<BoardAngle>,
        width: u32,
        height: u32,
    },
    /// Render a view (`target = Some(view)`) or capture the whole window (`None`).
    Screenshot {
        target: Option<ViewSpec>,
        area: AreaSpec,
        width: u32,
        height: u32,
    },
    Save {
        path: Option<PathBuf>,
    },
    /// Search KiCad's symbol (or footprint) libraries by name.
    KicadSearch {
        query: String,
        footprints: bool,
        limit: usize,
    },
    /// Import KiCad symbols (as parts) and footprints into an open library.
    KicadImport(KicadImport),
    /// Search LCSC's parts online (page from 1).
    LcscSearch {
        query: String,
        page: u32,
    },
    /// Import LCSC parts (fetched online) into an open library.
    LcscImport(LcscImport),
    /// Download KiCad's libraries (or, with `update`, a newer release).
    KicadDownload {
        update: bool,
    },
    /// Create, open, read, edit, save or render libraries.
    Library(LibraryRequest),
    /// Replace the open project by an imported KiCad project (`.kicad_pro`).
    ImportKicadProject {
        path: PathBuf,
    },
    /// Write the open project as a KiCad 9 project into folder `dir`, its files named
    /// `name` (default: the project's name).
    ExportKicadProject {
        dir: PathBuf,
        name: Option<String>,
    },
    /// Run an analysis and answer with its values (see [`crate::simulation`]).
    Simulate(SimulateRequest),
    /// The SPICE netlist an analysis would run now.
    SpiceNetlist {
        analysis: Option<String>,
    },
    /// The plot of an analysis' last run.
    SimulationScreenshot {
        analysis: Option<String>,
        /// A transient's spectrum instead of its waveform.
        spectrum: bool,
        width: u32,
        height: u32,
    },
}

/// What to answer of the netlist.
#[derive(Clone, Debug, Default)]
pub struct NetlistRequest {
    pub include_excluded: bool,
    /// Only these nets, by name (with or without the sheet path), and no problems.
    pub nets: Vec<String>,
    /// Leave out nets and buses.
    pub problems_only: bool,
    /// Pins as objects with reference, name, pads and position.
    pub positions: bool,
}

/// What part of a view a screenshot shows.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewArea {
    /// Everything.
    All,
    /// What the user sees now (headless: everything).
    Shown,
    Rect(Rect),
}

/// [`ViewArea`] as an agent gives it.
#[derive(Clone, Debug)]
pub enum AreaSpec {
    Area(ViewArea),
    /// Around these components, by reference.
    Parts(Vec<String>),
}

/// A view as an agent names it: the board, or a schematic sheet by id, name or path
/// (`None`: the root sheet).
#[derive(Clone, Debug)]
pub struct ViewSpec {
    pub kind: ViewKind,
    pub sheet: Option<String>,
}

impl ViewSpec {
    pub fn resolve(&self, project: &Project) -> Result<ViewId, String> {
        match (self.kind, &self.sheet) {
            (ViewKind::Board, None) => Ok(ViewId::Board),
            (ViewKind::Board, Some(_)) => Err("the board has no sheets".into()),
            (ViewKind::Schematic, None) => Ok(ViewId::root(project)),
            (ViewKind::Schematic, Some(s)) => find_sheet(project, s).map(ViewId::Sheet),
        }
    }
}

fn find_sheet(project: &Project, spec: &str) -> Result<Id, String> {
    project.schematic.find_sheet(spec).ok_or_else(|| {
        let paths: Vec<String> = project.schematic.sheets.ids().map(|s| project.schematic.display_path(s)).collect();
        format!("no sheet {spec:?} (sheets: {})", paths.join(", "))
    })
}

/// The commands whose `pos` and `points` are places on a schematic sheet, which may name
/// pins, with the field that has the sheet.
pub(crate) const PIN_COMMANDS: [(&str, &str); 11] = [
    ("add_sheet", "parent"),
    ("place_part", "sheet"),
    ("place_unit", "sheet"),
    ("add_wire", "sheet"),
    ("add_bus", "sheet"),
    ("add_bus_entry", "sheet"),
    ("add_junction", "sheet"),
    ("add_no_connect", "sheet"),
    ("add_power_flag", "sheet"),
    ("add_label", "sheet"),
    ("add_text", "sheet"),
];

/// A place next to a pin: `{"pin": "U3.QA", "offset": [x, y]}`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PinPlace {
    pin: String,
    #[serde(default)]
    offset: Point,
}

/// Parse a command, with sheets in `sheet` and `parent` fields given by id, name or path,
/// and places on the schematic given by pins ([`resolve_pins`]).
pub fn resolve_command(project: &Project, mut command: Value) -> Result<Command, String> {
    if let Some(obj) = command.as_object_mut() {
        for key in ["sheet", "parent"] {
            if let Some(Value::String(spec)) = obj.get(key)
                && spec.parse::<Id>().is_err()
            {
                let id = find_sheet(project, spec)?;
                obj.insert(key.into(), json!(id));
            }
        }
        resolve_pins(project, obj)?;
        if obj.get("command").is_some_and(|c| c == "set_symbol_texts")
            && let Some(Value::String(refdes)) = obj.get("symbol")
            && refdes.parse::<Id>().is_err()
        {
            let id = symbol_of(project, refdes)?;
            obj.insert("symbol".into(), json!(id));
        }
    }
    serde_json::from_value(command).map_err(|e| e.to_string())
}

/// The one symbol of component `refdes`.
fn symbol_of(project: &Project, refdes: &str) -> Result<Id, String> {
    let s = &project.schematic;
    let c = s.component_by_refdes(refdes).ok_or_else(|| format!("no component {refdes:?}"))?;
    let symbols: Vec<Id> = s.symbols_of(c.id).map(|s| s.id).collect();
    match symbols[..] {
        [symbol] => Ok(symbol),
        [] => Err(format!("{refdes} has no symbol")),
        _ => Err(format!("{refdes} has {} symbols (units): give the id of one, see get_component", symbols.len())),
    }
}

/// Replace pins in a schematic command's `pos` and `points` by their positions. Without a
/// sheet the command gets the pins'.
fn resolve_pins(project: &Project, command: &mut serde_json::Map<String, Value>) -> Result<(), String> {
    let name = command.get("command").and_then(Value::as_str);
    let Some(&(_, sheet_key)) = PIN_COMMANDS.iter().find(|(c, _)| Some(*c) == name) else { return Ok(()) };
    // A text on a board layer isn't on a sheet.
    if command.get("layer").is_some_and(|l| !l.is_null()) {
        return Ok(());
    }
    let mut sheet: Option<Id> = command.get(sheet_key).and_then(|s| serde_json::from_value(s.clone()).ok());
    let mut direction = None;
    let mut resolve = |place: &mut Value| -> Result<(), String> {
        let PinPlace { pin, offset } = match &*place {
            Value::String(pin) => PinPlace { pin: pin.clone(), offset: Point::ZERO },
            Value::Object(_) => serde_json::from_value(place.clone()).map_err(|e| {
                format!("{place}: {e} (a place is [x, y], \"U3.QA\" or {{\"pin\": \"U3.QA\", \"offset\": [x, y]}})")
            })?,
            _ => return Ok(()),
        };
        let PinEnd { sheet: on, pos, outward } = editor_core::query::find_pin(project, &pin, sheet)?;
        let wanted = *sheet.get_or_insert(on);
        if on != wanted {
            let path = |s| project.schematic.display_path(s);
            return Err(format!("pin {pin:?} is on sheet {}, not {}", path(on), path(wanted)));
        }
        *place = json!(pos + offset);
        direction = Some(outward);
        Ok(())
    };
    if let Some(pos) = command.get_mut("pos") {
        resolve(pos)?;
    }
    for p in command.get_mut("points").and_then(Value::as_array_mut).into_iter().flatten() {
        resolve(p)?;
    }
    if let Some(outward) = direction {
        command.insert(sheet_key.into(), json!(sheet));
        // A label on a pin runs away from the symbol. Power ports stand upright.
        let label = command.get("command").is_some_and(|c| c == "add_label");
        if label && command.get("kind").is_none_or(|k| k != "power") && !command.contains_key("rotation") {
            command.insert("rotation".into(), json!(outward));
        }
    }
    Ok(())
}

/// A KiCad import requested by an agent.
#[derive(Clone, Debug, Default)]
pub struct KicadImport {
    /// `Lib:Name` of each symbol, with the footprints to make a part with (`None`: the
    /// symbol's default or best matching footprint; empty: a part with a "no footprint"
    /// variant, kept off the board).
    pub symbols: Vec<(String, Option<Vec<String>>)>,
    /// Lone footprints (`Lib:Name`).
    pub footprints: Vec<String>,
    /// Name of the open library to import into; a new library if none is given or found.
    pub library: Option<String>,
}

/// An LCSC import requested by an agent.
#[derive(Clone, Debug, Default)]
pub struct LcscImport {
    /// LCSC numbers ("C25804").
    pub codes: Vec<String>,
    /// Name of the open library to import into; "LCSC import" (created if needed) if none
    /// is given.
    pub library: Option<String>,
}

impl Request {
    /// Short description for activity displays.
    pub fn describe(&self) -> String {
        match self {
            Request::Project => "read project".into(),
            Request::LibraryParts { query: None } => "list library parts".into(),
            Request::LibraryParts { query: Some(q) } => format!("search library parts for {q:?}"),
            Request::ImportParts { parts } => format!("import {} part(s)", parts.len()),
            Request::UpdateParts { parts } if parts.is_empty() => "update parts".into(),
            Request::UpdateParts { parts } => format!("update {} part(s)", parts.len()),
            Request::ListObjects { .. } => "list objects".into(),
            Request::GetObjects { ids } => format!("read {} object(s)", ids.len()),
            Request::Component { refdes } => format!("read {refdes}"),
            Request::Netlist(_) => "read netlist".into(),
            Request::ExcludeFindings { keys, include: false, .. } => format!("exclude {} finding(s)", keys.len()),
            Request::ExcludeFindings { keys, include: true, .. } => format!("include {} finding(s)", keys.len()),
            Request::SetCheckSettings(_) => "change check settings".into(),
            Request::Routing => "read routing state".into(),
            Request::Drc { .. } => "run the design rule check".into(),
            Request::MeasureClearance { .. } => "measure a clearance".into(),
            Request::Route { .. } => "route a track".into(),
            Request::Straighten { ids: Some(ids), .. } => format!("tidy up {} object(s)", ids.len()),
            Request::Straighten { view: Some(v), .. } => match v.kind {
                ViewKind::Board => "tidy up board tracks".into(),
                ViewKind::Schematic => "tidy up schematic wires".into(),
            },
            Request::Straighten { .. } => "tidy up connections".into(),
            Request::ExportGerber { .. } => "export Gerber files".into(),
            Request::ExportSchematicPdf => "export the schematic as PDF".into(),
            Request::Execute { commands, .. } => match &commands[..] {
                [one] => one.get("command").and_then(Value::as_str).unwrap_or("command").replace('_', " "),
                many => format!("{} commands", many.len()),
            },
            Request::Undo => "undo".into(),
            Request::Redo => "redo".into(),
            Request::GetSelection { .. } => "read selection".into(),
            Request::SetSelection { ids, .. } => format!("select {} object(s)", ids.len()),
            Request::Screenshot { target: Some(v), .. } => match &v.sheet {
                Some(s) => format!("screenshot sheet {s}"),
                None => format!("screenshot {:?}", v.kind),
            },
            Request::Screenshot { target: None, .. } => "screenshot window".into(),
            Request::GerberScreenshot { .. } => "screenshot the Gerber export".into(),
            Request::Save { .. } => "save".into(),
            Request::KicadSearch { query, .. } => format!("search KiCad for {query:?}"),
            Request::KicadImport(k) => format!("import {} item(s) from KiCad", k.symbols.len() + k.footprints.len()),
            Request::LcscSearch { query, .. } => format!("search LCSC for {query:?}"),
            Request::LcscImport(l) => format!("import {} LCSC part(s)", l.codes.len()),
            Request::KicadDownload { update: false } => "download KiCad libraries".into(),
            Request::KicadDownload { update: true } => "update KiCad libraries".into(),
            Request::Library(r) => r.describe(),
            Request::ImportKicadProject { path } => format!("import KiCad project {}", path.display()),
            Request::ExportKicadProject { dir, .. } => format!("export a KiCad project to {}", dir.display()),
            Request::Simulate(r) => match &r.analysis {
                Some(a) => format!("simulate {a}"),
                None => "simulate".into(),
            },
            Request::SpiceNetlist { .. } => "read the SPICE netlist".into(),
            Request::SimulationScreenshot { .. } => "screenshot the simulation plot".into(),
        }
    }

    /// The name of the tool that sends this request (`server.rs`), as agents and the
    /// documentation know it.
    pub fn tool(&self) -> &'static str {
        match self {
            Request::Project => "get_project",
            Request::LibraryParts { .. } => "list_library_parts",
            Request::ImportParts { .. } => "import_parts",
            Request::UpdateParts { .. } => "update_parts",
            Request::ListObjects { .. } => "list_objects",
            Request::GetObjects { .. } => "get_objects",
            Request::Component { .. } => "get_component",
            Request::Netlist(_) => "get_netlist",
            Request::Routing => "get_routing",
            Request::Drc { .. } => "run_drc",
            Request::ExcludeFindings { .. } => "exclude_findings",
            Request::SetCheckSettings(_) => "set_check_settings",
            Request::Route { .. } => "route",
            Request::Straighten { .. } => "tidy_up",
            Request::MeasureClearance { .. } => "measure_clearance",
            Request::ExportSchematicPdf => "export_schematic_pdf",
            Request::ExportGerber { .. } => "export_gerber",
            Request::Execute { .. } => "execute",
            Request::Undo => "undo",
            Request::Redo => "redo",
            Request::GetSelection { .. } => "get_selection",
            Request::SetSelection { .. } => "set_selection",
            Request::GerberScreenshot { .. } | Request::Screenshot { .. } | Request::SimulationScreenshot { .. } => {
                "screenshot"
            }
            Request::Save { .. } => "save_project",
            Request::KicadSearch { .. } => "search_kicad",
            Request::KicadImport(_) => "import_kicad",
            Request::LcscSearch { .. } => "search_lcsc",
            Request::LcscImport(_) => "import_lcsc",
            Request::KicadDownload { .. } => "download_kicad_libraries",
            Request::Library(r) => r.tool(),
            Request::ImportKicadProject { .. } => "import_kicad_project",
            Request::ExportKicadProject { .. } => "export_kicad_project",
            Request::Simulate(_) => "simulate",
            Request::SpiceNetlist { .. } => "get_spice_netlist",
        }
    }
}

#[derive(Debug)]
pub enum Reply {
    Json(Value),
    Png(Vec<u8>),
}

pub type Responder = oneshot::Sender<Result<Reply, String>>;

/// A request plus the channel its answer goes to.
#[derive(Debug)]
pub struct Call {
    pub request: Request,
    pub reply: Responder,
    /// The open project the call is for, as the agent named it (its name or folder):
    /// the `project` argument every tool takes where several projects are open (the
    /// app). `None`: the host's default.
    pub project: Option<String>,
    /// The open project the client's connection belongs to (the app's own number for it):
    /// the app's chats send it with every request ([`crate::PROJECT_HEADER`]). Counts when
    /// the call names no project.
    pub bound: Option<u64>,
}

impl Call {
    pub fn new(request: Request, reply: Responder) -> Self {
        Call { request, reply, project: None, bound: None }
    }
}

/// What [`handle`] needs from the application: the session (the project and its
/// libraries, the same for every host) and what only a shell has (a selection, a camera,
/// a window, background work).
pub trait Host {
    fn session(&self) -> &session::Session;
    /// The projects open in the host when it has several (the app): what `get_project`
    /// lists for the tools' `project` argument.
    fn open_projects(&self) -> Option<Value> {
        None
    }
    /// The colours pictures are drawn in: the shell's settings.
    fn styles(&self) -> view::style::Styles {
        Default::default()
    }
    /// The session with the host's offscreen renderer, to change.
    fn workspace(&mut self) -> crate::library::Workspace<'_>;
    fn document(&self) -> &DocCore {
        self.session().doc()
    }
    fn document_mut(&mut self) -> &mut DocCore {
        self.workspace().session.doc_mut()
    }
    /// Open libraries that `import_parts` / `list_library_parts` / `update_parts` use.
    fn libraries(&self) -> Vec<&Library> {
        self.session().libraries.contents()
    }
    /// One view of the project with its interaction (the selection, the grid): the
    /// focused window's, in a shell with several.
    fn interaction(&mut self, view: ViewId) -> (view::ProjectTarget<'_>, &mut view::Interaction<ObjectId>);
    fn selection(&mut self, view: ViewId) -> Vec<ObjectId> {
        self.interaction(view).1.selection.clone()
    }
    /// Select `ids` in `view` (those that exist), as a click would: highlighted there.
    fn set_selection(&mut self, view: ViewId, ids: Vec<ObjectId>) {
        let (mut target, it) = self.interaction(view);
        it.set_selection(&mut target, ids);
    }
    /// PNG of a view: everything (`fit`) or what the user currently sees.
    fn render_view(&mut self, view: ViewId, area: ViewArea, width: u32, height: u32) -> Result<Vec<u8>, String>;
    /// Render any scene offscreen, on `editor`'s background, seen by `camera` (`None`:
    /// fitted).
    fn render_scene(
        &mut self,
        scene: &Scene,
        editor: view::style::Editor,
        camera: Option<Camera>,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String>;
    /// Render a finished board offscreen, in the materials of `stackup`.
    fn render_board(
        &mut self,
        scene: &render::BoardScene,
        stackup: &Stackup,
        camera: &render::OrbitCamera,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String>;
    /// The analysis the user looks at (the Simulation panel's).
    fn shown_analysis(&self) -> Option<Id> {
        None
    }
    /// The last finished run of an analysis.
    fn sim_result(&self, _analysis: Id) -> Option<&sim::Finished> {
        None
    }
    /// Run an agent's simulation and answer when it ends ([`crate::simulation::start`],
    /// then [`crate::simulation::check`] after each poll of the session).
    fn simulate(&mut self, _job: SimJob, reply: Responder) {
        let _ = reply.send(Err("this host can't simulate".into()));
    }
    /// Capture the application window. Hosts without a window refuse.
    fn window_screenshot(&mut self, reply: Responder) {
        let _ = reply.send(Err("this host has no window; screenshot a view instead".into()));
    }
    /// `Lib:Name`s of KiCad symbols or footprints matching `query`.
    fn kicad_search(&mut self, _query: &str, _footprints: bool, _limit: usize) -> Result<Value, String> {
        Err("KiCad libraries are not available in this host".into())
    }
    /// Import from KiCad; the host may answer later (it may need to open a library).
    fn kicad_import(&mut self, _request: KicadImport, reply: Responder) {
        let _ = reply.send(Err("KiCad libraries are not available in this host".into()));
    }
    /// Search LCSC's parts; the host may answer later (it searches online).
    fn lcsc_search(&mut self, _query: String, _page: u32, reply: Responder) {
        let _ = reply.send(Err("LCSC parts are not available in this host".into()));
    }
    /// Import LCSC parts; the host may answer later (it fetches them online).
    fn lcsc_import(&mut self, _request: LcscImport, reply: Responder) {
        let _ = reply.send(Err("LCSC parts are not available in this host".into()));
    }
    /// Download KiCad's libraries; the host may answer later (it may download in the
    /// background).
    fn kicad_download(&mut self, _update: bool, reply: Responder) {
        let _ = reply.send(Err("KiCad libraries can't be downloaded in this host".into()));
    }
    /// Bring the loaded libraries in line with the project's library files (they change
    /// with undo and redo). Called before every request.
    fn sync_libraries(&mut self) {
        self.workspace().session.sync_libraries();
    }
    /// Library tools (see [`crate::library`]).
    fn library_request(&mut self, request: LibraryRequest, reply: Responder) {
        let _ = reply.send(crate::library::respond(request, &mut self.workspace()));
    }
    /// Replace the open project by an imported one. The app asks about unsaved changes
    /// first (and may answer later); this default replaces it right away.
    fn replace_project(&mut self, import: kicad::ProjectImport, reply: Responder) {
        self.workspace().session.replace_project(DocCore::new(import.project));
        let _ = reply.send(Ok(Reply::Json(project_import_reply(&import.report))));
    }
}

/// `Lib:Name`s of KiCad symbols or footprints matching `query`, for every host.
pub fn kicad_search(
    libs: &mut session::KicadLibraries,
    query: &str,
    footprints: bool,
    limit: usize,
) -> Result<Value, String> {
    let (results, symbols, fps) = libs.search(query, footprints, limit);
    if symbols + fps == 0 {
        return Err("no KiCad libraries found; download them with download_kicad_libraries".into());
    }
    Ok(json!({ "results": results, "truncated": results.len() >= limit }))
}

/// Reply to a project import: the report.
pub fn project_import_reply(report: &kicad::Report) -> Value {
    json!({
        "imported": true,
        "saved": false,
        "warnings": report.warnings,
        "notes": report.notes,
        "skipped": report.skipped,
    })
}

/// Resolve an agent's import: symbols without footprints get their suggested ones.
pub fn kicad_request(
    job: &KicadImport,
    mut suggested: impl FnMut(&str) -> Result<Vec<String>, String>,
) -> Result<kicad::Request, String> {
    let mut req = kicad::Request { symbols: Vec::new(), footprints: job.footprints.clone() };
    for (symbol, fps) in &job.symbols {
        let fps = match fps {
            Some(f) => f.clone(),
            None => suggested(symbol)?,
        };
        req.symbols.push((symbol.clone(), fps));
    }
    Ok(req)
}

/// Reply to an import: what was imported into `library`, with notes.
pub fn kicad_import_reply(
    library: &str,
    added: usize,
    replaced: usize,
    imported: &kicad::Imported,
    req: &kicad::Request,
) -> Value {
    let parts = parts_reply(&imported.parts);
    let footprints: Vec<&str> = imported.footprints.iter().map(|f| f.name.as_str()).collect();
    let without_footprint: Vec<&str> = req.symbols.iter().filter(|s| s.1.is_empty()).map(|s| s.0.as_str()).collect();
    json!({
        "library": library,
        "added": added,
        "updated": replaced,
        "parts": parts,
        "footprints": footprints,
        "parts_without_footprint": without_footprint,
        "notes": imported.warnings,
        "errors": imported.errors,
    })
}

/// Imported parts: ids, units and variants with their connected pads.
fn parts_reply(parts: &[Part]) -> Vec<Value> {
    parts
        .iter()
        .map(|p| {
            let variants: Vec<Value> = p
                .variants
                .iter()
                .map(|v| json!({ "id": v.id, "footprint": v.name, "connected_pads": v.connections.len() }))
                .collect();
            json!({ "id": p.id, "name": p.name, "units": p.units.len(), "variants": variants })
        })
        .collect()
}

/// Reply to an LCSC import into `library`: the parts (with their LCSC number and
/// footprint), notes and failures.
pub fn lcsc_import_reply(library: &str, added: usize, replaced: usize, imported: &easyeda::Imported) -> Value {
    let mut parts = parts_reply(&imported.parts);
    for (json, p) in parts.iter_mut().zip(&imported.parts) {
        json["lcsc"] = json!(p.properties.get("LCSC"));
    }
    json!({
        "library": library,
        "added": added,
        "updated": replaced,
        "parts": parts,
        "notes": imported.warnings,
        "errors": imported.errors,
    })
}

/// Reply to an LCSC search: a page of parts.
#[cfg(not(target_arch = "wasm32"))]
pub fn lcsc_search_reply(page: &easyeda::api::Page, page_no: u32) -> Value {
    let parts: Vec<Value> = page
        .hits
        .iter()
        .map(|h| {
            json!({
                "lcsc": h.code,
                "title": h.title,
                "manufacturer": h.manufacturer,
                "package": h.package,
                "footprint": h.footprint,
                "class": h.class,
                "description": h.description,
            })
        })
        .collect();
    json!({ "total": page.total, "page": page_no, "pages": page.pages, "parts": parts })
}

/// Reply to a download: the version, where it is and what it holds.
pub fn kicad_download_reply(installed: &kicad::download::Installed, downloaded: bool) -> Value {
    let catalog = kicad::Catalog::scan(&installed.paths());
    json!({
        "version": installed.version,
        "path": installed.dir,
        "downloaded": downloaded,
        "symbol_libraries": catalog.symbol_libs.len(),
        "footprint_libraries": catalog.footprint_libs.len(),
        "symbols": catalog.symbol_count(),
        "footprints": catalog.footprint_count(),
    })
}

/// Answer one call. Window screenshots may be answered later by the host.
/// What became of a call (for activity logs): answered now, with a short text of the
/// result or the error, or answered later by the host.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Answered(Result<String, String>),
    Deferred,
}

/// Stands between a call and its responder, so an activity log learns how a call that was
/// answered later ([`Outcome::Deferred`]) ended. [`Relay::new`] gives the responder to
/// hand on; [`Relay::poll`] passes the answer through once it is there.
pub struct Relay {
    rx: oneshot::Receiver<Result<Reply, String>>,
    out: Option<Responder>,
}

impl Relay {
    /// Wrap `reply`: answers sent to the returned responder reach it through [`poll`](Self::poll).
    pub fn new(reply: Responder) -> (Responder, Relay) {
        let (tx, rx) = oneshot::channel();
        (tx, Relay { rx, out: Some(reply) })
    }

    /// `Some` once the call is answered: the answer's short text or the error (also when
    /// it was dropped unanswered). The answer goes on to the caller.
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let result = match self.rx.try_recv() {
            Ok(result) => result,
            Err(oneshot::error::TryRecvError::Empty) => return None,
            Err(oneshot::error::TryRecvError::Closed) => Err("not answered".to_string()),
        };
        let text = result.as_ref().map(outcome_text).map_err(Clone::clone);
        if let Some(out) = self.out.take() {
            let _ = out.send(result);
        }
        Some(text)
    }
}

/// Longest result text an [`Outcome`] keeps.
const OUTCOME_TEXT: usize = 4000;

fn outcome_text(reply: &Reply) -> String {
    match reply {
        Reply::Json(v) => {
            let mut text = serde_json::to_string_pretty(v).unwrap_or_default();
            if text.len() > OUTCOME_TEXT {
                let mut end = OUTCOME_TEXT;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
                text.push_str("\n…");
            }
            text
        }
        Reply::Png(png) => format!("PNG image, {} KB", png.len().div_ceil(1024)),
    }
}

pub fn handle(call: Call, host: &mut dyn Host) -> Outcome {
    let Call { request, reply, .. } = call;
    host.sync_libraries();
    let request = match request {
        Request::Screenshot { target: None, .. } => {
            host.window_screenshot(reply);
            return Outcome::Deferred;
        }
        Request::KicadImport(k) => {
            host.kicad_import(k, reply);
            return Outcome::Deferred;
        }
        Request::KicadDownload { update } => {
            host.kicad_download(update, reply);
            return Outcome::Deferred;
        }
        Request::LcscSearch { query, page } => {
            host.lcsc_search(query, page, reply);
            return Outcome::Deferred;
        }
        Request::LcscImport(l) => {
            host.lcsc_import(l, reply);
            return Outcome::Deferred;
        }
        Request::Library(r) => {
            host.library_request(r, reply);
            return Outcome::Deferred;
        }
        Request::Simulate(req) => {
            let default = host.shown_analysis();
            return match crate::simulation::prepare(host.document_mut(), &req, default) {
                Ok((job, _)) => {
                    host.simulate(job, reply);
                    Outcome::Deferred
                }
                Err(e) => {
                    let _ = reply.send(Err(e.clone()));
                    Outcome::Answered(Err(e))
                }
            };
        }
        Request::ImportKicadProject { path } => {
            return match kicad::import_project(&path) {
                Ok(import) => {
                    host.replace_project(import, reply);
                    Outcome::Deferred
                }
                Err(e) => {
                    let _ = reply.send(Err(e.clone()));
                    Outcome::Answered(Err(e))
                }
            };
        }
        r => r,
    };
    let result = respond(request, host);
    let outcome = Outcome::Answered(result.as_ref().map(outcome_text).map_err(Clone::clone));
    let _ = reply.send(result);
    outcome
}

fn respond(request: Request, host: &mut dyn Host) -> Result<Reply, String> {
    let json = match request {
        Request::Project => {
            let mut summary = project_summary(host.document());
            if let (Some(open), Value::Object(map)) = (host.open_projects(), &mut summary) {
                map.insert("open_projects".into(), open);
            }
            summary
        }
        Request::LibraryParts { query } => {
            let refs = host.libraries();
            let libraries: Vec<Value> = refs.iter().filter_map(|lib| library_parts(lib, query.as_deref())).collect();
            let statuses = part_statuses(host.document().project(), &refs);
            let project_parts: Vec<Value> = statuses
                .iter()
                .map(|s| json!({ "id": s.part, "name": s.name, "library": s.library_name, "state": format!("{:?}", s.state) }))
                .collect();
            json!({ "libraries": libraries, "project_parts": project_parts })
        }
        Request::ImportParts { parts } => {
            let mut commands: Vec<Command> = Vec::new();
            let libraries = host.libraries();
            let mut by_lib: Vec<(usize, Vec<Id>)> = Vec::new();
            for &p in &parts {
                let i = libraries
                    .iter()
                    .position(|l| l.parts.contains(p))
                    .ok_or(format!("part {p} is in no open library"))?;
                match by_lib.iter_mut().find(|(l, _)| *l == i) {
                    Some((_, v)) => v.push(p),
                    None => by_lib.push((i, vec![p])),
                }
            }
            for (i, parts) in by_lib {
                commands.push(Command::import_parts(libraries[i], &parts).map_err(|e| e.to_string())?);
            }
            let known = &host.document().project().library.parts;
            let new = parts.iter().filter(|&&p| !known.contains(p)).count();
            execute(host.document_mut(), commands)?;
            json!({ "imported": new, "parts": project_parts(host.document().project(), &parts) })
        }
        Request::UpdateParts { parts } => {
            let libraries = host.libraries();
            let statuses = part_statuses(host.document().project(), &libraries);
            let mut by_lib: Vec<(usize, Vec<Id>)> = Vec::new();
            for s in statuses {
                let wanted =
                    if parts.is_empty() { s.state == PartState::LibraryChanged } else { parts.contains(&s.part) };
                if !wanted {
                    continue;
                }
                let i = s.library.ok_or(format!("the library of part {:?} is not open", s.name))?;
                match by_lib.iter_mut().find(|(l, _)| *l == i) {
                    Some((_, v)) => v.push(s.part),
                    None => by_lib.push((i, vec![s.part])),
                }
            }
            if by_lib.is_empty() {
                return Ok(Reply::Json(json!({ "updated": 0 })));
            }
            let updated: Vec<Id> = by_lib.iter().flat_map(|(_, parts)| parts).copied().collect();
            let commands = by_lib
                .into_iter()
                .map(|(i, parts)| Command::update_parts(libraries[i], &parts).map_err(|e| e.to_string()))
                .collect::<Result<_, _>>()?;
            execute(host.document_mut(), commands)?;
            json!({ "updated": updated.len(), "parts": project_parts(host.document().project(), &updated) })
        }
        Request::ListObjects { kind, offset, limit } => list_objects(host.document().project(), kind, offset, limit),
        Request::GetObjects { ids } => {
            let p = host.document().project();
            json!(ids.iter().map(|&id| p.get(id)).collect::<Vec<_>>())
        }
        Request::Component { refdes } => component(host.document().project(), &refdes)?,
        Request::Netlist(request) => {
            let doc = host.document_mut();
            doc.update_connectivity(false);
            netlist(doc.project(), doc.connectivity(), &request)?
        }
        Request::Routing => {
            let doc = host.document_mut();
            let (project, copper) = doc.filled();
            routing(project, copper)
        }
        Request::Drc { limit, include_excluded } => {
            let report = host.document_mut().run_drc();
            let excluded = report.violations.iter().filter(|v| v.excluded).count();
            let v: Vec<&editor_core::drc::Violation> =
                report.violations.iter().filter(|v| include_excluded || !v.excluded).collect();
            let count = |s: Severity| v.iter().filter(|x| !x.excluded && x.severity == s).count();
            let mut by_kind: std::collections::BTreeMap<&str, usize> = Default::default();
            for x in &v {
                *by_kind.entry(x.kind.label()).or_default() += 1;
            }
            json!({
                "clean": v.iter().all(|x| x.excluded),
                "count": v.len(),
                "errors": count(Severity::Error),
                "warnings": count(Severity::Warning),
                "excluded": excluded,
                "by_kind": by_kind,
                "violations": &v[..v.len().min(limit)],
                "truncated": v.len() > limit,
            })
        }
        Request::Route { layer, points, width, mode } => route(host.document_mut(), layer, points, width, mode)?,
        Request::Straighten { ids, view, rect, crossing, options } => {
            straighten(host, ids, view, rect, crossing, options)?
        }
        Request::MeasureClearance { a, b } => {
            let doc = host.document_mut();
            let (project, copper) = doc.filled();
            let gap =
                editor_core::clearance::gap(project, copper, a, b).ok_or("no such object (or it has no copper)")?;
            json!({
                "distance": gap.distance.round() as i64,
                "a": [gap.a.x, gap.a.y],
                "b": [gap.b.x, gap.b.y],
                "rule": gap.rule,
                "violates": gap.violates(),
                "a_name": editor_core::clearance::name(project, copper, a),
                "b_name": editor_core::clearance::name(project, copper, b),
            })
        }
        Request::ExportSchematicPdf => {
            let file = view::export::schematic_pdf(host.document_mut())?;
            let project = host.document().project();
            let pages: Vec<String> = view::print::sheets_in_order(project)
                .into_iter()
                .map(|id| match project.schematic.sheet_path(id) {
                    p if p.is_empty() => "/".to_string(),
                    p => p,
                })
                .collect();
            json!({ "file": file, "pages": pages })
        }
        Request::ExportGerber { assembly } => {
            if let Some(preset) = assembly
                && preset != host.document().project().board.assembly
            {
                host.document_mut().execute(Command::SetAssemblyPreset { preset }).map_err(|e| e.to_string())?;
            }
            let export = view::export::gerber(host.document_mut()).map_err(|e| e.to_string())?;
            let mut by_kind: std::collections::BTreeMap<&str, usize> = Default::default();
            for x in &export.warnings {
                *by_kind.entry(x.kind.label()).or_default() += 1;
            }
            json!({
                "dir": export.dir,
                "zip": export.dir.parent().map(|d| d.join(&export.manifest.zip)),
                "files": export.manifest.files.iter().map(|f| json!({"name": f.name, "label": f.label})).collect::<Vec<_>>(),
                "assembly_dir": export.dir.parent().map(|d| d.join("assembly")),
                "assembly_preset": host.document().project().board.assembly.label(),
                "assembly": export.manifest.assembly.iter().map(|f| json!({"name": f.name, "label": f.label})).collect::<Vec<_>>(),
                "drc_violations": export.warnings.len(),
                "drc_by_kind": by_kind,
            })
        }
        Request::KicadSearch { query, footprints, limit } => host.kicad_search(&query, footprints, limit)?,
        Request::ExportKicadProject { dir, name } => {
            let project = host.document().project();
            let name = name.unwrap_or_else(|| project.name.clone());
            let export = kicad::export::export_project(project, &dir, &name)?;
            json!({
                "dir": dir,
                "project": dir.join(format!("{}.kicad_pro", kicad::export::item_name(&name))),
                "files": export.files.iter().map(|(f, _)| f.to_string_lossy().replace('\\', "/")).collect::<Vec<_>>(),
                "warnings": export.report.warnings,
                "notes": export.report.notes,
                "skipped": export.report.skipped,
            })
        }
        Request::KicadImport(_)
        | Request::KicadDownload { .. }
        | Request::LcscSearch { .. }
        | Request::LcscImport(_)
        | Request::Library(_)
        | Request::Simulate(_)
        | Request::ImportKicadProject { .. } => {
            unreachable!("answered by the host")
        }
        Request::SpiceNetlist { analysis } => {
            let default = host.shown_analysis();
            let doc = host.document_mut();
            doc.update_connectivity(false);
            let a = crate::simulation::find_analysis(doc.project(), analysis.as_deref(), default)?;
            crate::simulation::netlist_reply(doc.project(), doc.connectivity(), a)
        }
        Request::SimulationScreenshot { analysis, spectrum, width, height } => {
            let default = host.shown_analysis();
            host.document_mut().update_connectivity(false);
            let doc = host.document();
            let a = crate::simulation::find_analysis(doc.project(), analysis.as_deref(), default)?;
            if spectrum && !matches!(a.kind, model::AnalysisKind::Tran { .. }) {
                return Err(format!("{} isn't a transient: only transients have a spectrum", a.name));
            }
            let done =
                host.sim_result(a.id).ok_or_else(|| format!("{} has no results yet: run it with simulate", a.name))?;
            let conn = doc.connectivity();
            let signals = sim::plot::signals(a, &done.result, conn).0;
            let logic = sim::plot::logic_flags(a);
            let (w, h) = (width.clamp(64, 4096), height.clamp(64, 4096));
            let editor = view::style::Editor::Simulation;
            let style = host.styles().of(editor);
            let (scene, camera) =
                crate::simulation::plot_scene(doc.project(), done, &signals, &logic, conn, spectrum, w, h, &style)
                    .ok_or_else(|| {
                        format!("{} is an operating point: it has no plot; simulate answers its values", a.name)
                    })?;
            return host.render_scene(&scene, editor, Some(camera), w, h).map(Reply::Png);
        }
        Request::Execute { commands, verbose } => execute_json(host.document_mut(), commands, verbose)?,
        Request::ExcludeFindings { keys, comment, include } => {
            exclude_findings(host.document_mut(), &keys, &comment, include)?
        }
        Request::SetCheckSettings(c) => set_check_settings(host.document_mut(), c)?,
        Request::Undo => {
            let doc = host.document_mut();
            let label = doc.editor().history().undo_label().map(str::to_string).ok_or("nothing to undo")?;
            let changes = doc.undo().unwrap_or_default();
            json!({ "undone": label, "counts": counts(&changes) })
        }
        Request::Redo => {
            let doc = host.document_mut();
            let label = doc.editor().history().redo_label().map(str::to_string).ok_or("nothing to redo")?;
            let changes = doc.redo().unwrap_or_default();
            json!({ "redone": label, "counts": counts(&changes) })
        }
        Request::GetSelection { view } => {
            let view = view.resolve(host.document().project())?;
            let ids = host.selection(view);
            let p = host.document().project();
            json!(ids.iter().filter_map(|&id| p.get(id)).collect::<Vec<_>>())
        }
        Request::SetSelection { view, ids } => {
            let p = host.document().project();
            let view = view.resolve(p)?;
            if let Some(missing) = ids.iter().find(|&&id| !p.contains(id)) {
                return Err(format!("no such object: {}", serde_json::to_string(missing).unwrap_or_default()));
            }
            if let Some(wrong) = ids.iter().find(|id| !view.kind().shows(id.kind())) {
                return Err(format!("{:?} objects are not shown in the {:?} view", wrong.kind(), view.kind()));
            }
            if let Some(sheet) = view.sheet()
                && let Some(&other) = ids.iter().find(|&&id| p.schematic.sheet_of(id) != Some(sheet))
            {
                let on = p.schematic.sheet_of(other).map(|s| p.schematic.display_path(s)).unwrap_or_default();
                let other = serde_json::to_string(&other).unwrap_or_default();
                return Err(format!("{other} is on sheet {on}, not {}", p.schematic.display_path(sheet)));
            }
            host.set_selection(view, ids);
            json!({ "selected": host.selection(view).len() })
        }
        Request::Screenshot { target: Some(mut view), area, width, height } => {
            let area = match area {
                AreaSpec::Area(ViewArea::Rect(r)) if r.min.x >= r.max.x || r.min.y >= r.max.y => {
                    return Err("the rect is empty: min is its lower left, max its upper right corner".into());
                }
                AreaSpec::Area(area) => area,
                AreaSpec::Parts(parts) => ViewArea::Rect(parts_area(host, &mut view, &parts)?),
            };
            let view = view.resolve(host.document().project())?;
            let (w, h) = (width.clamp(64, 4096), height.clamp(64, 4096));
            return host.render_view(view, area, w, h).map(Reply::Png);
        }
        Request::Screenshot { target: None, .. } => unreachable!("handled by the host"),
        Request::GerberScreenshot { layers, board, width, height } => {
            let dir = host.document().path.clone().ok_or("the project has no folder, so no export")?;
            let dir = view::gerber::gerber_dir(&dir);
            if !model::fs::is_dir(&dir) {
                return Err("no Gerber export yet: run export_gerber first".into());
            }
            let mut gv = view::GerberView::load(&dir).map_err(|e| e.to_string())?;
            if let Some(angle) = board {
                if layers.is_some() {
                    return Err("`layers` picks files for the flat view; leave it out with `board`".into());
                }
                let scene = gv.board().ok_or("the files show no board")?;
                let (w, h) = (width.clamp(64, 4096), height.clamp(64, 4096));
                let mut camera = angle.camera();
                scene.fit(&mut camera, [w as f64, h as f64]);
                return host.render_board(&scene, &gv.stackup, &camera, w, h).map(Reply::Png);
            }
            if let Some(names) = layers {
                for f in &gv.files {
                    let shown =
                        names.iter().any(|n| n.eq_ignore_ascii_case(&f.name) || n.eq_ignore_ascii_case(&f.label));
                    gv.scene.layer_mut(f.render_layer).visible = shown;
                }
                if !gv.files.iter().any(|f| gv.scene.layer(f.render_layer).visible) {
                    let all: Vec<String> = gv.files.iter().map(|f| format!("{} ({})", f.name, f.label)).collect();
                    return Err(format!("no such file; the export has: {}", all.join(", ")));
                }
            }
            let (w, h) = (width.clamp(64, 4096), height.clamp(64, 4096));
            return host.render_scene(&gv.scene, view::style::Editor::Pcb, None, w, h).map(Reply::Png);
        }
        Request::Save { path } => {
            let doc = host.document_mut();
            match path {
                Some(p) => doc.save_as(&p),
                None if doc.path.is_some() => doc.save(),
                None => return Err("the project has never been saved: pass a folder path".into()),
            }
            .map_err(|e| e.to_string())?;
            json!({ "saved": doc.path })
        }
    };
    Ok(Reply::Json(json))
}

/// A track along `points` laid by the router in `mode`, with what it pushed, as one undo
/// step.
fn route(
    doc: &mut DocCore,
    layer: LayerId,
    points: Vec<Point>,
    width: Option<Coord>,
    mode: editor_core::router::RouteMode,
) -> Result<Value, String> {
    let &start = points.first().ok_or("no points given")?;
    if points.len() < 2 {
        return Err("a track needs two points".into());
    }
    let copper = doc.current_copper();
    let net = copper.at(start, layer).and_then(|c| copper.net_of(c.item)).map(str::to_string);
    let width = width.unwrap_or_else(|| doc.project().board.rules.for_net(net.as_deref()).track_width);
    let (project, copper) = (doc.project(), doc.copper());
    let routed = editor_core::router::route(project, copper, mode, layer, width, net.as_deref(), &points, None);
    if routed.points.len() < 2 {
        let why = routed.blocked.map_or("no room".to_string(), |c| c.message);
        return Err(format!("no track added: {why}"));
    }
    let mut commands =
        vec![Command::AddTrack { layer, points: routed.points.clone(), width: Some(width), mids: Vec::new() }];
    commands.extend(routed.shoved.commands(project));
    let pushed: Vec<Value> =
        routed.shoved.lines.iter().map(|p| json!({ "tracks": p.line.tracks, "path": p.path })).collect();
    let vias: Vec<Value> = routed.shoved.vias.iter().map(|m| json!({ "id": m.id, "to": m.to })).collect();
    let mut out = execute(doc, commands)?;
    out["path"] = json!(routed.points);
    out["reached"] = json!(routed.reached);
    out["blocked"] = json!(routed.blocked.map(|c| json!({ "at": c.at, "message": c.message })));
    out["pushed"] = json!(pushed);
    out["moved_vias"] = json!(vias);
    Ok(out)
}

/// Straighten existing track or wire/bus chains (by explicit `ids`, or all in `view` /
/// `rect`), as one undo step.
fn straighten(
    host: &mut dyn Host,
    ids: Option<Vec<ObjectId>>,
    view: Option<ViewSpec>,
    rect: Option<Rect>,
    crossing: bool,
    options: editor_core::straighten::StraightenOptions,
) -> Result<Value, String> {
    let target_ids: Vec<ObjectId> = match (ids, view) {
        (Some(ids), _) => ids,
        (None, Some(spec)) => {
            let view_id = spec.resolve(host.document().project())?;
            if let Some(r) = rect {
                let found = view::interaction::Target::in_rect(&host.interaction(view_id).0, r, crossing);
                found
                    .into_iter()
                    .filter(|id| {
                        matches!(
                            (view_id.kind(), id),
                            (ViewKind::Board, ObjectId::Track(_))
                                | (ViewKind::Schematic, ObjectId::Wire(_) | ObjectId::BusWire(_))
                        )
                    })
                    .collect()
            } else {
                match view_id {
                    ViewId::Board => host.document().project().board.tracks.ids().map(ObjectId::Track).collect(),
                    ViewId::Sheet(sheet) => {
                        let s = &host.document().project().schematic;
                        let mut out: Vec<ObjectId> =
                            s.wires.iter().filter(|w| w.sheet == sheet).map(|w| ObjectId::Wire(w.id)).collect();
                        out.extend(s.bus_wires.iter().filter(|b| b.sheet == sheet).map(|b| ObjectId::BusWire(b.id)));
                        out
                    }
                }
            }
        }
        (None, None) => return Err("provide ids or view (\"board\" or \"schematic\")".into()),
    };
    let outcome = host.document_mut().straighten_with(&target_ids, options)?;
    Ok(json!({
        "changed": outcome.changed(),
        "rerouted_tracks": outcome.rerouted_tracks,
        "rerouted_wires": outcome.rerouted_wires,
        "trimmed": outcome.trimmed,
        "changes": summarize(&outcome.changes),
    }))
}

/// Run commands as one undo step. If any fails, the earlier ones are undone. Answers
/// every change ([`full_outcome`]).
fn execute(doc: &mut DocCore, commands: Vec<Command>) -> Result<Value, String> {
    let batch = run_commands(doc, commands.into_iter().map(Ok).collect())?;
    Ok(full_outcome(doc.project(), &batch))
}

/// [`execute`] for an agent's commands: each is parsed just before it runs, so it can name
/// a sheet or a pin an earlier one added. Answers in short unless `verbose`.
fn execute_json(doc: &mut DocCore, commands: Vec<Value>, verbose: bool) -> Result<Value, String> {
    let batch = run_commands(doc, commands.into_iter().map(Err).collect())?;
    let p = doc.project();
    Ok(if verbose { full_outcome(p, &batch) } else { outcome(p, &batch) })
}

/// What a batch did, in short: placed components with the ids later commands need, and
/// how many objects of each kind changed.
fn outcome(p: &Project, batch: &editor_core::Batch) -> Value {
    let mut placed: Vec<Id> = Vec::new();
    for c in batch.changes.changes.iter().filter(|c| c.is_insert()) {
        let component = match c.id {
            ObjectId::Component(id) => Some(id),
            ObjectId::Symbol(id) => p.schematic.symbols.get(id).map(|s| s.component),
            _ => None,
        };
        placed.extend(component.filter(|id| !placed.contains(id)));
    }
    let components: Vec<Value> = placed
        .iter()
        .filter_map(|&id| p.schematic.components.get(id))
        .map(|c| {
            json!({
                "refdes": c.refdes,
                "id": c.id,
                "symbols": p.schematic.symbols_of(c.id).map(|s| s.id).collect::<Vec<_>>(),
                "footprint": p.board.footprint_of(c.id).map(|f| f.id),
            })
        })
        .collect();
    json!({ "executed": batch.labels.len(), "components": components, "counts": counts(&batch.changes) })
}

/// [`outcome`] with the commands' labels, the ids of all changed objects and the created
/// objects in full.
fn full_outcome(p: &Project, batch: &editor_core::Batch) -> Value {
    let mut out = outcome(p, batch);
    let inserted = batch.changes.changes.iter().filter(|c| c.is_insert());
    out["labels"] = json!(batch.labels);
    out["changes"] = summarize(&batch.changes);
    out["created"] = json!(inserted.filter_map(|c| p.get(c.id)).collect::<Vec<Object>>());
    out
}

/// Commands, parsed (`Ok`) or still JSON (`Err`), as one transaction and one undo step.
fn run_commands(doc: &mut DocCore, commands: Vec<Result<Command, Value>>) -> Result<editor_core::Batch, String> {
    if commands.is_empty() {
        return Err("no commands given".into());
    }
    let n = commands.len();
    // A command's own message, without `CommandError`'s prefix.
    let unresolved = std::cell::RefCell::new(None);
    let steps = commands.into_iter().map(|cmd| {
        let unresolved = &unresolved;
        move |project: &Project| {
            cmd.or_else(|json| resolve_command(project, json)).map_err(|e| {
                *unresolved.borrow_mut() = Some(e.clone());
                editor_core::CommandError::Invalid(e)
            })
        }
    });
    doc.execute_all(steps).map_err(|e| {
        let which = if n > 1 { format!("command {} of {n} failed", e.index + 1) } else { "command failed".into() };
        let why = unresolved.take().unwrap_or_else(|| e.error.to_string());
        format!("{which}: {why}. Nothing was changed.")
    })
}

/// How many objects of each kind changed.
fn counts(changes: &ChangeSet) -> Value {
    let count = |f: fn(&editor_core::Change) -> bool| -> std::collections::BTreeMap<String, usize> {
        let mut out = std::collections::BTreeMap::new();
        for c in changes.changes.iter().filter(|c| f(c)) {
            let kind = serde_json::to_value(c.id.kind()).ok().and_then(|k| k.as_str().map(str::to_string));
            *out.entry(kind.unwrap_or_default()).or_default() += 1;
        }
        out
    };
    json!({
        "inserted": count(|c| c.is_insert()),
        "updated": count(|c| !c.is_insert() && !c.is_remove()),
        "removed": count(|c| c.is_remove()),
    })
}

fn summarize(changes: &ChangeSet) -> Value {
    let pick = |f: fn(&editor_core::Change) -> bool| -> Vec<ObjectId> {
        changes.changes.iter().filter(|c| f(c)).map(|c| c.id).collect()
    };
    json!({
        "inserted": pick(|c| c.is_insert()),
        "updated": pick(|c| !c.is_insert() && !c.is_remove()),
        "removed": pick(|c| c.is_remove()),
    })
}

fn project_summary(doc: &DocCore) -> Value {
    let p = doc.project();
    let h = doc.editor().history();
    let counts: serde_json::Map<String, Value> = ObjectKind::ALL
        .iter()
        .map(|&k| (serde_json::to_value(k).unwrap().as_str().unwrap().to_string(), json!(p.count(k))))
        .collect();
    let part_name = |c: &Component| p.library.parts.get(c.part).map(|part| part.name.clone());
    let components: Vec<Value> = p
        .schematic
        .components
        .iter()
        .take(500)
        .map(|c| json!({ "id": c.id, "refdes": c.refdes, "value": c.value, "part": part_name(c) }))
        .collect();
    let outline =
        Rect::union_all(p.board.graphics.iter().filter(|g| g.layer == LayerId::OUTLINE).map(|g| g.shape.bounds()));
    json!({
        "name": p.name,
        "path": doc.path,
        "modified": doc.is_modified(),
        "undo": h.undo_label(),
        "redo": h.redo_label(),
        "units": "Coordinates and sizes are integers in nanometers (1 mm = 1000000, 1 mil = 25400). \
                  Angles are degrees, counter-clockwise. Y points up in both views.",
        "counts": counts,
        "sheets": p.schematic.sheets.iter().map(|s| sheet_summary(p, s)).collect::<Vec<_>>(),
        "components": components,
        "board": {
            "layers": p.board.layers.iter().map(|l| json!({ "id": l.id, "name": l.name, "function": l.function })).collect::<Vec<_>>(),
            "rules": p.board.rules,
            "outline_bounds": outline.map(|r| json!({ "min": r.min, "max": r.max })),
        },
        "library_parts": p.library.parts.iter().map(|part| json!({ "id": part.id, "name": part.name })).collect::<Vec<_>>(),
    })
}

/// A sheet for `get_project`: path, symbol count, and for sub-sheets the symbol's
/// rectangle and pins on the parent sheet.
fn sheet_summary(p: &Project, s: &Sheet) -> Value {
    let mut v = json!({
        "id": s.id,
        "path": p.schematic.display_path(s.id),
        "symbols": p.schematic.symbols.iter().filter(|y| y.sheet == s.id).count(),
        "page": s.page,
        "page_rect": s.page.rect().map(|r| json!({ "min": r.min, "max": r.max })),
    });
    if s.is_root() {
        v["title_block"] = json!(p.schematic.title_block());
    } else {
        let (rect, pins) = s.layout(&p.schematic.hier_ports(s.id));
        v["symbol"] = json!({ "min": rect.min, "max": rect.max });
        v["pins"] = pins
            .iter()
            .map(|pin| json!({ "name": pin.name, "shape": pin.shape, "pos": pin.pos }))
            .collect::<Vec<_>>()
            .into();
    }
    v
}

/// The parts of `lib`: name and description, or with a `query` the details of those with
/// all its words in name, description or category (`None` when there are none).
fn library_parts(lib: &Library, query: Option<&str>) -> Option<Value> {
    let Some(query) = query else {
        let short = |p: &Part| json!({ "id": p.id, "name": p.name, "description": p.description });
        return Some(json!({ "library": lib.name, "parts": lib.parts.iter().map(short).collect::<Vec<_>>() }));
    };
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let matches = |p: &&Part| {
        let text = format!("{} {} {}", p.name, p.description, p.category).to_lowercase();
        words.iter().all(|w| text.contains(w))
    };
    let parts: Vec<Value> = lib.parts.iter().filter(matches).map(|p| part_details(lib, p)).collect();
    (!parts.is_empty()).then(|| json!({ "library": lib.name, "parts": parts }))
}

/// What placing a part of `lib` takes: ids, the pin names of each unit and the variants.
fn part_details(lib: &Library, part: &Part) -> Value {
    let units: Vec<Value> = part
        .units
        .iter()
        .map(|u| {
            let pins: Vec<&str> =
                lib.symbols.get(u.symbol).map(|s| s.pins.iter().map(|p| p.name.as_str()).collect()).unwrap_or_default();
            json!({ "name": u.name, "pins": pins })
        })
        .collect();
    let variants: Vec<Value> = part
        .variants
        .iter()
        .map(|v| {
            let fp = v.footprint.and_then(|f| lib.footprints.get(f)).map(|f| f.name.clone());
            json!({ "id": v.id, "name": v.name, "footprint": fp })
        })
        .collect();
    json!({
        "id": part.id,
        "name": part.name,
        "description": part.description,
        "prefix": part.prefix,
        "default_value": part.default_value,
        "units": units,
        "variants": variants,
    })
}

/// [`part_details`] of the project's parts `ids`, each once.
fn project_parts(p: &Project, ids: &[Id]) -> Vec<Value> {
    let lib = &p.library;
    lib.parts.iter().filter(|part| ids.contains(&part.id)).map(|part| part_details(lib, part)).collect()
}

fn list_objects(p: &Project, kind: Option<ObjectKind>, offset: usize, limit: usize) -> Value {
    // Library objects and image files (their SVG) are large; listed only when asked for.
    let kinds: Vec<ObjectKind> = match kind {
        Some(k) => vec![k],
        None => ObjectKind::ALL.iter().copied().filter(|&k| !k.is_library() && k != ObjectKind::Image).collect(),
    };
    let total: usize = kinds.iter().map(|&k| p.count(k)).sum();
    let objects: Vec<Object> = kinds.iter().flat_map(|&k| p.objects(k)).skip(offset).take(limit).collect();
    let next = (offset + objects.len() < total).then_some(offset + objects.len());
    json!({ "total": total, "offset": offset, "next_offset": next, "objects": objects })
}

fn component(p: &Project, refdes: &str) -> Result<Value, String> {
    let c = p.schematic.component_by_refdes(refdes).ok_or_else(|| format!("no component {refdes:?}"))?;
    let part = p.library.parts.get(c.part);
    let symbols: Vec<Value> = p
        .schematic
        .symbols_of(c.id)
        .map(|s| {
            let flagged = |pos: Point| p.schematic.no_connects.iter().any(|n| n.sheet == s.sheet && n.pos == pos);
            let pins: Vec<Value> = pin_positions(p, s.id)
                .into_iter()
                .map(|(id, name, pos)| {
                    let mut pin = json!({ "id": id, "name": name, "pos": pos });
                    if flagged(pos) {
                        pin["no_connect"] = true.into();
                    }
                    pin
                })
                .collect();
            json!({ "symbol": s, "pins": pins })
        })
        .collect();
    let footprint = p.board.footprint_of(c.id).map(|f| {
        let pads: Vec<Value> = pad_positions(p, f.id)
            .into_iter()
            .map(|(id, name, pos)| json!({ "id": id, "name": name, "pos": pos }))
            .collect();
        json!({ "footprint": f, "pads": pads })
    });
    let pin_pads: Vec<Value> =
        pin_pad_names(p, c.id).into_iter().map(|(pin, pads)| json!({ "pin": pin, "pads": pads })).collect();
    Ok(json!({
        "component": c,
        "part": part.map(|p| json!({ "name": p.name, "description": p.description, "board_part": p.is_board_part() })),
        "variant": part.and_then(|p| p.variant(c.variant)).map(|v| v.name.clone()),
        "symbols": symbols,
        "footprint": footprint,
        "pin_pads": pin_pads,
    }))
}

/// Around the components `parts` in a view, with some of what is next to them. A
/// schematic view without a sheet gets the first one's.
fn parts_area(host: &mut dyn Host, view: &mut ViewSpec, parts: &[String]) -> Result<Rect, String> {
    let p = host.document().project();
    let mut components = Vec::new();
    for refdes in parts {
        let c = p.schematic.component_by_refdes(refdes).ok_or_else(|| format!("no component {refdes:?}"))?;
        components.push((refdes, c.id));
    }
    if view.kind == ViewKind::Schematic && view.sheet.is_none() {
        let symbol = components.first().and_then(|&(_, c)| p.schematic.symbols_of(c).next());
        view.sheet = symbol.map(|s| s.sheet.to_string());
    }
    let id = view.resolve(p)?;
    let mut objects: Vec<ObjectId> = Vec::new();
    for (refdes, c) in components {
        let before = objects.len();
        match id {
            ViewId::Board => objects.extend(p.board.footprint_of(c).map(|f| ObjectId::Footprint(f.id))),
            ViewId::Sheet(sheet) => {
                for s in p.schematic.symbols_of(c).filter(|s| s.sheet == sheet) {
                    objects.push(ObjectId::Symbol(s.id));
                    let fields = p.schematic.fields.iter().filter(|f| f.symbol == s.id);
                    objects.extend(fields.map(|f| ObjectId::SymbolField(f.id)));
                }
            }
        }
        if objects.len() == before {
            let place = id.sheet().map_or("the board".into(), |s| format!("sheet {}", p.schematic.display_path(s)));
            return Err(format!("{refdes} is not on {place}"));
        }
    }
    let margin = if id == ViewId::Board { 3 * MM } else { 10 * MM };
    let target = host.interaction(id).0;
    let bounds = objects.into_iter().filter_map(|o| view::interaction::Target::bounds(&target, o));
    Rect::union_all(bounds).map(|r| r.grow(margin)).ok_or_else(|| "these parts show nothing in this view".into())
}

/// The camera that shows `area` in an image of `width` × `height`.
pub fn area_camera(area: Rect, width: u32, height: u32) -> Camera {
    let mut camera = Camera::default();
    let [min, max] = [area.min, area.max].map(|p| [p.x as f64 / MM as f64, p.y as f64 / MM as f64]);
    camera.fit([min[0], min[1], max[0], max[1]], [f64::from(width), f64::from(height)], 0.0);
    camera
}

/// Shared helper for hosts: render a scene to PNG with a lazily created offscreen device.
pub fn render_png(
    offscreen: &mut Option<Offscreen>,
    scene: &Scene,
    camera: Option<Camera>,
    background: &Background,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    if offscreen.is_none() {
        *offscreen = Some(Offscreen::new()?);
    }
    let renderer = offscreen.as_ref().expect("created above");
    let camera = camera.unwrap_or_else(|| {
        let mut cam = Camera::default();
        if let Some(b) = scene.bounds() {
            cam.fit(b, [width as f64, height as f64], 24.0);
        }
        cam
    });
    Ok(renderer.render(scene, &camera, background, width, height).encode_png())
}

/// [`render_png`] for a finished board.
pub fn render_board_png(
    offscreen: &mut Option<Offscreen>,
    scene: &render::BoardScene,
    look: &render::BoardLook,
    camera: &render::OrbitCamera,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    if offscreen.is_none() {
        *offscreen = Some(Offscreen::new()?);
    }
    let renderer = offscreen.as_ref().expect("created above");
    Ok(renderer.render_board(scene, look, camera, width, height).encode_png())
}

/// From where a finished board is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoardAngle {
    Top,
    /// Turned over sideways.
    Bottom,
    /// The top at an angle.
    Angled,
}

impl BoardAngle {
    fn camera(self) -> render::OrbitCamera {
        match self {
            BoardAngle::Top => render::OrbitCamera::top(),
            BoardAngle::Bottom => render::OrbitCamera::bottom(),
            BoardAngle::Angled => render::OrbitCamera::angled(),
        }
    }
}

/// ERC and DRC severities and pin conflict matrix cells to change.
#[derive(Clone, Debug, Default, serde::Deserialize, schemars::JsonSchema)]
pub struct CheckSettings {
    /// Severity per schematic rule (pin_conflict takes its from the matrix).
    #[serde(default)]
    pub erc: std::collections::BTreeMap<ErcRule, Severity>,
    /// Severity per design rule check kind.
    #[serde(default)]
    pub drc: std::collections::BTreeMap<ViolationKind, Severity>,
    /// Pin conflict matrix cells (symmetric; severity ignore = the pair is fine).
    #[serde(default)]
    pub matrix: Vec<MatrixCell>,
    /// Start from the defaults (exclusions stay).
    #[serde(default)]
    pub reset: bool,
}

fn set_check_settings(doc: &mut DocCore, c: CheckSettings) -> Result<Value, String> {
    let p = doc.project();
    let (mut erc, mut drc) = (p.schematic.erc.clone(), p.board.drc.clone());
    if c.reset {
        erc.severities.clear();
        erc.matrix.clear();
        drc.severities.clear();
    }
    for (rule, s) in c.erc {
        erc.set_severity(rule, s);
    }
    for cell in c.matrix {
        erc.set_pin_pair(cell.a, cell.b, cell.severity);
    }
    for (kind, s) in c.drc {
        drc.set_severity(kind, s);
    }
    let p = doc.project();
    let (erc_changed, drc_changed) = (erc != p.schematic.erc, drc != p.board.drc);
    let commands = [
        erc_changed.then(|| Command::SetErcSettings { erc: erc.clone() }),
        drc_changed.then(|| Command::SetDrcSettings { drc: drc.clone() }),
    ];
    doc.execute_commands(commands.into_iter().flatten().collect()).map_err(|e| e.to_string())?;
    let erc_severities: std::collections::BTreeMap<ErcRule, Severity> =
        ErcRule::ALL.iter().map(|&r| (r, erc.severity(r))).collect();
    let drc_severities: std::collections::BTreeMap<ViolationKind, Severity> =
        ViolationKind::ALL.iter().map(|&k| (k, drc.severity(k))).collect();
    Ok(json!({
        "changed": erc_changed || drc_changed,
        "erc": erc_severities,
        "drc": drc_severities,
        "matrix_changes": erc.matrix,
    }))
}

/// Exclude findings (or include them again) by key: schematic findings first, else the
/// design rule check's (run now).
fn exclude_findings(doc: &mut DocCore, keys: &[String], comment: &str, include: bool) -> Result<Value, String> {
    doc.update_connectivity(false);
    let mut erc = doc.project().schematic.erc.clone();
    let mut drc = doc.project().board.drc.clone();
    let sch: Vec<(String, String)> =
        doc.connectivity().problems.iter().map(|p| (p.key.clone(), p.message.clone())).collect();
    let board: Vec<(String, String)> =
        doc.run_drc().violations.iter().map(|v| (v.key.clone(), v.message.clone())).collect();
    for key in keys {
        let (list, found) = if let Some(f) = sch.iter().find(|f| &f.0 == key) {
            (&mut erc.exclusions, Some(f))
        } else if let Some(f) = board.iter().find(|f| &f.0 == key) {
            (&mut drc.exclusions, Some(f))
        } else if erc.exclusions.iter().any(|e| &e.key == key) {
            (&mut erc.exclusions, None)
        } else if drc.exclusions.iter().any(|e| &e.key == key) {
            (&mut drc.exclusions, None)
        } else {
            return Err(format!("no finding with key {key} (see get_netlist problems and run_drc)"));
        };
        list.retain(|e| &e.key != key);
        if !include {
            let message = found.map_or(String::new(), |f| f.1.clone());
            list.push(Exclusion { key: key.clone(), message, comment: comment.to_string() });
        }
    }
    let p = doc.project();
    let mut commands = Command::exclusion_edits(Check::Erc, &p.schematic.erc.exclusions, &erc.exclusions);
    commands.extend(Command::exclusion_edits(Check::Drc, &p.board.drc.exclusions, &drc.exclusions));
    let changed = !commands.is_empty();
    doc.execute_commands(commands).map_err(|e| e.to_string())?;
    Ok(json!({ "changed": changed, "keys": keys, "excluded": !include }))
}

/// How the netlist names pins: `U3.QA`, or by the pad where the name alone fits several of
/// the component's pins. Always what `query::find_pin` finds the pin by, where one exists.
struct PinNames<'a>(std::collections::HashMap<(Id, &'a str), usize>);

impl<'a> PinNames<'a> {
    fn new(c: &'a editor_core::connectivity::Connectivity) -> Self {
        let mut uses = std::collections::HashMap::new();
        for p in c.nets.iter().flat_map(|n| &n.pins) {
            let pads = p.pads.iter().filter(|&pad| *pad != p.pin_name);
            for name in std::iter::once(&p.pin_name).chain(pads) {
                *uses.entry((p.component, name.as_str())).or_default() += 1;
            }
        }
        PinNames(uses)
    }

    fn of(&self, p: &'a editor_core::connectivity::NetPin) -> String {
        let mut names = std::iter::once(&p.pin_name).chain(&p.pads);
        let unique = names.find(|n| self.0.get(&(p.component, n.as_str())) == Some(&1));
        format!("{}.{}", p.refdes, unique.unwrap_or(&p.pin_name))
    }
}

fn netlist(
    project: &Project,
    c: &editor_core::connectivity::Connectivity,
    request: &NetlistRequest,
) -> Result<Value, String> {
    if request.problems_only && !request.nets.is_empty() {
        return Err("give nets or problems_only, not both".into());
    }
    let names = PinNames::new(c);
    // "OUT" is every sheet's /…/OUT, "/OUT" the root sheet's.
    let is_named = |net: &str, wanted: &str| net == wanted || net.rsplit('/').next() == Some(wanted);
    let listed = |n: &&editor_core::connectivity::Net| {
        if request.nets.is_empty() {
            n.pins.len() > 1 || n.named
        } else {
            request.nets.iter().any(|w| is_named(&n.name, w))
        }
    };
    if let Some(missing) = request.nets.iter().find(|w| !c.netlist().any(|n| is_named(&n.name, w))) {
        return Err(format!("no net {missing:?} with pins"));
    }
    let nets: Vec<Value> = c
        .netlist()
        .filter(listed)
        .map(|n| {
            let pins: Vec<Value> = n
                .pins
                .iter()
                .map(|p| {
                    if request.positions {
                        json!({ "ref": p.refdes, "pin": p.pin_name, "pads": p.pads, "pos": p.pos })
                    } else {
                        json!(names.of(p))
                    }
                })
                .collect();
            let mut net = json!({ "name": n.name, "pins": pins });
            if !n.sheet_pins.is_empty() {
                let sheet_pins: Vec<String> = n
                    .sheet_pins
                    .iter()
                    .map(|(sheet, name)| format!("{}:{name}", project.schematic.display_path(*sheet)))
                    .collect();
                net["sheet_pins"] = json!(sheet_pins);
            }
            net
        })
        .collect();
    let open: std::collections::HashSet<(Id, Id)> = c.unconnected.iter().map(|&(s, p, _)| (s, p)).collect();
    let unconnected: Vec<String> = c
        .nets
        .iter()
        .flat_map(|n| &n.pins)
        .filter(|p| open.contains(&(p.symbol, p.pin)))
        .map(|p| names.of(p))
        .collect();
    let buses: Vec<Value> = c
        .buses
        .iter()
        .map(|b| {
            let members: Vec<Value> = b
                .members
                .iter()
                .map(|m| {
                    let net = c.member_net(project, b, m);
                    let pins: Vec<String> =
                        net.map(|n| n.pins.iter().map(|p| names.of(p)).collect()).unwrap_or_default();
                    json!({ "name": m, "net": net.map(|n| n.name.as_str()), "pins": pins })
                })
                .collect();
            json!({
                "name": b.name,
                "members": members,
                "bus_wires": b.wires,
                "entries": b.entries.len(),
            })
        })
        .collect();
    let problems: Vec<&editor_core::connectivity::Problem> =
        c.problems.iter().filter(|p| request.include_excluded || !p.excluded).collect();
    let count = |s: Severity| c.problems.iter().filter(|p| !p.excluded && p.severity == s).count();
    let mut out = json!({
        "errors": count(Severity::Error),
        "warnings": count(Severity::Warning),
        "excluded": c.problems.iter().filter(|p| p.excluded).count(),
    });
    if !request.problems_only {
        out["nets"] = json!(nets);
    }
    if request.nets.is_empty() {
        if !request.problems_only {
            out["buses"] = json!(buses);
        }
        out["unconnected_pins"] = json!(unconnected);
        out["problems"] = json!(problems);
    }
    Ok(out)
}

fn routing(p: &Project, c: &editor_core::copper::BoardConnectivity) -> Value {
    let unrouted: Vec<Value> =
        c.ratsnest.iter().map(|r| json!({ "net": c.nets[r.net as usize], "from": r.a, "to": r.b })).collect();
    let shorts: Vec<Value> = c.shorts.iter().map(|(nets, at)| json!({ "nets": nets, "at": at })).collect();
    let layers: Vec<Value> = p.board.copper_layers().map(|l| json!({ "id": l.id, "name": l.name })).collect();
    use editor_core::copper::{CopperItem, Flag};
    let flagged: Vec<Value> = c
        .flagged()
        .filter_map(|item| {
            if matches!(item.item, CopperItem::Pad { .. }) {
                return None;
            }
            let id = item.item.object();
            let problem = match item.flag {
                Some(Flag::Short) => "short",
                _ => "unconnected",
            };
            Some(json!({ "object": id, "problem": problem }))
        })
        .collect();
    json!({
        "fully_routed": c.ratsnest.is_empty() && c.shorts.is_empty(),
        "unrouted": unrouted,
        "shorts": shorts,
        "flagged": flagged,
        "copper_layers": layers,
        "rules": p.board.rules,
    })
}
