//! A [`Host`] without a GUI: a session, plus the views and selections a window would have. Used by tests and by the headless
//! MCP mode.
//!
//! Libraries are kept in memory: the built-in library first, then the project's library
//! files (synced with the project before every request), then unsaved ones. KiCad imports
//! go into the named library, else an unsaved "KiCad import" library, and their parts
//! straight into the project (there is nobody to place them from a library window).

use editor_core::Command;
use model::{Id, ObjectId};
use render::gpu::Background;
use render::offscreen::Offscreen;
use render::{Camera, Scene};
use serde_json::Value;
use view::{DocCore, ViewId, ViewKind};

use crate::host::{
    Host, KicadImport, Reply, Responder, ViewArea, area_camera, kicad_download_reply, kicad_import_reply,
    kicad_request, render_png,
};
use crate::simulation::{self, SimJob};

pub struct HeadlessHost {
    /// The project and its loaded libraries (the app has the same). The host derefs to it.
    pub session: session::Session,
    /// KiCad's libraries: the folders searched, their catalog, downloads (the app has
    /// the same).
    pub kicad: session::KicadLibraries,
    /// LCSC's parts as a source, with the folder fetched parts are kept in (the app has
    /// the same service). `None`: LCSC parts are refused.
    #[cfg(not(target_arch = "wasm32"))]
    pub lcsc: Option<session::lcsc::Lcsc>,
    /// Where ngspice is and how to run it.
    pub engine: sim::EngineSettings,
    /// The simulator (`None`: ngspice's library or executable; tests set a fake).
    pub sim_backend: Option<sim::SharedBackend>,
    /// The selection (and grid) of each view: what a window's panes have in the app.
    interactions: session::Interactions,
    /// The views (drawn when first rendered).
    pub views: view::ViewSet,
    /// What pictures are drawn in (the dark theme, unless set).
    pub styles: view::style::Styles,
    offscreen: Option<Offscreen>,
}

impl HeadlessHost {
    pub fn new(doc: impl Into<DocCore>) -> Self {
        HeadlessHost {
            session: session::Session::new(doc.into()),
            kicad: session::KicadLibraries::new(Vec::new(), None),
            #[cfg(not(target_arch = "wasm32"))]
            lcsc: None,
            engine: sim::EngineSettings::default(),
            sim_backend: None,
            interactions: Default::default(),
            views: view::ViewSet::undrawn(),
            styles: Default::default(),
            offscreen: None,
        }
    }

    /// The simulator of `analysis`: the one set, else ngspice's (found once).
    fn backend(&mut self, analysis: Id) -> Result<sim::SharedBackend, String> {
        if let Some(b) = &self.sim_backend {
            return Ok(b.clone());
        }
        let a = self.session.project.doc.project().schematic.simulation.analyses.iter().find(|a| a.id == analysis);
        let a = a.ok_or("no such analysis")?;
        self.session.sim.backend(a, &self.engine)
    }

    fn import(&mut self, job: &KicadImport) -> Result<Value, String> {
        let req = kicad_request(job, |symbol| self.kicad.suggested(symbol))?;
        let imported = self.kicad.import(&req);
        if imported.symbols.is_empty() && imported.footprints.is_empty() {
            return Err(if imported.errors.is_empty() {
                "nothing to import".into()
            } else {
                imported.errors.join("; ")
            });
        }
        let library = job.library.as_deref().unwrap_or("KiCad import");
        let (name, added, replaced) = self.insert(library, &imported.symbols, &imported.footprints, &imported.parts)?;
        let mut reply = kicad_import_reply(&name, added, replaced, &imported, &req);
        reply["in_project"] = Value::Bool(!imported.parts.is_empty());
        Ok(reply)
    }

    /// Insert imported objects into library `library` (created if needed) and their parts
    /// into the project. Returns the library's name and the (added, replaced) counts.
    fn insert(
        &mut self,
        library: &str,
        symbols: &[model::Symbol],
        footprints: &[model::Footprint],
        parts: &[model::Part],
    ) -> Result<(String, usize, usize), String> {
        let target = self.session.libraries.by_name(library).map(|l| l.key);
        let (key, added, replaced) = self.session.import_into(target, library, symbols, footprints, parts)?;
        let target = &self.session.libraries.by_key(key).expect("imported into").doc;
        let name = target.name().to_string();
        let ids: Vec<model::Id> = parts.iter().map(|p| p.id).collect();
        if !ids.is_empty() {
            let command = Command::import_parts(target.library(), &ids).map_err(|e| e.to_string())?;
            self.session.doc_mut().execute(command).map_err(|e| e.to_string())?;
        }
        Ok((name, added, replaced))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc(&self) -> Result<&session::lcsc::Lcsc, String> {
        self.lcsc.as_ref().ok_or_else(|| "no folder to keep LCSC parts in".to_string())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn import_lcsc(&mut self, job: &crate::host::LcscImport) -> Result<Value, String> {
        let imported = self.lcsc()?.import_now(&job.codes);
        if imported.parts.is_empty() {
            return Err(if imported.errors.is_empty() {
                "nothing to import".into()
            } else {
                imported.errors.join("; ")
            });
        }
        let library = job.library.as_deref().unwrap_or("LCSC import");
        let (name, added, replaced) = self.insert(library, &imported.symbols, &imported.footprints, &imported.parts)?;
        let mut reply = crate::host::lcsc_import_reply(&name, added, replaced, &imported);
        reply["in_project"] = Value::Bool(true);
        Ok(reply)
    }
}

/// The canvas background of a view, in its editor's style.
pub fn background(view: ViewKind, styles: &view::style::Styles) -> Background {
    let grid = match view {
        ViewKind::Schematic => 2.54,
        ViewKind::Board => 1.0,
    };
    styles.of(view::view::editor_of(view)).background(grid)
}

/// The background of other scenes (plots, Gerber files) in `editor`'s style.
pub fn editor_background(editor: view::style::Editor, styles: &view::style::Styles) -> Background {
    styles.of(editor).background(1.0)
}

impl Host for HeadlessHost {
    fn session(&self) -> &session::Session {
        &self.session
    }

    fn styles(&self) -> view::style::Styles {
        self.styles.clone()
    }

    fn workspace(&mut self) -> crate::library::Workspace<'_> {
        crate::library::Workspace {
            session: &mut self.session,
            offscreen: &mut self.offscreen,
            styles: self.styles.clone(),
        }
    }

    fn interaction(&mut self, view: ViewId) -> (view::ProjectTarget<'_>, &mut view::Interaction<ObjectId>) {
        (self.views.target(&mut self.session.project.doc, view), self.interactions.get(view))
    }

    fn render_view(&mut self, view: ViewId, area: ViewArea, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let camera = match area {
            ViewArea::Rect(r) => Some(area_camera(r, width, height)),
            ViewArea::All | ViewArea::Shown => None,
        };
        let bg = background(view.kind(), &self.styles);
        self.views.restyle(&self.session.project.doc, &self.styles);
        render_png(
            &mut self.offscreen,
            &self.views.view(&self.session.project.doc, view).scene,
            camera,
            &bg,
            width,
            height,
        )
    }

    fn render_scene(
        &mut self,
        scene: &Scene,
        editor: view::style::Editor,
        camera: Option<Camera>,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        render_png(&mut self.offscreen, scene, camera, &editor_background(editor, &self.styles), width, height)
    }

    fn render_board(
        &mut self,
        scene: &render::BoardScene,
        stackup: &model::Stackup,
        camera: &render::OrbitCamera,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        let look = view::board3d::look(stackup, self.styles.theme_of(view::style::Editor::Pcb));
        crate::host::render_board_png(&mut self.offscreen, scene, &look, camera, width, height)
    }

    fn sim_result(&self, analysis: Id) -> Option<&sim::Finished> {
        self.session.sim.session.result(analysis)
    }

    /// Runs to the end: nothing else happens meanwhile in a headless host.
    fn simulate(&mut self, job: SimJob, reply: Responder) {
        let started = self
            .backend(job.analysis)
            .and_then(|b| simulation::start(&mut self.session.sim.session, &self.session.project.doc, &job, b));
        if let Err(e) = started {
            let _ = reply.send(Err(e));
            return;
        }
        loop {
            self.session.sim.poll(&self.session.project.doc);
            if let Some(r) = simulation::check(&job, &mut self.session.sim.session, &self.session.project.doc) {
                let _ = reply.send(r.map(Reply::Json));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn kicad_search(&mut self, query: &str, footprints: bool, limit: usize) -> Result<Value, String> {
        crate::host::kicad_search(&mut self.kicad, query, footprints, limit)
    }

    fn kicad_import(&mut self, request: KicadImport, reply: Responder) {
        let _ = reply.send(self.import(&request).map(Reply::Json));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc_search(&mut self, query: String, page: u32, reply: Responder) {
        let result = self
            .lcsc()
            .and_then(|lcsc| lcsc.search_now(&query, page))
            .map(|p| crate::host::lcsc_search_reply(&p, page));
        let _ = reply.send(result.map(Reply::Json));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc_import(&mut self, request: crate::host::LcscImport, reply: Responder) {
        let _ = reply.send(self.import_lcsc(&request).map(Reply::Json));
    }

    fn kicad_download(&mut self, update: bool, reply: Responder) {
        let result = self.kicad.download_now(update);
        let _ = reply.send(result.map(|(installed, fresh)| Reply::Json(kicad_download_reply(&installed, fresh))));
    }
}
