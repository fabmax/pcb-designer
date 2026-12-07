//! The LCSC source of the import window: LCSC's catalogue searched online through
//! EasyEDA Pro, parts fetched (and cached) for previews and import. Desktop only.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use easyeda::api::{Client, Hit, PAGE_SIZE, Page};
use easyeda::cache::Cache;
use easyeda::{Fetched, Imported};
use egui::RichText;
use mcp::host::Responder;
use view::LibraryDoc;
use view::item::Item;
use web_time::{Duration, Instant};

use crate::background::{self, Job};
use crate::fields::{self, hint};
use crate::nav_list;
use crate::preview::{Empty, Preview};
use crate::theme;

/// The pause in typing after which the search runs.
const DEBOUNCE: Duration = Duration::from_millis(400);
/// Height of the preview boxes under the picks.
const PREVIEW_HEIGHT: f32 = 180.0;
/// Height of the names over the preview boxes.
const CAPTION_HEIGHT: f32 = 18.0;

/// A query and a page (from 1).
type SearchKey = (String, u32);

/// A finished import: the picks into a library of the window, or an agent's.
pub enum Done {
    Window(Option<u64>, Imported),
    Agent(mcp::host::LcscImport, Imported, Responder),
}

/// The previewed part, converted, shown from a scratch library.
#[derive(Default)]
struct Previews {
    /// The code `doc` holds.
    shown: Option<String>,
    doc: Option<LibraryDoc>,
    symbol: Option<Item>,
    footprint: Option<Item>,
    /// Why there is nothing to show (fetch or conversion failed).
    error: Option<String>,
    /// The conversion's warnings.
    warnings: Vec<String>,
    symbol_view: Preview,
    footprint_view: Preview,
}

pub struct LcscImport {
    client: Arc<Client>,
    cache: Arc<Cache>,
    /// The window's query as last seen (a change starts the pause before the search).
    query: String,
    /// When the query was last edited (the search runs after a pause).
    edited: Option<Instant>,
    /// What the results show (or are being searched for).
    searched: Option<SearchKey>,
    search: Option<(SearchKey, Job<Result<Page, String>>)>,
    page: Page,
    page_no: u32,
    error: Option<String>,
    /// The selected result or pick (its code): the previews show it.
    selected: Option<String>,
    picks: Vec<Hit>,
    /// A part being fetched for the preview.
    fetching: Option<(String, Job<Result<Fetched, String>>)>,
    /// Fetched parts (or why not), by code.
    fetched: BTreeMap<String, Result<Fetched, String>>,
    previews: Previews,
    /// The picks being fetched for the import, into the target library.
    importing: Option<(Option<u64>, Job<Imported>)>,
    /// The Parts panel's count: the query typed last and when, the search running, the
    /// last answer.
    count_query: String,
    count_edited: Option<Instant>,
    counting: Option<(String, Job<Result<usize, String>>)>,
    counted: Option<(String, Result<usize, String>)>,
    /// Agents' imports being fetched.
    agents: Vec<(mcp::host::LcscImport, Responder, Job<Imported>)>,
}

use crate::kicad_import::{Area, LcscMatches, search_id};

impl Default for LcscImport {
    fn default() -> Self {
        let dir = crate::settings::default_library_cache().unwrap_or_else(std::env::temp_dir).join("lcsc");
        LcscImport::new(Client::default(), dir)
    }
}

impl LcscImport {
    pub fn new(client: Client, cache: PathBuf) -> Self {
        LcscImport {
            client: Arc::new(client),
            cache: Arc::new(Cache::new(cache)),
            query: String::new(),
            edited: None,
            searched: None,
            search: None,
            page: Page::default(),
            page_no: 1,
            error: None,
            selected: None,
            picks: Vec::new(),
            fetching: None,
            fetched: BTreeMap::new(),
            previews: Previews::default(),
            importing: None,
            agents: Vec::new(),
            count_query: String::new(),
            count_edited: None,
            counting: None,
            counted: None,
        }
    }

    /// Keep fetched parts in `dir` (the settings changed).
    pub fn set_cache(&mut self, dir: PathBuf) {
        if self.cache.dir() != dir {
            self.cache = Arc::new(Cache::new(dir));
        }
    }

    /// Search for `query` right away (startup automation).
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        self.edited = None;
        self.start_search((query.trim().to_string(), 1));
    }

    /// Drop the converted preview (the window closed).
    pub fn forget_previews(&mut self) {
        self.previews.shown = None;
        self.previews.doc = None;
    }

    fn start_search(&mut self, key: SearchKey) {
        self.searched = Some(key.clone());
        self.error = None;
        if key.0.is_empty() {
            self.search = None;
            self.page = Page::default();
            return;
        }
        let client = self.client.clone();
        let (q, page) = key.clone();
        let job = background::spawn(move || client.search(&q, page, PAGE_SIZE).map_err(|e| e.to_string()));
        self.search = Some((key, job));
    }

    /// Collect finished jobs; returns an import when its parts are fetched.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Done> {
        if self.search.as_ref().is_some_and(|(_, j)| j.is_finished()) {
            let (key, job) = self.search.take().unwrap();
            if self.searched.as_ref() == Some(&key) {
                match job.join() {
                    Ok(Ok(page)) => {
                        self.page = page;
                        self.page_no = key.1;
                    }
                    Ok(Err(e)) => self.error = Some(e),
                    Err(_) => self.error = Some("the search failed".into()),
                }
            }
        }
        if self.fetching.as_ref().is_some_and(|(_, j)| j.is_finished()) {
            let (code, job) = self.fetching.take().unwrap();
            let r = job.join().unwrap_or_else(|_| Err("the download failed".into()));
            self.fetched.insert(code, r);
        }
        // The selected part is fetched (one at a time) for its preview.
        if self.fetching.is_none()
            && let Some(code) = &self.selected
            && !self.fetched.contains_key(code)
        {
            let (client, cache, c) = (self.client.clone(), self.cache.clone(), code.clone());
            let job = background::spawn(move || cache.fetch(&client, &c).map_err(|e| e.to_string()));
            self.fetching = Some((code.clone(), job));
        }
        let failed = |_| Imported { errors: vec!["the download failed".into()], ..Default::default() };
        let mut done = None;
        if self.importing.as_ref().is_some_and(|(_, j)| j.is_finished()) {
            let (target, job) = self.importing.take().unwrap();
            done = Some(Done::Window(target, job.join().unwrap_or_else(failed)));
        } else if let Some(i) = self.agents.iter().position(|(_, _, j)| j.is_finished()) {
            let (request, reply, job) = self.agents.remove(i);
            done = Some(Done::Agent(request, job.join().unwrap_or_else(failed), reply));
        }
        let busy = self.search.is_some() || self.fetching.is_some() || self.importing.is_some();
        if busy || !self.agents.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        done
    }

    /// Fetch (through the cache) and convert `codes` in the background.
    fn fetch_job(&self, codes: Vec<String>) -> Job<Imported> {
        let (client, cache) = (self.client.clone(), self.cache.clone());
        background::spawn(move || session::imports::lcsc_fetch(&client, &cache, &codes))
    }

    /// The parts picked, fetched (and cached) in the background.
    fn start_import(&mut self, target: Option<u64>) {
        let codes: Vec<String> = self.picks.iter().map(|h| h.code.clone()).collect();
        self.importing = Some((target, self.fetch_job(codes)));
    }

    /// How many LCSC parts match a Parts panel `query`: searched after a pause in typing,
    /// in the background (`None`: no query).
    pub fn match_count(&mut self, ctx: &egui::Context, query: &str) -> Option<LcscMatches> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        if self.counting.as_ref().is_some_and(|(_, j)| j.is_finished()) {
            let (key, job) = self.counting.take().unwrap();
            self.counted = Some((key, job.join().unwrap_or_else(|_| Err("the search failed".into()))));
        }
        if let Some((key, r)) = &self.counted
            && key == q
        {
            return Some(match r {
                Ok(n) => LcscMatches::Found(*n),
                Err(e) => LcscMatches::Failed(e.clone()),
            });
        }
        if self.count_query != q {
            self.count_query = q.to_string();
            self.count_edited = Some(Instant::now());
        }
        let due = self.count_edited.is_some_and(|t| t.elapsed() >= DEBOUNCE);
        if due && self.counting.as_ref().is_none_or(|(key, _)| key != q) {
            let (client, key) = (self.client.clone(), q.to_string());
            let job = background::spawn(move || client.search(&key, 1, 1).map(|p| p.total).map_err(|e| e.to_string()));
            self.counting = Some((q.to_string(), job));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        Some(LcscMatches::Searching)
    }

    /// An agent's import: fetched in the background, then inserted by the application.
    pub fn agent_import(&mut self, request: mcp::host::LcscImport, reply: Responder) {
        let job = self.fetch_job(request.codes.clone());
        self.agents.push((request, reply, job));
    }

    /// An agent's search: answered from a background thread.
    pub fn agent_search(&self, query: String, page: u32, reply: Responder) {
        let client = self.client.clone();
        // Answers by itself; nobody waits for the job.
        let _ = background::spawn(move || {
            let result = client.search(&query, page, PAGE_SIZE).map_err(|e| e.to_string());
            let _ = reply.send(result.map(|p| mcp::host::Reply::Json(mcp::host::lcsc_search_reply(&p, page))));
        });
    }

    /// Clear the picks after an import (the application shows the result).
    pub fn finish(&mut self) {
        self.picks.clear();
    }

    fn pick(&mut self, hit: &Hit) {
        if !self.picks.iter().any(|p| p.code == hit.code) {
            self.picks.push(hit.clone());
        }
    }

    /// Convert the previewed part when the selection or what was fetched changed.
    fn update_previews(&mut self) {
        let p = &mut self.previews;
        let code = self.selected.clone();
        let fetched = code.as_ref().and_then(|c| self.fetched.get(c));
        // Waiting for the fetch: nothing to convert yet.
        let key = code.clone().filter(|_| fetched.is_some());
        if p.doc.is_some() && p.shown == key {
            return;
        }
        let mut lib = model::Library::new("LCSC preview");
        p.symbol = None;
        p.footprint = None;
        p.error = None;
        p.warnings.clear();
        match fetched {
            Some(Ok(f)) => {
                let Imported { symbols, footprints, warnings, errors, .. } = easyeda::import(std::slice::from_ref(f));
                p.error = errors.into_iter().next();
                p.warnings = warnings;
                if let Some(s) = symbols.into_iter().next() {
                    p.symbol = Some(Item::Symbol(s.id));
                    lib.symbols.insert(s);
                }
                if let Some(fp) = footprints.into_iter().next() {
                    p.footprint = Some(Item::Footprint(fp.id));
                    lib.footprints.insert(fp);
                }
            }
            Some(Err(e)) => p.error = Some(e.clone()),
            None => {}
        }
        p.doc = Some(LibraryDoc::new(lib));
        p.symbol_view.invalidate();
        p.footprint_view.invalidate();
        p.shown = key;
    }

    /// The source's part of the window; `target` is the library imported into.
    pub fn contents(
        &mut self,
        ui: &mut egui::Ui,
        libraries: &[(u64, String)],
        target: &mut Option<u64>,
        query: &str,
        keys: nav_list::Keys,
    ) -> Option<crate::kicad_import::ImportAction> {
        let mut keys = Some(keys);
        let mut action = None;
        crate::kicad_import::source_layout(ui, |ui, area| match area {
            Area::Summary => {
                let text = "LCSC's catalogue, with symbols and footprints from EasyEDA's library, searched online.";
                if crate::kicad_import::summary_row(ui, RichText::new(text).color(theme::text_dim()), false) {
                    action = Some(crate::kicad_import::ImportAction::Settings);
                }
            }
            Area::Results => self.search_ui(ui, query, keys.take().unwrap_or_default()),
            Area::Selection => self.selection_ui(ui),
            Area::Bottom => {
                crate::kicad_import::target_combo(ui, "lcsc_target", target, libraries);
                let n = self.picks.len();
                if self.importing.is_some() {
                    ui.add(egui::Spinner::new().size(12.0));
                    let s = if n == 1 { "" } else { "s" };
                    ui.label(RichText::new(format!("Fetching {n} part{s}…")).color(theme::text_dim()));
                } else {
                    let label = crate::kicad_import::import_label(n);
                    if ui.add_enabled(n > 0, egui::Button::new(RichText::new(label).strong())).clicked() {
                        self.start_import(*target);
                    }
                    if n > 0 && ui.button("Clear").clicked() {
                        self.picks.clear();
                    }
                }
            }
        });
        action
    }

    /// The results of the window's `query` (searched after a pause in typing), with the
    /// count and pages below; `field_keys`: the keys the search field passes on.
    fn search_ui(&mut self, ui: &mut egui::Ui, query: &str, field_keys: nav_list::Keys) {
        if query != self.query {
            self.query = query.to_string();
            self.edited = Some(Instant::now());
        }
        let due = self.edited.is_some_and(|t| t.elapsed() >= DEBOUNCE);
        if self.edited.is_some() && !due {
            ui.ctx().request_repaint_after(DEBOUNCE);
        }
        // A new query (also one typed while the KiCad source was shown).
        let key = (self.query.trim().to_string(), 1);
        if (due || self.searched.is_none()) && self.searched.as_ref().map(|s| &s.0) != Some(&key.0) {
            self.edited = None;
            self.start_search(key);
        } else if due {
            self.edited = None;
        }

        let hits = &self.page.hits;
        let selected = hits.iter().position(|h| self.selected.as_ref() == Some(&h.code));
        let mut add = None;
        const MARGIN: i8 = 2;
        // Rows are inset by the frame's margin and the list's own 4 pt.
        let add_width = nav_list::button_width(ui, "Add");
        let columns = Columns::new(ui, hits, ui.available_width() - 2.0 * f32::from(MARGIN) - 8.0 - add_width);
        if !hits.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(f32::from(MARGIN) + 4.0 + add_width);
                columns.header(ui);
            });
        }
        // The count and pages go below.
        let height = ui.available_height() - 2.0 * f32::from(MARGIN) - crate::kicad_import::status_row_height(ui);
        let out = egui::Frame::NONE
            .fill(theme::panel_dark())
            .corner_radius(4)
            .inner_margin(egui::Margin::same(MARGIN))
            .show(ui, |ui| {
                ui.set_min_height(height);
                nav_list::show(
                    ui,
                    egui::Id::unique("lcsc_results"),
                    hits.len(),
                    selected,
                    height,
                    false,
                    field_keys,
                    |ui, i| {
                        let h = &hits[i];
                        if ui.button("Add").clicked() {
                            add = Some(i);
                        }
                        columns.row(ui, h);
                    },
                )
            })
            .inner;
        self.status_ui(ui);
        if out.escape {
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        if let Some(i) = out.select {
            self.selected = Some(self.page.hits[i].code.clone());
        }
        if let Some(i) = out.activate.or(add) {
            let hit = self.page.hits[i].clone();
            self.pick(&hit);
        }
    }

    /// Searching, failed, or how many parts were found, with the page buttons.
    fn status_ui(&mut self, ui: &mut egui::Ui) {
        let searching = self.search.is_some();
        let text = if searching {
            Some(RichText::new("Searching…").color(theme::text_dim()))
        } else if let Some(e) = &self.error {
            Some(RichText::new(e).color(theme::warn()))
        } else if self.searched.as_ref().is_some_and(|s| !s.0.is_empty()) {
            let total = self.page.total.max(self.page.hits.len());
            let text = match total {
                0 => "No parts found".to_string(),
                1 => "1 part".to_string(),
                n => format!("{n} parts"),
            };
            Some(RichText::new(text).color(theme::text_dim()))
        } else {
            None
        };
        let pages = self.page.pages.max(1) as u32;
        crate::kicad_import::status_row(
            ui,
            |ui| {
                if searching {
                    ui.add(egui::Spinner::new().size(12.0));
                }
                if let Some(t) = text {
                    ui.add(egui::Label::new(t).truncate());
                }
            },
            |ui| {
                if pages <= 1 || searching {
                    return;
                }
                // Right to left.
                let q = self.searched.as_ref().map(|s| s.0.clone()).unwrap_or_default();
                let mut go = None;
                if ui.add_enabled(self.page_no < pages, egui::Button::new("Next")).clicked() {
                    go = Some(self.page_no + 1);
                }
                ui.label(format!("Page {} of {pages}", self.page_no));
                if ui.add_enabled(self.page_no > 1, egui::Button::new("Previous")).clicked() {
                    go = Some(self.page_no - 1);
                }
                if let Some(p) = go {
                    self.start_search((q, p));
                }
            },
        );
    }

    /// The picks above the preview strip.
    fn selection_ui(&mut self, ui: &mut egui::Ui) {
        let list_height = ui.available_height() - PREVIEW_HEIGHT - CAPTION_HEIGHT - 2.0 * ui.spacing().item_spacing.y;
        ui.allocate_ui(egui::vec2(ui.available_width(), list_height), |ui| {
            ui.set_min_height(list_height);
            self.picks_ui(ui);
        });
        self.preview_ui(ui);
    }

    fn picks_ui(&mut self, ui: &mut egui::Ui) {
        fields::section(ui, "To import", None);
        if self.picks.is_empty() {
            hint(ui, "Add parts: each becomes a part with its symbol and footprint.");
            return;
        }
        let mut remove = None;
        egui::ScrollArea::vertical()
            .id_salt("lcsc_picks")
            .max_height(ui.available_height())
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, h) in self.picks.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button("Remove").clicked() {
                            remove = Some(i);
                        }
                        let is_selected = self.selected.as_ref() == Some(&h.code);
                        let text = format!("{}  {}", h.code, h.title);
                        let b = egui::Button::selectable(is_selected, text).truncate();
                        if ui.add(b).on_hover_text(&h.description).clicked() {
                            self.selected = Some(h.code.clone());
                        }
                        nav_list::dim(ui, &detail(h));
                    });
                }
            });
        if let Some(i) = remove {
            self.picks.remove(i);
        }
    }

    /// Symbol and footprint of the selected part side by side.
    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        self.update_previews();
        let loading = self.selected.is_some() && self.previews.shown.is_none();
        let p = &mut self.previews;
        let Some(doc) = &p.doc else { return };
        let gap = ui.spacing().item_spacing.x;
        let size = egui::vec2(((ui.available_width() - gap) / 2.0).max(60.0), PREVIEW_HEIGHT);
        // A fixed rectangle: the spinner or a warning never changes the layout.
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), CAPTION_HEIGHT), egui::Sense::hover());
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let mut caption = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
        caption.set_clip_rect(rect.intersect(ui.clip_rect()));
        if loading {
            caption.add(egui::Spinner::new().size(12.0));
            caption.label(RichText::new("Fetching…").color(theme::text_dim()));
        } else if let Some(w) = p.warnings.first() {
            let more = p.warnings.len() - 1;
            let text = if more > 0 { format!("{w} (+{more})") } else { w.clone() };
            caption
                .add(egui::Label::new(RichText::new(text).color(theme::warn())).truncate())
                .on_hover_text(p.warnings.join("\n"));
        }
        let (symbol_hint, footprint_hint) = match (&p.shown, loading) {
            (_, true) => ("", ""),
            (None, _) => ("Click a search result or a pick to preview it", ""),
            (Some(_), _) => ("No symbol", "No footprint"),
        };
        let empty = |hint| p.error.as_deref().map_or(Empty::Hint(hint), Empty::Error);
        let (symbol_empty, footprint_empty) = (empty(symbol_hint), empty(footprint_hint));
        ui.horizontal(|ui| {
            p.symbol_view.ui(ui, &doc.doc, p.symbol, size, symbol_empty);
            p.footprint_view.ui(ui, &doc.doc, p.footprint, size, footprint_empty);
        });
    }
}

/// The result table's column widths: part, package, manufacturer and LCSC number. The
/// columns fit their widest entry on the page (up to a limit).
struct Columns {
    part: f32,
    package: f32,
    manufacturer: f32,
    code: f32,
    class: f32,
}

/// JLCPCB's class of a part, short ("Basic Part" → "Basic").
fn class_label(class: &str) -> &str {
    let class = class.trim();
    class.strip_suffix(" Part").unwrap_or(class)
}

/// What the class column's header explains.
const CLASS_TIP: &str = "JLCPCB's assembly class. Basic parts stay loaded on the assembly machines; \
Extended parts are loaded for each order, for a setup fee per part.";

impl Columns {
    const HEADERS: [&str; 5] = ["Part", "Package", "Manufacturer", "LCSC", "Class"];

    /// Columns for `hits` in rows of `width` (after the Add button).
    fn new(ui: &egui::Ui, hits: &[Hit], width: f32) -> Self {
        let widest = |header: &str, f: &dyn Fn(&Hit) -> &str, max: f32| {
            nav_list::column_width(ui, hits.iter().map(f).chain([header]), max)
        };
        let code = widest(Self::HEADERS[3], &|h| &h.code, 120.0);
        let class = widest(Self::HEADERS[4], &|h| class_label(&h.class), 120.0);
        let mut part = widest(Self::HEADERS[0], &|h| &h.title, 220.0);
        let mut package = widest(Self::HEADERS[1], &|h| &h.package, 130.0);
        let mut manufacturer = widest(Self::HEADERS[2], &|h| &h.manufacturer, 120.0);
        // Too wide: the three shrink alike; room to spare goes to the part.
        let left = width - code - class;
        let natural = part + package + manufacturer;
        if natural > left {
            let k = (left / natural).max(0.2);
            (part, package, manufacturer) = (part * k, package * k, manufacturer * k);
        } else {
            part += left - natural;
        }
        Columns { part, package, manufacturer, code, class }
    }

    fn widths(&self) -> [f32; 5] {
        [self.part, self.package, self.manufacturer, self.code, self.class]
    }

    fn header(&self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (text, w) in Self::HEADERS.iter().zip(self.widths()) {
            let r = nav_list::header_cell(ui, w, text);
            if *text == "Class" {
                r.on_hover_text(CLASS_TIP);
            }
        }
    }

    /// A result's row (after its Add button).
    fn row(&self, ui: &mut egui::Ui, h: &Hit) {
        ui.spacing_mut().item_spacing.x = 0.0;
        let part = nav_list::cell(ui, self.part, RichText::new(&h.title));
        // The full name (it may be cut off) and the description.
        let tip = [&h.title, &h.description].iter().filter(|s| !s.is_empty()).map(|s| s.as_str()).collect::<Vec<_>>();
        if !tip.is_empty() {
            part.on_hover_text(tip.join("\n"));
        }
        let dim = |t: &str| RichText::new(t).color(theme::text_dim());
        nav_list::cell(ui, self.package, dim(&h.package));
        nav_list::cell(ui, self.manufacturer, dim(&h.manufacturer));
        nav_list::cell(ui, self.code, dim(&h.code));
        // Basic parts cost no setup fee: they stand out.
        let class = class_label(&h.class);
        let color = if class == "Basic" { theme::success() } else { theme::text_dim() };
        nav_list::cell(ui, self.class, RichText::new(class).color(color));
    }
}

/// Package and manufacturer of a part.
fn detail(h: &Hit) -> String {
    [&h.package, &h.manufacturer].iter().filter(|s| !s.is_empty()).map(|s| s.as_str()).collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::class_label;

    #[test]
    fn classes_are_shortened() {
        assert_eq!(class_label("Basic Part"), "Basic");
        assert_eq!(class_label("Extended Part"), "Extended");
        assert_eq!(class_label(""), "");
    }
}
