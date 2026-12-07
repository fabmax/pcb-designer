//! MCP integration: runs the server and answers agent requests on the GUI thread.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use web_time::Instant;

use mcp::host::{KicadImport as KicadJob, Responder, render_png};
use mcp::{Call, Host, McpServer, Relay, Reply};
use model::ObjectId;
use render::offscreen::Offscreen;
use serde_json::Value;
use view::ViewId;

use crate::app::Panes;
use crate::sim_ui::SimPanel;

pub const DEFAULT_PORT: u16 = 7340;

/// Requests the app answers itself after [`Agent::process`]: they open library tabs.
pub enum Job {
    Kicad(KicadJob, Responder),
    /// An imported KiCad project to replace the open one (after asking about unsaved
    /// changes).
    ReplaceProject(Box<kicad::ProjectImport>, Responder),
}

/// One agent call in the Agent activity panel.
#[derive(Clone, Debug)]
pub struct ActivityEntry {
    /// Numbers the calls of this session (finds the entry of a call answered later).
    pub seq: u64,
    pub at: Instant,
    /// The tool (the request's name in snake case).
    pub tool: String,
    pub summary: String,
    /// The request's arguments (truncated).
    pub args: String,
    /// The result or the error; `None`: not answered yet (library tabs, screenshots,
    /// simulations and imports are answered after the call is logged).
    pub result: Option<Result<String, String>>,
    /// The undo step the call made.
    pub undo: Option<String>,
}

/// Most entries the activity log keeps.
pub const ACTIVITY: usize = 500;

/// `SetCheckSettings { … }` → `set_check_settings`.
fn tool_name(debug: &str) -> String {
    let name: String = debug.chars().take_while(|c| c.is_alphanumeric()).collect();
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn truncated(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

/// How many ports after the configured one [`Agent::start`] tries.
const PORT_TRIES: u16 = 20;

/// Server state owned by the app.
pub struct Agent {
    server: Option<(McpServer, Receiver<Call>)>,
    pub port: u16,
    pub offscreen: Option<Offscreen>,
    pub error: Option<String>,
    /// The port was taken (another instance of the app): which one is used instead.
    pub note: Option<String>,
    /// Calls of this session, oldest first.
    pub activity: std::collections::VecDeque<ActivityEntry>,
    /// Calls answered later, by their entry's `seq`: their answers pass through here so the
    /// entry learns how they ended.
    pending: Vec<(u64, Relay)>,
    next_seq: u64,
    /// Agents waiting for the KiCad libraries' download going on.
    kicad_downloads: Vec<Responder>,
    /// Agents' LCSC imports being fetched.
    #[cfg(not(target_arch = "wasm32"))]
    lcsc_imports: Vec<LcscJob>,
}

/// An agent's LCSC import: the request, where the answer goes, the parts being fetched.
#[cfg(not(target_arch = "wasm32"))]
type LcscJob = (mcp::host::LcscImport, Responder, session::background::Job<easyeda::Imported>);

impl Agent {
    pub fn new(port: u16) -> Self {
        Agent {
            server: None,
            port,
            offscreen: None,
            error: None,
            note: None,
            activity: Default::default(),
            pending: Vec::new(),
            kicad_downloads: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            lcsc_imports: Vec::new(),
            next_seq: 0,
        }
    }

    pub fn is_running(&self) -> bool {
        self.server.is_some()
    }

    pub fn url(&self) -> Option<String> {
        self.server.as_ref().map(|(s, _)| s.url())
    }

    pub fn start(&mut self, ctx: &egui::Context) {
        if self.server.is_some() {
            return;
        }
        let wake: mcp::server::Waker = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        self.note = None;
        // A port taken (another instance of the app runs a server): the next free one.
        let mut first_error = None;
        for port in (self.port..=self.port.saturating_add(PORT_TRIES)).filter(|&p| p != 0) {
            match McpServer::start(port, wake.clone()) {
                Ok(s) => {
                    self.error = None;
                    if port != self.port {
                        self.note = Some(format!(
                            "Port {} is in use (another PCB Designer window?), so this window uses {port}.",
                            self.port
                        ));
                    }
                    self.server = Some(s);
                    return;
                }
                Err(e) => _ = first_error.get_or_insert(e),
            }
        }
        self.error = first_error;
    }

    pub fn stop(&mut self) {
        self.server = None;
    }

    /// Pass on the answers of calls answered later, noting them in their activity entries.
    /// Call every frame (answers come from library jobs, screenshots and background runs).
    pub fn poll_answers(&mut self, ctx: &egui::Context) {
        let activity = &mut self.activity;
        self.pending.retain_mut(|(seq, relay)| {
            let Some(result) = relay.poll() else { return true };
            if let Some(e) = activity.iter_mut().find(|e| e.seq == *seq) {
                e.result = Some(result);
            }
            false
        });
        if !self.pending.is_empty() {
            // Answers from background threads don't repaint by themselves.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// An agent's LCSC import whose parts are fetched, for the app to insert and answer.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn lcsc_fetched(&mut self, ctx: &egui::Context) -> Option<crate::lcsc_import::Done> {
        if !self.lcsc_imports.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let i = self.lcsc_imports.iter().position(|(_, _, job)| job.is_finished())?;
        let (request, reply, job) = self.lcsc_imports.remove(i);
        let failed = |_| easyeda::Imported { errors: vec!["the download failed".into()], ..Default::default() };
        Some(crate::lcsc_import::Done::Agent(request, job.join().unwrap_or_else(failed), reply))
    }

    /// The KiCad libraries' download ended: the agents waiting for it get their answer.
    pub fn kicad_downloaded(
        &mut self,
        result: &Result<(kicad::download::Installed, bool), kicad::download::DownloadError>,
    ) {
        for reply in self.kicad_downloads.drain(..) {
            let _ = reply.send(match result {
                Ok((installed, fresh)) => Ok(mcp::Reply::Json(mcp::host::kicad_download_reply(installed, *fresh))),
                Err(e) => Err(e.to_string()),
            });
        }
    }

    /// Answer queued requests. Call once per frame when no interaction is in progress.
    /// KiCad imports and library requests are returned for the app to run (they change
    /// the open libraries).
    pub fn process(
        &mut self,
        ctx: &egui::Context,
        session: &mut session::Session,
        panes: &mut Panes,
        kicad: &mut session::KicadLibraries,
        #[cfg(not(target_arch = "wasm32"))] lcsc: &std::sync::Arc<session::lcsc::Lcsc>,
        sim: (&mut SimPanel, sim::EngineSettings),
    ) -> Vec<Job> {
        let Some((_, rx)) = &self.server else { return Vec::new() };
        let mut jobs = Vec::new();
        let (sim, engine) = sim;
        let offscreen = &mut self.offscreen;
        let kicad_libs = kicad;
        let kicad_downloads = &mut self.kicad_downloads;
        let mut host = AppHost {
            ctx,
            session,
            panes,
            offscreen,
            kicad_libs,
            kicad_downloads,
            #[cfg(not(target_arch = "wasm32"))]
            lcsc,
            #[cfg(not(target_arch = "wasm32"))]
            lcsc_imports: &mut self.lcsc_imports,
            jobs: &mut jobs,
            sim,
            engine,
        };
        while let Ok(mut call) = rx.try_recv() {
            let (reply, relay) = Relay::new(call.reply);
            call.reply = reply;
            let description = call.request.describe();
            log::info!("MCP: {description}");
            let debug = format!("{:#?}", call.request);
            let revision = host.session.doc().revision;
            let outcome = mcp::handle(call, &mut host);
            let undo = (host.session.doc().revision != revision)
                .then(|| host.session.doc().editor().history().undo_label().map(str::to_string))
                .flatten();
            if self.activity.len() == ACTIVITY {
                self.activity.pop_front();
            }
            let seq = self.next_seq;
            self.next_seq += 1;
            let mut relay = relay;
            let result = match outcome {
                // Already sent: pass it on now.
                mcp::Outcome::Answered(r) => {
                    relay.poll();
                    Some(r)
                }
                mcp::Outcome::Deferred => {
                    self.pending.push((seq, relay));
                    None
                }
            };
            self.activity.push_back(ActivityEntry {
                seq,
                at: Instant::now(),
                tool: tool_name(&debug),
                summary: description,
                args: truncated(debug, 4000),
                result,
                undo,
            });
        }
        jobs
    }
}

/// Why agents get no LCSC parts.
#[cfg(not(target_arch = "wasm32"))]
const LCSC_OFF: &str = "LCSC parts are turned off (Settings → Libraries → Include LCSC parts)";

struct AppHost<'a> {
    ctx: &'a egui::Context,
    session: &'a mut session::Session,
    panes: &'a mut Panes,
    offscreen: &'a mut Option<Offscreen>,
    kicad_libs: &'a mut session::KicadLibraries,
    kicad_downloads: &'a mut Vec<Responder>,
    #[cfg(not(target_arch = "wasm32"))]
    lcsc: &'a std::sync::Arc<session::lcsc::Lcsc>,
    #[cfg(not(target_arch = "wasm32"))]
    lcsc_imports: &'a mut Vec<LcscJob>,
    jobs: &'a mut Vec<Job>,
    sim: &'a mut SimPanel,
    /// Where ngspice is and how to run it.
    engine: sim::EngineSettings,
}

impl Host for AppHost<'_> {
    fn session(&self) -> &session::Session {
        self.session
    }

    fn workspace(&mut self) -> mcp::library::Workspace<'_> {
        mcp::library::Workspace { session: self.session, offscreen: self.offscreen }
    }

    fn selection(&self, view: ViewId) -> Vec<ObjectId> {
        self.panes.selection(view)
    }

    fn set_selection(&mut self, view: ViewId, ids: Vec<ObjectId>) {
        self.panes.get(view).it.set_selection(&mut self.session.doc_mut().target(view), ids);
    }

    fn render_view(&mut self, view: ViewId, fit: bool, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let canvas = &self.panes.get(view).canvas;
        // The user's camera, scaled so the image shows the same region as the canvas.
        let camera = (!fit).then(|| {
            let mut cam = canvas.camera;
            let [vw, vh] = canvas.viewport();
            cam.zoom *= (width as f64 / vw.max(1.0)).min(height as f64 / vh.max(1.0));
            cam
        });
        render_png(self.offscreen, &self.session.doc().view(view).scene, camera, &canvas.background, width, height)
    }

    fn render_scene(
        &mut self,
        scene: &render::Scene,
        editor: view::style::Editor,
        camera: Option<render::Camera>,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        let background = mcp::headless::editor_background(editor);
        render_png(self.offscreen, scene, camera, &background, width, height)
    }

    fn shown_analysis(&self) -> Option<model::Id> {
        self.sim.current(&self.session.doc().project().schematic.simulation).map(|a| a.id)
    }

    fn sim_result(&self, analysis: model::Id) -> Option<&sim::Finished> {
        self.session.sim.session.result(analysis)
    }

    fn simulate(&mut self, job: mcp::simulation::SimJob, reply: Responder) {
        let session = &mut *self.session;
        let mut sim = crate::sim_ui::SimUi { runner: &mut session.sim, state: self.sim };
        sim.start_agent(&session.project.doc, job, reply, &self.engine);
        self.ctx.request_repaint();
    }

    fn kicad_search(&mut self, query: &str, footprints: bool, limit: usize) -> Result<Value, String> {
        mcp::host::kicad_search(self.kicad_libs, query, footprints, limit)
    }

    fn kicad_import(&mut self, request: KicadJob, reply: Responder) {
        self.jobs.push(Job::Kicad(request, reply));
    }

    fn replace_project(&mut self, import: kicad::ProjectImport, reply: Responder) {
        self.jobs.push(Job::ReplaceProject(Box::new(import), reply));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc_search(&mut self, query: String, page: u32, reply: Responder) {
        if !crate::kicad_import::lcsc_enabled() {
            let _ = reply.send(Err(LCSC_OFF.into()));
            return;
        }
        // Answered from a background thread; nobody waits for the job.
        let lcsc = self.lcsc.clone();
        let _ = session::background::spawn(move || {
            let result = lcsc.search_now(&query, page);
            let _ = reply.send(result.map(|p| mcp::Reply::Json(mcp::host::lcsc_search_reply(&p, page))));
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lcsc_import(&mut self, request: mcp::host::LcscImport, reply: Responder) {
        if !crate::kicad_import::lcsc_enabled() {
            let _ = reply.send(Err(LCSC_OFF.into()));
            return;
        }
        // Fetched in the background, then inserted by the app (`Agent::lcsc_fetched`).
        let job = self.lcsc.import(request.codes.clone());
        self.lcsc_imports.push((request, reply, job));
        self.ctx.request_repaint();
    }

    fn kicad_download(&mut self, update: bool, reply: Responder) {
        match self.kicad_libs.start_download(update, None) {
            // Answered when the download ends (`Agent::kicad_downloaded`).
            Ok(()) => self.kicad_downloads.push(reply),
            Err(e) => _ = reply.send(Err(e)),
        }
    }

    fn window_screenshot(&mut self, reply: Responder) {
        let reply = Mutex::new(Some(reply));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let rgba = img.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            let image = render::offscreen::Image { width: img.size[0] as u32, height: img.size[1] as u32, rgba };
            if let Some(reply) = reply.lock().unwrap().take() {
                let _ = reply.send(Ok(Reply::Png(image.encode_png())));
            }
        })));
        self.ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_port_moves_the_server_to_the_next() {
        // Another app holds the port.
        let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let mut agent = Agent::new(port);
        agent.start(&egui::Context::default());
        let url = agent.url().expect("running");
        assert!(!url.contains(&format!(":{port}/")), "{url}");
        assert!(agent.note.as_deref().is_some_and(|n| n.contains(&port.to_string())));
        assert_eq!(agent.error, None);
    }

    #[test]
    fn tool_names_and_truncation() {
        assert_eq!(tool_name("SetCheckSettings {\n x: 1 }"), "set_check_settings");
        assert_eq!(tool_name("Project"), "project");
        assert_eq!(truncated("äöü".into(), 3), "ä…");
        assert_eq!(truncated("ok".into(), 3), "ok");
    }
}
