//! A [`Host`] without a GUI: a document plus selections. Used by tests and by the headless
//! MCP mode.
//!
//! Libraries are kept in memory: the built-in library first, then the project's library
//! files (synced with the project before every request), then unsaved ones. KiCad imports
//! go into the named library, else an unsaved "KiCad import" library, and their parts
//! straight into the project (there is nobody to place them from a library window).

use std::path::PathBuf;

use editor_core::Command;
use kicad::Catalog;
use kicad::download::{self, Source};
use model::{Id, Library, ObjectId};
use render::gpu::Background;
use render::offscreen::Offscreen;
use render::{Camera, Scene};
use serde_json::Value;
use view::project_libs::{self, MissingLibrary};
use view::{Document, LibraryDoc, ViewId, ViewKind};

use crate::host::{
    Host, KicadImport, Reply, Responder, kicad_download_reply, kicad_import_reply, kicad_request, render_png,
};
use crate::library::{Libraries, LibraryRequest};
use crate::simulation::{self, SimJob};

pub struct HeadlessHost {
    pub doc: Document,
    /// Loaded libraries: the built-in library, the project's library files, unsaved ones.
    pub libraries: Vec<LibraryDoc>,
    /// The project's library files that could not be loaded.
    pub missing: Vec<MissingLibrary>,
    /// Download folder of KiCad's libraries (`None`: downloads are refused).
    pub kicad_root: Option<PathBuf>,
    /// More KiCad library folders, always searched.
    pub kicad_paths: Vec<PathBuf>,
    /// Without downloaded libraries, use an installed KiCad's (off in tests, so they
    /// don't depend on the machine).
    pub installed_kicad: bool,
    pub kicad_source: Source,
    /// Where fetched LCSC parts are kept (`None`: LCSC parts are refused).
    pub lcsc_cache: Option<PathBuf>,
    /// EasyEDA's API (`None`: the real one; tests point it elsewhere).
    pub lcsc_api: Option<String>,
    /// Where ngspice is and how to run it.
    pub engine: sim::EngineSettings,
    /// The simulator (`None`: ngspice's library or executable; tests set a fake).
    pub sim_backend: Option<sim::SharedBackend>,
    /// The simulation runs (the app's Simulation panel has the same).
    pub sim: session::SimRunner,
    catalog: Option<Catalog>,
    selection: std::collections::HashMap<ViewId, Vec<ObjectId>>,
    offscreen: Option<Offscreen>,
}

impl HeadlessHost {
    pub fn new(doc: Document) -> Self {
        let mut host = HeadlessHost {
            doc,
            libraries: vec![LibraryDoc::builtin()],
            missing: Vec::new(),
            kicad_root: None,
            kicad_paths: Vec::new(),
            installed_kicad: true,
            kicad_source: Source::default(),
            lcsc_cache: None,
            lcsc_api: None,
            engine: sim::EngineSettings::default(),
            sim_backend: None,
            sim: session::SimRunner::default(),
            catalog: None,
            selection: Default::default(),
            offscreen: None,
        };
        host.sync_libraries();
        host
    }

    /// The simulator of `analysis`: the one set, else ngspice's (found once).
    fn backend(&mut self, analysis: Id) -> Result<sim::SharedBackend, String> {
        if let Some(b) = &self.sim_backend {
            return Ok(b.clone());
        }
        let a = self.doc.project().schematic.simulation.analyses.iter().find(|a| a.id == analysis);
        let a = a.ok_or("no such analysis")?;
        self.sim.backend(a, &self.engine)
    }

    fn catalog(&mut self) -> &mut Catalog {
        let mut paths = self.kicad_paths.clone();
        match self.kicad_root.as_deref().and_then(download::installed) {
            Some(i) => paths.extend(i.paths()),
            None if self.installed_kicad => paths.extend(download::library_paths(None)),
            None => {}
        }
        self.catalog.get_or_insert_with(|| Catalog::scan(&paths))
    }

    /// The open library named `name`, or a new one.
    fn library_named(&mut self, name: &str) -> &mut LibraryDoc {
        let i = match self.libraries.iter().position(|l| l.name() == name) {
            Some(i) => i,
            None => {
                let mut lib = LibraryDoc::new(Library::new(name));
                lib.doc.mark_saved();
                self.libraries.push(lib);
                self.libraries.len() - 1
            }
        };
        &mut self.libraries[i]
    }

    fn import(&mut self, job: &KicadImport) -> Result<Value, String> {
        let req = kicad_request(job, |symbol| {
            let c = self.catalog();
            let sym = c.load_symbol(symbol).map_err(|e| e.to_string())?;
            Ok(kicad::import::suggested_footprints(c, &sym))
        })?;
        let imported = kicad::import(self.catalog(), &req);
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
        let target = self.library_named(library);
        let (added, replaced) = target.upsert(symbols.to_vec(), footprints.to_vec(), parts.to_vec())?;
        let name = target.name().to_string();
        let ids: Vec<model::Id> = parts.iter().map(|p| p.id).collect();
        if !ids.is_empty() {
            let command = Command::import_parts(target.library(), &ids).map_err(|e| e.to_string())?;
            self.doc.execute(command).map_err(|e| e.to_string())?;
        }
        Ok((name, added, replaced))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc(&self) -> Result<(easyeda::api::Client, easyeda::cache::Cache), String> {
        let dir = self.lcsc_cache.as_ref().ok_or("no folder to keep LCSC parts in")?;
        let client = self.lcsc_api.as_deref().map_or_else(easyeda::api::Client::default, easyeda::api::Client::new);
        Ok((client, easyeda::cache::Cache::new(dir)))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn import_lcsc(&mut self, job: &crate::host::LcscImport) -> Result<Value, String> {
        let (client, cache) = self.lcsc()?;
        let imported = crate::host::lcsc_fetch(&client, &cache, &job.codes);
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

/// The canvas background of a view, in its editor's theme.
pub fn background(view: ViewKind) -> Background {
    let grid = match view {
        ViewKind::Schematic => 2.54,
        ViewKind::Board => 1.0,
    };
    view::style::with_editor(view::view::editor_of(view), || view::style::background(grid))
}

/// The background of other scenes (plots, Gerber files) in `editor`'s theme.
pub fn editor_background(editor: view::style::Editor) -> Background {
    view::style::with_editor(editor, || view::style::background(1.0))
}

impl Host for HeadlessHost {
    fn document(&self) -> &Document {
        &self.doc
    }

    fn document_mut(&mut self) -> &mut Document {
        &mut self.doc
    }

    fn libraries(&self) -> Vec<&Library> {
        self.libraries.iter().map(LibraryDoc::library).collect()
    }

    fn selection(&self, view: ViewId) -> Vec<ObjectId> {
        self.selection.get(&view).cloned().unwrap_or_default()
    }

    fn set_selection(&mut self, view: ViewId, ids: Vec<ObjectId>) {
        let (project, v) = self.doc.project_and_view(view);
        v.set_highlight(project, &ids, None);
        self.selection.insert(view, ids);
    }

    fn render_view(&mut self, view: ViewId, _fit: bool, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let bg = background(view.kind());
        render_png(&mut self.offscreen, &self.doc.view(view).scene, None, &bg, width, height)
    }

    fn render_scene(
        &mut self,
        scene: &Scene,
        editor: view::style::Editor,
        camera: Option<Camera>,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        render_png(&mut self.offscreen, scene, camera, &editor_background(editor), width, height)
    }

    fn sim_result(&self, analysis: Id) -> Option<&sim::Finished> {
        self.sim.session.result(analysis)
    }

    /// Runs to the end: nothing else happens meanwhile in a headless host.
    fn simulate(&mut self, job: SimJob, reply: Responder) {
        let started =
            self.backend(job.analysis).and_then(|b| simulation::start(&mut self.sim.session, &self.doc, &job, b));
        if let Err(e) = started {
            let _ = reply.send(Err(e));
            return;
        }
        loop {
            self.sim.poll(&self.doc);
            if let Some(r) = simulation::check(&job, &mut self.sim.session, &self.doc) {
                let _ = reply.send(r.map(Reply::Json));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn kicad_search(&mut self, query: &str, footprints: bool, limit: usize) -> Result<Value, String> {
        let c = self.catalog();
        if c.symbol_count() + c.footprint_count() == 0 {
            return Err("no KiCad libraries found; download them with download_kicad_libraries".into());
        }
        let results = if footprints { c.search_footprints(query, limit) } else { c.search_symbols(query, limit) };
        Ok(serde_json::json!({ "results": results, "truncated": results.len() >= limit }))
    }

    fn sync_libraries(&mut self) {
        project_libs::sync(&self.doc.project().libraries, &mut self.libraries, &mut self.missing, |d| d);
    }

    fn library_request(&mut self, request: LibraryRequest, reply: Responder) {
        let _ = reply.send(crate::library::respond(request, self));
    }

    fn kicad_import(&mut self, request: KicadImport, reply: Responder) {
        let _ = reply.send(self.import(&request).map(Reply::Json));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc_search(&mut self, query: String, page: u32, reply: Responder) {
        let result = self.lcsc().and_then(|(client, _)| {
            client
                .search(&query, page, easyeda::api::PAGE_SIZE)
                .map_err(|e| e.to_string())
                .map(|p| crate::host::lcsc_search_reply(&p, page))
        });
        let _ = reply.send(result.map(Reply::Json));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc_import(&mut self, request: crate::host::LcscImport, reply: Responder) {
        let _ = reply.send(self.import_lcsc(&request).map(Reply::Json));
    }

    fn kicad_download(&mut self, update: bool, reply: Responder) {
        let result = match &self.kicad_root {
            None => Err("no folder to download KiCad libraries to".to_string()),
            Some(root) => download::ensure(root, update, None, &self.kicad_source, &mut |_| true)
                .map(|(installed, fresh)| Reply::Json(kicad_download_reply(&installed, fresh)))
                .map_err(|e| e.to_string()),
        };
        if result.is_ok() {
            self.catalog = None;
        }
        let _ = reply.send(result);
    }
}

impl Libraries for HeadlessHost {
    fn count(&self) -> usize {
        self.libraries.len()
    }

    fn get(&self, index: usize) -> &LibraryDoc {
        &self.libraries[index]
    }

    fn get_mut(&mut self, index: usize) -> &mut LibraryDoc {
        &mut self.libraries[index]
    }

    fn project(&self) -> &Document {
        &self.doc
    }

    fn project_mut(&mut self) -> &mut Document {
        &mut self.doc
    }

    fn missing(&self) -> Vec<MissingLibrary> {
        self.missing.clone()
    }

    fn push(&mut self, lib: LibraryDoc) -> usize {
        self.libraries.push(lib);
        self.libraries.len() - 1
    }

    fn remove(&mut self, index: usize) {
        self.libraries.remove(index);
    }

    fn offscreen(&mut self) -> &mut Option<Offscreen> {
        &mut self.offscreen
    }
}
