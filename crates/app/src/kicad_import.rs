//! The import window's KiCad source: search KiCad's symbol and footprint libraries, pick symbols
//! (each with the footprints of its variants, making a part) and lone footprints, and
//! import them into a library.
//!
//! The libraries searched are KiCad's downloaded ones (see [`kicad::download`]) or else an
//! installed KiCad's, plus folders added by hand or with `--kicad`. Downloads and update
//! checks run on a background thread, polled every frame by [`KicadImport::poll`].

use egui::RichText;
use kicad::Fit;
use kicad::download;
use kicad::import::{Request, pin_numbers};
use kicad::preview::PreviewCache;
use session::KicadLibraries;
use session::kicad_libs::Remote;
use view::LibraryDoc;
use view::item::Item;

use crate::fields::{self, hint};
use crate::nav_list;
use crate::preview::{Empty, Preview};
use crate::theme;

const RESULT_LIMIT: usize = 400;
/// Matches counted for the Parts panel (more show as "1000+").
pub const MATCH_LIMIT: usize = 1000;

/// What the KiCad libraries have for a Parts panel search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KicadMatches {
    /// The libraries are being scanned.
    Scanning,
    /// None installed or downloaded.
    NoLibraries,
    /// No query: the libraries are there.
    Available,
    /// Matches of the query (at most [`MATCH_LIMIT`]).
    Found(usize),
}
/// Height of the preview boxes under the selection.
const PREVIEW_HEIGHT: f32 = 180.0;
/// Height of the names over the preview boxes.
const CAPTION_HEIGHT: f32 = 18.0;

/// `Lib:Name` of the symbol and footprint previewed.
type PreviewTarget = (Option<String>, Option<String>);

/// The selected row of the window's lists; it is what the previews show.
#[derive(Clone, PartialEq, Eq)]
enum Selected {
    /// A symbol search result, with its suggested footprint.
    SymbolResult {
        name: String,
        footprint: Option<String>,
    },
    FootprintResult(String),
    /// A footprint in a pick's list.
    Candidate {
        pick: String,
        footprint: String,
    },
    /// A lone footprint to import.
    Lone(String),
}

/// Previews of the selection (else the active pick): KiCad items converted (and
/// cached), shown from a scratch library.
#[derive(Default)]
struct Previews {
    cache: PreviewCache,
    /// What `doc` holds.
    shown: Option<PreviewTarget>,
    doc: Option<LibraryDoc>,
    symbol: (Option<Item>, Option<String>),
    footprint: (Option<Item>, Option<String>),
    symbol_view: Preview,
    footprint_view: Preview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Symbols,
    Footprints,
}

/// A symbol picked for import.
struct Pick {
    symbol: String,
    description: String,
    units: usize,
    pins: usize,
    /// Footprints offered: the default and those used by hand, then the filter matches
    /// best first. Each checked one becomes a variant; none checked: a part without
    /// footprint, kept off the board.
    candidates: Vec<Candidate>,
    /// Also list footprints missing pins (always when none fits).
    show_missing: bool,
    /// Why this symbol won't be imported (power symbols, hidden power pins).
    refused: Option<String>,
}

struct Candidate {
    name: String,
    /// How its pads fit the pins (`None`: not readable).
    fit: Option<Fit>,
    checked: bool,
}

impl Candidate {
    /// Listed unless it misses pins and those are hidden (checked ones always are).
    fn listed(&self, show_missing: bool) -> bool {
        self.checked || show_missing || self.fit.is_none_or(Fit::fits)
    }
}

impl Pick {
    /// The footprints of the variants, in list order.
    fn chosen(&self) -> impl Iterator<Item = &String> {
        self.candidates.iter().filter(|c| c.checked).map(|c| &c.name)
    }

    /// Add a footprint (chosen in the footprint search) at the top, checked.
    fn use_footprint(&mut self, name: String, fit: Option<Fit>) {
        match self.candidates.iter_mut().find(|c| c.name == name) {
            Some(c) => c.checked = true,
            None => self.candidates.insert(0, Candidate { name, fit, checked: true }),
        }
    }
}

/// Short note on a footprint's pad fit.
fn fit_note(fit: Option<Fit>) -> Option<String> {
    match fit? {
        Fit::Exact => None,
        Fit::Extra(1) => Some("+1 pad".into()),
        Fit::Extra(n) => Some(format!("+{n} pads")),
        Fit::Missing(1) => Some("1 pin without pad".into()),
        Fit::Missing(n) => Some(format!("{n} pins without pad")),
    }
}

/// What the application should do after the window was drawn.
pub enum ImportAction {
    /// Import into the library with this key, or into a new library (`None`).
    Import(Option<u64>, Request),
    /// Insert fetched LCSC parts (desktop only).
    #[cfg(not(target_arch = "wasm32"))]
    Lcsc(crate::lcsc_import::Done),
    /// Show Settings → Libraries (folders, downloads, LCSC).
    Settings,
}

/// LCSC parts are offered (Settings → Libraries; never in the browser).
static LCSC_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(!cfg!(target_arch = "wasm32"));

/// Are LCSC parts offered (import window, Parts panel, menus, agents)? When not, nothing
/// asks EasyEDA's API.
pub fn lcsc_enabled() -> bool {
    !cfg!(target_arch = "wasm32") && LCSC_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// What LCSC has for a Parts panel search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LcscMatches {
    /// Waiting for a pause in typing, or for the answer.
    Searching,
    Found(usize),
    /// The search failed (offline): why.
    Failed(String),
}

/// Where the window imports from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Kicad,
    Lcsc,
}

pub struct KicadImport {
    pub open: bool,
    /// The libraries' generation what is shown was made from.
    seen: u64,
    /// The Parts panel's last count: query, footprints, matches.
    counted: Option<(String, bool, KicadMatches)>,
    query: String,
    kind: Kind,
    results: Vec<String>,
    results_for: Option<(String, Kind)>,
    picks: Vec<Pick>,
    footprints: Vec<String>,
    /// Pick that receives footprints chosen in the footprint search.
    active: Option<usize>,
    /// Target library key; `None` = a new library.
    pub target: Option<u64>,
    error: Option<String>,
    /// The selected row (`None`: the previews show the active pick).
    selected: Option<Selected>,
    /// Scroll the "To import" list to this item next frame (just added).
    reveal: Option<Reveal>,
    previews: Previews,
    pub origin: Origin,
    #[cfg(not(target_arch = "wasm32"))]
    pub lcsc: crate::lcsc_import::LcscImport,
}

/// An item of the "To import" list to scroll into view.
#[derive(Clone, PartialEq, Eq)]
enum Reveal {
    Pick(String),
    Lone(String),
}

/// Lays out the rest of a source's page: `f(ui, true)` draws the bottom row (target and
/// import, under a separator), then `f(ui, false)` the middle, in exactly the height left.
/// Nothing is estimated, so the window never grows by itself (it is centred: it would move).
pub fn fill_above_bottom_row(ui: &mut egui::Ui, mut f: impl FnMut(&mut egui::Ui, bool)) {
    let size = ui.available_size();
    ui.allocate_ui_with_layout(size, egui::Layout::bottom_up(egui::Align::Min), |ui| {
        ui.set_min_size(size);
        ui.horizontal_wrapped(|ui| f(ui, true));
        ui.separator();
        let middle = ui.available_size();
        ui.allocate_ui_with_layout(middle, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(middle);
            f(ui, false);
        });
    });
}

/// The parts of a source's page, laid out alike for every source.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Area {
    /// A line about the source, with the library settings button ([`summary_row`]).
    Summary,
    /// The results' table, with a [`status_row`] under it.
    Results,
    /// What will be imported.
    Selection,
    /// The target library and the import button.
    Bottom,
}

/// The share of the width the results get (the selection has the rest).
const RESULTS_SHARE: f32 = 0.6;

/// Lays out a source's page, the same for every source so switching moves nothing: the
/// summary in a row of fixed height, the results and the selection side by side, the
/// bottom row. `f` draws each [`Area`].
pub fn source_layout(ui: &mut egui::Ui, mut f: impl FnMut(&mut egui::Ui, Area)) {
    fixed_row(ui, |ui| f(ui, Area::Summary));
    ui.separator();
    fill_above_bottom_row(ui, |ui, bottom| {
        if bottom {
            f(ui, Area::Bottom);
            return;
        }
        let height = ui.available_height();
        let gap = ui.spacing().item_spacing.x;
        let left = ((ui.available_width() - gap) * RESULTS_SHARE).round();
        let right = ui.available_width() - gap - left;
        ui.horizontal_top(|ui| {
            let layout = egui::Layout::top_down(egui::Align::Min);
            for (width, area) in [(left, Area::Results), (right, Area::Selection)] {
                ui.allocate_ui_with_layout(egui::vec2(width, height), layout, |ui| {
                    ui.set_width(width);
                    f(ui, area);
                });
            }
        });
    });
}

/// A row of a widget's height across the width, whatever `f` puts in it.
fn fixed_row(ui: &mut egui::Ui, f: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ui.spacing().interact_size.y), egui::Sense::hover());
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    f(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout)));
}

/// The summary: `text`, and the library settings button on the right (`strong`: the
/// source needs them). Returns whether it was clicked.
pub fn summary_row(ui: &mut egui::Ui, text: RichText, strong: bool) -> bool {
    let mut clicked = false;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let label = RichText::new("Library settings…");
        let label = if strong { label.strong() } else { label };
        clicked = ui.button(label).on_hover_text("Settings → Libraries").clicked();
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(text).truncate());
        });
    });
    clicked
}

/// The height a [`status_row`] takes under a table, with the gap above it.
pub fn status_row_height(ui: &egui::Ui) -> f32 {
    ui.spacing().interact_size.y + ui.spacing().item_spacing.y
}

/// The row under the results' table: `count` on the left, `controls` on the right.
pub fn status_row(ui: &mut egui::Ui, count: impl FnOnce(&mut egui::Ui), controls: impl FnOnce(&mut egui::Ui)) {
    fixed_row(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            controls(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), count);
        });
    });
}

/// "Import into" and the library combo box (`None`: a new library).
pub fn target_combo(ui: &mut egui::Ui, salt: &str, target: &mut Option<u64>, libraries: &[(u64, String)]) {
    ui.label("Import into");
    let mut options: Vec<(Option<u64>, String)> = vec![(None, "New library".into())];
    options.extend(libraries.iter().map(|(k, n)| (Some(*k), n.clone())));
    if target.is_some_and(|t| !libraries.iter().any(|l| l.0 == t)) {
        *target = None;
    }
    if let Some(t) = fields::combo(ui, salt, target, &options) {
        *target = t;
    }
}

/// The import button's text.
pub fn import_label(n: usize) -> String {
    format!("Import {n} item{}", if n == 1 { "" } else { "s" })
}

/// The search field (lists hand the focus back to it on Esc).
pub fn search_id() -> egui::Id {
    egui::Id::unique("kicad_search")
}

impl KicadImport {
    pub fn new(#[cfg(not(target_arch = "wasm32"))] lcsc: std::sync::Arc<session::lcsc::Lcsc>) -> Self {
        KicadImport {
            open: false,
            seen: 0,
            counted: None,
            query: String::new(),
            kind: Kind::Symbols,
            results: Vec::new(),
            results_for: None,
            picks: Vec::new(),
            footprints: Vec::new(),
            active: None,
            target: None,
            error: None,
            selected: None,
            reveal: None,
            previews: Previews::default(),
            origin: Origin::Kicad,
            #[cfg(not(target_arch = "wasm32"))]
            lcsc: crate::lcsc_import::LcscImport::new(lcsc),
        }
    }

    /// Open the window on `origin`.
    pub fn open_on(&mut self, origin: Origin) {
        self.origin = if lcsc_enabled() { origin } else { Origin::Kicad };
        self.open = true;
    }

    /// Offer LCSC parts or not (the setting changed).
    pub fn set_lcsc(&mut self, on: bool) {
        LCSC_ON.store(on, std::sync::atomic::Ordering::Relaxed);
        if !lcsc_enabled() {
            self.origin = Origin::Kicad;
        }
    }

    /// LCSC's matches of a Parts panel `query` (`None`: LCSC is off, or no query).
    pub fn lcsc_matches(&mut self, ctx: &egui::Context, query: &str) -> Option<LcscMatches> {
        #[cfg(not(target_arch = "wasm32"))]
        if lcsc_enabled() {
            return self.lcsc.match_count(ctx, query);
        }
        let _ = (ctx, query);
        None
    }

    /// Open the window on `origin` searching `query` (`footprints`: KiCad's footprints).
    pub fn open_searching(&mut self, origin: Origin, query: &str, footprints: bool) {
        self.open_with(query, footprints);
        self.open_on(origin);
        #[cfg(not(target_arch = "wasm32"))]
        if self.origin == Origin::Lcsc {
            self.lcsc.set_query(query.trim());
        }
    }

    pub fn set_query(&mut self, query: &str, footprints: bool) {
        self.query = query.to_string();
        self.kind = if footprints { Kind::Footprints } else { Kind::Symbols };
    }

    /// Picked symbols and footprints (for startup automation).
    pub fn has_picks(&self) -> bool {
        !self.picks.is_empty() || !self.footprints.is_empty()
    }

    pub fn pending_request(&self) -> Request {
        self.request()
    }

    /// Open the window searching `query` (symbols, or `footprints`).
    pub fn open_with(&mut self, query: &str, footprints: bool) {
        self.set_query(query.trim(), footprints);
        self.open = true;
    }

    /// Drop the converted items (the libraries changed, or the window closed).
    fn forget_previews(&mut self) {
        let p = &mut self.previews;
        p.cache.clear();
        p.shown = None;
        p.doc = None;
    }

    /// What the previews show: the selected row, else the active pick.
    fn preview_target(&self) -> PreviewTarget {
        match &self.selected {
            Some(Selected::SymbolResult { name, footprint }) => return (Some(name.clone()), footprint.clone()),
            Some(Selected::FootprintResult(f) | Selected::Lone(f)) => return (None, Some(f.clone())),
            Some(Selected::Candidate { pick, footprint }) => return (Some(pick.clone()), Some(footprint.clone())),
            None => {}
        }
        match self.active.and_then(|i| self.picks.get(i)) {
            Some(p) => (Some(p.symbol.clone()), p.chosen().next().cloned()),
            None => (None, None),
        }
    }

    pub fn pick_footprint(&mut self, full: &str) {
        self.reveal = Some(Reveal::Lone(full.to_string()));
        if !self.footprints.iter().any(|f| f == full) {
            self.footprints.push(full.to_string());
        }
    }

    fn request(&self) -> Request {
        Request {
            symbols: self
                .picks
                .iter()
                .filter(|p| p.refused.is_none())
                .map(|p| (p.symbol.clone(), p.chosen().cloned().collect()))
                .collect(),
            footprints: self.footprints.clone(),
        }
    }

    /// Clear the selection after an import (the application shows the result).
    pub fn finish(&mut self) {
        self.picks.clear();
        self.footprints.clear();
        self.active = None;
    }

    fn picks_ui(&mut self, ui: &mut egui::Ui) {
        crate::fields::section(ui, "To import", None);
        if self.picks.is_empty() && self.footprints.is_empty() {
            hint(ui, "Add symbols (they become parts, a variant per checked footprint) or lone footprints.");
            return;
        }
        let mut remove = None;
        let mut remove_fp = None;
        let mut select = None;
        let mut escape = false;
        let selected = self.selected.clone();
        let reveal = self.reveal.take();
        // Scrolls so the whole item shows, its top if it is taller than the list.
        let scroll_to = |ui: &mut egui::Ui, rect: egui::Rect| {
            let fits = rect.height() <= ui.clip_rect().height();
            ui.scroll_to_rect(rect, (!fits).then_some(egui::Align::Min));
        };
        egui::ScrollArea::vertical()
            .id_salt("kicad_picks")
            .max_height(ui.available_height())
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, p) in self.picks.iter_mut().enumerate() {
                    let active = self.active == Some(i);
                    let frame = egui::Frame::group(ui.style()).fill(theme::panel()).inner_margin(egui::Margin::same(6));
                    // The card senses clicks before its children are added, so its buttons
                    // and combo stay on top (the widget added last wins).
                    let sense = egui::UiBuilder::new().sense(egui::Sense::click());
                    let r = ui.scope_builder(sense, |ui| {
                        frame.show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if ui.button("Remove").clicked() {
                                    remove = Some(i);
                                }
                                let units = if p.units > 1 { format!(", {} units", p.units) } else { String::new() };
                                let pins = if p.pins == 1 { "1 pin".to_string() } else { format!("{} pins", p.pins) };
                                ui.label(RichText::new(format!("{pins}{units}")).color(theme::text_dim()));
                                ui.add(egui::Label::new(RichText::new(&p.symbol).strong()).truncate());
                            });
                            if !p.description.is_empty() {
                                ui.label(RichText::new(&p.description).color(theme::text_dim()).small());
                            }
                            if let Some(why) = &p.refused {
                                ui.label(RichText::new(why).color(theme::warn()));
                                return;
                            }
                            let in_pick = match &selected {
                                Some(Selected::Candidate { pick, footprint }) if *pick == p.symbol => {
                                    Some(footprint.as_str())
                                }
                                _ => None,
                            };
                            let (s, esc) = footprints_ui(ui, p, in_pick);
                            escape |= esc;
                            if let Some(f) = s {
                                select = Some(Selected::Candidate { pick: p.symbol.clone(), footprint: f });
                            }
                        })
                    });
                    if reveal.as_ref() == Some(&Reveal::Pick(p.symbol.clone())) {
                        scroll_to(ui, r.response.rect);
                    }
                    if active {
                        // Drawn over the card's own 1 pt border, so the layout doesn't move.
                        let radius = ui.visuals().widgets.noninteractive.corner_radius;
                        let stroke = egui::Stroke::new(2.0, theme::accent());
                        ui.painter().rect_stroke(r.response.rect, radius, stroke, egui::StrokeKind::Inside);
                    }
                    // Any click inside the card (also on its widgets) makes it the active pick.
                    let pressed = ui.input(|i| i.pointer.primary_clicked().then(|| i.pointer.interact_pos()).flatten());
                    if r.response.clicked() || pressed.is_some_and(|p| r.response.rect.contains(p)) {
                        self.active = Some(i);
                        self.selected = None;
                    }
                }
                for (i, f) in self.footprints.iter().enumerate() {
                    let row = ui.horizontal(|ui| {
                        if ui.button("Remove").clicked() {
                            remove_fp = Some(i);
                        }
                        ui.label(RichText::new("Footprint").color(theme::text_dim()));
                        let is_selected = selected == Some(Selected::Lone(f.clone()));
                        let b = egui::Button::selectable(is_selected, f.as_str()).truncate();
                        if ui.add(b).on_hover_text("Click to preview").clicked() {
                            select = Some(Selected::Lone(f.clone()));
                        }
                    });
                    if reveal.as_ref() == Some(&Reveal::Lone(f.clone())) {
                        scroll_to(ui, row.response.rect);
                    }
                }
            });
        if let Some(i) = remove {
            self.picks.remove(i);
            // The active pick moves with the list; removing it activates its neighbour.
            let n = self.picks.len();
            self.active = self.active.map(|a| if a > i { a - 1 } else { a }).filter(|&a| a < n);
        }
        // After the cards' own clicks, which select their pick.
        if select.is_some() {
            self.selected = select;
        }
        if escape {
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        if let Some(i) = remove_fp {
            self.footprints.remove(i);
        }
    }
}

/// The import window with the KiCad libraries it shows, for the length of a borrow.
pub struct KicadUi<'a> {
    pub libs: &'a mut KicadLibraries,
    pub win: &'a mut KicadImport,
}

impl<'a> KicadUi<'a> {
    pub fn of(libs: &'a mut KicadLibraries, win: &'a mut KicadImport) -> Self {
        KicadUi { libs, win }
    }

    /// Drop what was made from a catalog that is gone (folders changed, a download ended).
    fn follow(&mut self) {
        if self.win.seen != self.libs.generation() {
            self.win.seen = self.libs.generation();
            self.win.counted = None;
            self.win.results_for = None;
            self.win.forget_previews();
        }
    }

    /// How many KiCad symbols (`footprints`: footprints) match `query`, without blocking:
    /// the first call scans the libraries in the background.
    pub fn match_count(&mut self, ctx: &egui::Context, query: &str, footprints: bool) -> KicadMatches {
        self.follow();
        let Some(c) = self.libs.try_catalog() else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return KicadMatches::Scanning;
        };
        let query = query.trim();
        if let Some((q, f, m)) = &self.win.counted
            && q == query
            && *f == footprints
        {
            return *m;
        }
        let total = if footprints { c.footprint_count() } else { c.symbol_count() };
        let m = if total == 0 {
            KicadMatches::NoLibraries
        } else if query.is_empty() {
            KicadMatches::Available
        } else {
            let found =
                if footprints { c.search_footprints(query, MATCH_LIMIT) } else { c.search_symbols(query, MATCH_LIMIT) };
            KicadMatches::Found(found.len())
        };
        self.win.counted = Some((query.to_string(), footprints, m));
        m
    }

    /// Convert the previewed items when the target changed.
    fn update_previews(&mut self) {
        let target = self.win.preview_target();
        if self.win.previews.shown.as_ref() == Some(&target) {
            return;
        }
        let catalog = self.libs.catalog();
        let p = &mut self.win.previews;
        let mut lib = model::Library::new("KiCad preview");
        p.symbol = (None, None);
        p.footprint = (None, None);
        if let Some(name) = &target.0 {
            match p.cache.symbol(catalog, name) {
                Ok(s) => {
                    p.symbol.0 = Some(Item::Symbol(s.id));
                    lib.symbols.insert(s);
                }
                Err(e) => p.symbol.1 = Some(e),
            }
        }
        if let Some(name) = &target.1 {
            match p.cache.footprint(catalog, name) {
                Ok(f) => {
                    p.footprint.0 = Some(Item::Footprint(f.id));
                    lib.footprints.insert(f);
                }
                Err(e) => p.footprint.1 = Some(e),
            }
        }
        p.doc = Some(LibraryDoc::new(lib));
        p.symbol_view.invalidate();
        p.footprint_view.invalidate();
        p.shown = Some(target);
    }

    /// Symbol and footprint previews side by side.
    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        self.update_previews();
        let p = &mut self.win.previews;
        let Some(doc) = &p.doc else { return };
        let gap = ui.spacing().item_spacing.x;
        let size = egui::vec2(((ui.available_width() - gap) / 2.0).max(60.0), PREVIEW_HEIGHT);
        let (symbol_hint, footprint_hint) = match &p.shown {
            Some((None, None)) | None => ("Click a search result or a pick to preview it", ""),
            Some((None, Some(_))) => ("No symbol", ""),
            Some((Some(_), None)) => ("", "No footprint"),
            Some(_) => ("", ""),
        };
        fn empty<'a>(error: &'a Option<String>, hint: &'a str) -> Empty<'a> {
            error.as_deref().map_or(Empty::Hint(hint), Empty::Error)
        }
        let names = p.shown.clone().unwrap_or_default();
        // A fixed line even when empty, so the boxes don't move.
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), CAPTION_HEIGHT), egui::Sense::hover());
        for (i, name) in [&names.0, &names.1].into_iter().enumerate() {
            let left = rect.left() + i as f32 * (size.x + gap);
            let r = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(size.x, CAPTION_HEIGHT));
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(layout));
            if let Some(n) = name {
                ui.add(egui::Label::new(RichText::new(n).color(theme::text_dim())).truncate());
            }
        }
        ui.horizontal(|ui| {
            p.symbol_view.ui(ui, &doc.doc, p.symbol.0, size, empty(&p.symbol.1, symbol_hint));
            p.footprint_view.ui(ui, &doc.doc, p.footprint.0, size, empty(&p.footprint.1, footprint_hint));
        });
    }

    /// Add a symbol to the selection with its suggested footprint.
    pub fn pick_symbol(&mut self, full: &str) {
        // Picked already: make it the active one.
        self.win.reveal = Some(Reveal::Pick(full.to_string()));
        if let Some(i) = self.win.picks.iter().position(|p| p.symbol == full) {
            self.win.active = Some(i);
            return;
        }
        let catalog = self.libs.catalog();
        match catalog.load_symbol(full) {
            Ok(sym) => {
                let pins = pin_numbers(&sym);
                let mut candidates: Vec<Candidate> = kicad::import::suggested_footprints(catalog, &sym)
                    .into_iter()
                    .map(|name| Candidate { fit: catalog.footprint_fit(&name, &pins), name, checked: true })
                    .collect();
                for (name, fit) in catalog.ranked_footprints(&sym.fp_filters, &pins) {
                    if !candidates.iter().any(|c| c.name == name) {
                        candidates.push(Candidate { name, fit: Some(fit), checked: false });
                    }
                }
                let show_missing = !candidates.iter().any(|c| c.fit.is_none_or(Fit::fits));
                self.win.picks.push(Pick {
                    symbol: full.to_string(),
                    description: sym.description.clone(),
                    units: sym.units.len(),
                    pins: pins.len(),
                    candidates,
                    show_missing,
                    refused: if sym.power {
                        Some("Power symbol: place it with the Power tool (P); it will not be imported.".into())
                    } else {
                        sym.hidden_power_error().map(|e| format!("Not imported: {e}."))
                    },
                });
                self.win.active = Some(self.win.picks.len() - 1);
                self.win.error = None;
            }
            Err(e) => self.win.error = Some(e.to_string()),
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context, libraries: &[(u64, String)]) -> Option<ImportAction> {
        self.follow();
        // An LCSC import finishes also when the window was closed or switched.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(done) = self.win.lcsc.poll(ctx) {
            return Some(ImportAction::Lcsc(done));
        }
        if !self.win.open {
            if self.win.previews.doc.is_some() {
                self.win.forget_previews();
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.win.lcsc.forget_previews();
            return None;
        }
        let mut open = self.win.open;
        let action = theme::window(ctx, "Import parts", &mut open, [980.0, 780.0], |ui| {
            // One search for both sources: switching keeps the query. Arrows and Enter in
            // the field move and add in the source's results.
            let hint_text = match (self.win.origin, self.win.kind) {
                (Origin::Kicad, Kind::Symbols) => "Search symbols, e.g. \"device r\", \"lm358\", \"stm32f103\"",
                (Origin::Kicad, Kind::Footprints) => "Search footprints, e.g. \"soic-8\", \"0603\"",
                (Origin::Lcsc, _) => "Search LCSC, e.g. \"ne555\", \"0603 10k\", or a part number: \"C25804\"",
            };
            let keys = nav_list::field_keys(ui, search_id());
            crate::fields::search_field(ui, &mut self.win.query, |e| e.id(search_id()).hint_text(hint_text));
            if lcsc_enabled() {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.win.origin, Origin::Kicad, "KiCad libraries");
                    ui.selectable_value(&mut self.win.origin, Origin::Lcsc, "LCSC");
                });
            } else {
                self.win.origin = Origin::Kicad;
            }
            match self.win.origin {
                Origin::Kicad => self.contents(ui, libraries, keys),
                #[cfg(not(target_arch = "wasm32"))]
                Origin::Lcsc => self.win.lcsc.contents(ui, libraries, &mut self.win.target, &self.win.query, keys),
                #[cfg(target_arch = "wasm32")]
                Origin::Lcsc => {
                    let _ = keys;
                    hint(ui, "LCSC parts are imported in the desktop application.");
                    None
                }
            }
        });
        self.win.open = open;
        action.flatten()
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        libraries: &[(u64, String)],
        keys: nav_list::Keys,
    ) -> Option<ImportAction> {
        let mut action = None;
        let mut keys = Some(keys);
        source_layout(ui, |ui, area| match area {
            Area::Summary => {
                if summary_row(ui, self.summary(), self.counts().is_some_and(|c| c.0 + c.2 == 0)) {
                    action = Some(ImportAction::Settings);
                }
            }
            Area::Results => self.search_ui(ui, keys.take().unwrap_or_default()),
            Area::Selection => self.selection_ui(ui),
            Area::Bottom => {
                target_combo(ui, "kicad_target", &mut self.win.target, libraries);
                let req = self.win.request();
                let n = req.symbols.len() + req.footprints.len();
                if ui.add_enabled(n > 0, egui::Button::new(RichText::new(import_label(n)).strong())).clicked() {
                    action = Some(ImportAction::Import(self.win.target, req));
                }
                if (!self.win.picks.is_empty() || !self.win.footprints.is_empty()) && ui.button("Clear").clicked() {
                    self.win.picks.clear();
                    self.win.footprints.clear();
                    self.win.active = None;
                }
            }
        });
        action
    }

    /// Symbols, their libraries, footprints, theirs (`None`: not scanned yet).
    fn counts(&self) -> Option<(usize, usize, usize, usize)> {
        let c = self.libs.scanned()?;
        Some((c.symbol_count(), c.symbol_libs.len(), c.footprint_count(), c.footprint_libs.len()))
    }

    /// The window's line about the libraries: a download running, what was found.
    fn summary(&mut self) -> RichText {
        if let Some(bytes) = self.libs.downloading() {
            let mb = bytes as f64 / 1e6;
            return RichText::new(format!("Downloading KiCad libraries… {mb:.1} MB")).color(theme::text_dim());
        }
        self.libs.catalog();
        match self.counts() {
            Some((0, _, 0, _)) | None => {
                let how = if cfg!(target_arch = "wasm32") { "add folders" } else { "download them or add folders" };
                RichText::new(format!("No KiCad libraries found: {how} in the library settings.")).color(theme::warn())
            }
            Some((syms, sym_libs, fps, fp_libs)) => {
                let text = format!("{syms} symbols in {sym_libs} libraries, {fps} footprints in {fp_libs} libraries");
                RichText::new(text).color(theme::text_dim())
            }
        }
    }

    /// Settings → Libraries: what was found, Rescan, and the download with its progress,
    /// the offer when nothing is installed, and updates.
    pub fn settings_ui(&mut self, ui: &mut egui::Ui) {
        self.follow();
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(self.summary_for_settings());
                if ui.button("Rescan").on_hover_text("Look for changed library files").clicked() {
                    self.libs.rescan();
                }
            });
            self.download_ui(ui);
        });
    }

    fn summary_for_settings(&mut self) -> RichText {
        self.libs.catalog();
        match self.counts() {
            Some((0, _, 0, _)) | None => RichText::new("No libraries found").color(theme::warn()),
            Some((syms, sym_libs, fps, fp_libs)) => RichText::new(format!(
                "{syms} symbols in {sym_libs} libraries, {fps} footprints in {fp_libs} libraries"
            )),
        }
    }

    /// Download progress, the download offer, and updates (desktop only).
    fn download_ui(&mut self, ui: &mut egui::Ui) {
        // No downloads in the browser: its libraries are uploaded folders.
        if cfg!(target_arch = "wasm32") || self.libs.root().is_none() {
            return;
        }
        let mb = |b: u64| b as f64 / 1e6;
        if let Some(done) = self.libs.downloading() {
            ui.horizontal(|ui| {
                let total = download::APPROX_DOWNLOAD_BYTES;
                let bar = egui::ProgressBar::new((done as f32 / total as f32).min(0.99))
                    .desired_width(240.0)
                    .text(format!("{:.1} MB of about {:.0} MB", mb(done), mb(total)));
                ui.label("Downloading…");
                ui.add(bar);
                if ui.button("Cancel").clicked() {
                    self.libs.cancel_download();
                }
            });
            return;
        }
        let installed = self.libs.installed();
        ui.horizontal_wrapped(|ui| {
            match &installed {
                Some(i) => {
                    ui.label(
                        RichText::new(format!("Downloaded KiCad libraries {}", i.version)).color(theme::text_dim()),
                    );
                }
                None => {
                    let offer = format!(
                        "Download KiCad {}.x libraries ({:.0} MB download, {:.0} MB on disk)",
                        download::SUPPORTED_MAJOR,
                        mb(download::APPROX_DOWNLOAD_BYTES),
                        mb(download::APPROX_DISK_BYTES)
                    );
                    if ui
                        .button(offer)
                        .on_hover_text("KiCad's official symbols and footprints, without 3D models")
                        .clicked()
                    {
                        let _ = self.libs.start_download(false, None);
                    }
                }
            }
            match self.libs.remote() {
                Remote::Idle if installed.is_some() => {
                    if ui.link("Check for updates").clicked() {
                        self.libs.check_updates();
                    }
                }
                Remote::Idle => {}
                Remote::Checking(_) => {
                    ui.spinner();
                    ui.label(RichText::new("Checking…").color(theme::text_dim()));
                }
                Remote::UpToDate => {
                    ui.label(RichText::new("Up to date").color(theme::success()));
                }
                Remote::Available(v) => {
                    let v = v.clone();
                    if ui.button(format!("Update to {v}")).clicked() {
                        let _ = self.libs.start_download(true, Some(v));
                    }
                }
                Remote::Failed(e) => {
                    ui.label(RichText::new(e).color(theme::warn()));
                    if ui.button("Retry").clicked() {
                        if installed.is_some() {
                            self.libs.check_updates();
                        } else {
                            let _ = self.libs.start_download(false, None);
                        }
                    }
                }
            }
        });
    }

    /// The results of the window's search, with their count and the kind searched below;
    /// `field_keys`: the keys the search field passes on.
    fn search_ui(&mut self, ui: &mut egui::Ui, field_keys: nav_list::Keys) {
        let key = (self.win.query.clone(), self.win.kind);
        if self.win.results_for.as_ref() != Some(&key) {
            let q = self.win.query.trim().to_string();
            let kind = self.win.kind;
            let c = self.libs.catalog();
            self.win.results = match kind {
                _ if q.is_empty() => Vec::new(),
                Kind::Symbols => c.search_symbols(&q, RESULT_LIMIT),
                Kind::Footprints => c.search_footprints(&q, RESULT_LIMIT),
            };
            self.win.results_for = Some(key);
        }
        let mut add = None;
        let mut assign = None;
        let kind = self.win.kind;
        let selected = self.win.results.iter().position(|r| match (&self.win.selected, kind) {
            (Some(Selected::SymbolResult { name, .. }), Kind::Symbols) => name == r,
            (Some(Selected::FootprintResult(f)), Kind::Footprints) => f == r,
            _ => false,
        });
        let active = self.win.active.and_then(|i| self.win.picks.get(i)).map(|p| p.symbol.clone());
        let results = &self.win.results;
        // The results on an inset filling the column's height.
        const MARGIN: i8 = 2;
        // A table: library and name, after the buttons. Rows are inset by the frame's
        // margin and the list's own 4 pt.
        let mut buttons = nav_list::button_width(ui, "Add");
        if kind == Kind::Footprints && active.is_some() {
            buttons += nav_list::button_width(ui, "Use");
        }
        let row = ui.available_width() - 2.0 * f32::from(MARGIN) - 8.0 - buttons;
        let libs = results.iter().map(|r| r.split_once(':').map_or("", |(l, _)| l));
        let lib_width = nav_list::column_width(ui, libs.chain(["Library"]), (row / 2.0).min(260.0));
        let name_width = (row - lib_width).max(40.0);
        let name_header = if kind == Kind::Symbols { "Symbol" } else { "Footprint" };
        if !results.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(f32::from(MARGIN) + 4.0 + buttons);
                ui.spacing_mut().item_spacing.x = 0.0;
                nav_list::header_cell(ui, lib_width, "Library");
                nav_list::header_cell(ui, name_width, name_header);
            });
        }
        let height = ui.available_height() - 2.0 * f32::from(MARGIN) - status_row_height(ui);
        let out = egui::Frame::NONE
            .fill(theme::panel_dark())
            .corner_radius(4)
            .inner_margin(egui::Margin::same(MARGIN))
            .show(ui, |ui| {
                ui.set_min_height(height);
                nav_list::show(
                    ui,
                    egui::Id::unique("kicad_results"),
                    results.len(),
                    selected,
                    height,
                    false,
                    field_keys,
                    |ui, i| {
                        let r = &results[i];
                        if ui.button("Add").clicked() {
                            add = Some(r.clone());
                        }
                        if kind == Kind::Footprints
                            && let Some(sym) = &active
                            && ui.button("Use").on_hover_text(format!("Add as a footprint variant of {sym}")).clicked()
                        {
                            assign = Some(r.clone());
                        }
                        let (lib, name) = r.split_once(':').unwrap_or(("", r));
                        ui.spacing_mut().item_spacing.x = 0.0;
                        nav_list::cell(ui, lib_width, RichText::new(lib).color(theme::text_dim()));
                        nav_list::cell(ui, name_width, name);
                    },
                )
            })
            .inner;
        let (error, searched, found) = (&self.win.error, !self.win.query.trim().is_empty(), self.win.results.len());
        status_row(
            ui,
            |ui| {
                let what = if kind == Kind::Symbols { "symbol" } else { "footprint" };
                let text = match (error, found) {
                    (Some(e), _) => RichText::new(e).color(theme::warn()),
                    (None, _) if !searched => RichText::new(""),
                    (None, 0) => RichText::new(format!("No {what}s found")).color(theme::text_dim()),
                    (None, 1) => RichText::new(format!("1 {what}")).color(theme::text_dim()),
                    (None, n) if n >= RESULT_LIMIT => {
                        RichText::new(format!("First {n} {what}s; refine the search")).color(theme::text_dim())
                    }
                    (None, n) => RichText::new(format!("{n} {what}s")).color(theme::text_dim()),
                };
                ui.add(egui::Label::new(text).truncate());
            },
            |ui| {
                // Right to left.
                ui.selectable_value(&mut self.win.kind, Kind::Footprints, "Footprints");
                ui.selectable_value(&mut self.win.kind, Kind::Symbols, "Symbols");
            },
        );
        if out.escape {
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        if let Some(i) = out.select {
            let r = self.win.results[i].clone();
            self.win.selected = Some(match kind {
                Kind::Symbols => {
                    let footprint = self.libs.suggested(&r).ok().and_then(|f| f.into_iter().next());
                    Selected::SymbolResult { name: r, footprint }
                }
                Kind::Footprints => Selected::FootprintResult(r),
            });
        }
        if let Some(i) = out.activate {
            add = Some(self.win.results[i].clone());
        }
        match (add, self.win.kind) {
            (Some(r), Kind::Symbols) => self.pick_symbol(&r),
            (Some(r), Kind::Footprints) => self.win.pick_footprint(&r),
            _ => {}
        }
        if let (Some(f), Some(i)) = (assign, self.win.active)
            && i < self.win.picks.len()
        {
            let symbol = self.win.picks[i].symbol.clone();
            let catalog = self.libs.catalog();
            let fit = catalog.load_symbol(&symbol).ok().and_then(|sym| catalog.footprint_fit(&f, &pin_numbers(&sym)));
            self.win.picks[i].use_footprint(f, fit);
        }
    }

    /// The picks above the preview strip.
    fn selection_ui(&mut self, ui: &mut egui::Ui) {
        let list_height = ui.available_height() - PREVIEW_HEIGHT - CAPTION_HEIGHT - 2.0 * ui.spacing().item_spacing.y;
        ui.allocate_ui(egui::vec2(ui.available_width(), list_height), |ui| {
            ui.set_min_height(list_height);
            self.win.picks_ui(ui);
        });
        self.preview_ui(ui);
    }
}

/// Height of a pick's footprint list.
const FOOTPRINT_LIST_HEIGHT: f32 = 132.0;

/// A pick's footprints with a check box each (a variant per checked one), best fitting
/// first. A double click, Enter or Space toggles one. Returns a footprint to select and
/// whether Esc was pressed in the list.
fn footprints_ui(ui: &mut egui::Ui, p: &mut Pick, selected: Option<&str>) -> (Option<String>, bool) {
    let chosen = p.chosen().count();
    let missing = p.candidates.iter().filter(|c| !c.listed(false)).count();
    ui.horizontal(|ui| {
        ui.label("Footprints");
        let text = match chosen {
            0 => "none checked: its components stay off the board".to_string(),
            1 => "1 variant".to_string(),
            n => format!("{n} variants"),
        };
        ui.label(RichText::new(text).color(if chosen == 0 { theme::warn() } else { theme::text_dim() }));
    });
    if p.candidates.is_empty() {
        hint(ui, "No footprint matches; search one under Footprints and press Use.");
        return (None, false);
    }
    let show_missing = p.show_missing;
    let listed: Vec<usize> = (0..p.candidates.len()).filter(|&i| p.candidates[i].listed(show_missing)).collect();
    let current = listed.iter().position(|&i| selected == Some(p.candidates[i].name.as_str()));
    let id = egui::Id::unique(("kicad_fps", &p.symbol));
    let candidates = &mut p.candidates;
    let out = egui::Frame::NONE
        .fill(theme::panel_dark())
        .corner_radius(4)
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            nav_list::show(ui, id, listed.len(), current, FOOTPRINT_LIST_HEIGHT, true, Default::default(), |ui, row| {
                let c = &mut candidates[listed[row]];
                ui.checkbox(&mut c.checked, "");
                if let Some(note) = fit_note(c.fit) {
                    nav_list::dim(ui, &note);
                }
                let color = if c.fit.is_none_or(Fit::fits) { ui.visuals().text_color() } else { theme::warn() };
                nav_list::name(ui, RichText::new(&c.name).color(color));
            })
        })
        .inner;
    if let Some(row) = out.activate {
        let c = &mut p.candidates[listed[row]];
        c.checked = !c.checked;
    }
    if missing > 0 && missing < p.candidates.len() {
        ui.checkbox(&mut p.show_missing, format!("Show {missing} footprint(s) missing pins"));
    } else if missing > 0 {
        hint(ui, "No footprint has a pad for every pin.");
    }
    (out.select.map(|row| p.candidates[listed[row]].name.clone()), out.escape)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sources_import_items() {
        assert_eq!(import_label(0), "Import 0 items");
        assert_eq!(import_label(1), "Import 1 item");
        assert_eq!(import_label(3), "Import 3 items");
    }
}
