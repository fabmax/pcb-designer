//! The Messages panel: schematic problems (ERC), board problems with the design rule
//! check results, library issues, and the last simulation attempt's problems, one tab each (the tabs sit in the panel's title
//! bar, with a badge of how each category is doing). Clicking a message shows its
//! objects.

use editor_core::copper::{CopperItem, Flag};
use editor_core::drc::short_key;
use egui::RichText;
use model::*;
use view::{DocCore, ViewId};

use crate::checks_ui;
use crate::dock::problem_key;
use crate::fields::hint;
use crate::icons::{self, Icon};
use crate::library::LibraryEditor;
use crate::theme;
use crate::units;

/// What a clicked message wants shown.
pub enum Show {
    /// Select objects in a view and centre on `pos`.
    Objects(ViewId, Vec<ObjectId>, Option<Point>),
    /// Open a part in a library tab.
    LibraryPart(u64, Id),
}

/// A tab of the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Category {
    #[default]
    Schematic,
    Board,
    Libraries,
    Simulation,
}

impl Category {
    pub const ALL: [Category; 4] = [Category::Schematic, Category::Board, Category::Libraries, Category::Simulation];

    pub fn label(self) -> &'static str {
        match self {
            Category::Schematic => "Schematic",
            Category::Board => "Board",
            Category::Libraries => "Libraries",
            Category::Simulation => "Simulation",
        }
    }
}

/// How a category is doing: its findings that aren't excluded, by severity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub errors: usize,
    pub warnings: usize,
}

impl Status {
    pub fn is_ok(self) -> bool {
        self.errors == 0 && self.warnings == 0
    }

    fn add(&mut self, severity: Severity) {
        match severity {
            Severity::Error => self.errors += 1,
            Severity::Warning => self.warnings += 1,
            Severity::Ignore => {}
        }
    }
}

/// The status of each category, in [`Category::ALL`] order. Board: live shorts (in the
/// short rule's severity), flagged copper (one warning) and the last DRC's findings;
/// libraries: their issues, as warnings; simulation: the last attempt's errors and warnings.
pub fn status(doc: &DocCore, libraries: &mut [LibraryEditor], sim: Option<&sim::Attempt>) -> [Status; 4] {
    let mut sch = Status::default();
    for p in doc.connectivity().problems.iter().filter(|p| !p.excluded) {
        sch.add(p.severity);
    }
    let mut board = Status::default();
    let short = doc.project().board.drc.severity(ViolationKind::Short);
    for _ in live_shorts(doc) {
        board.add(short);
    }
    if doc.copper().flagged().any(|c| matches!(c.item, CopperItem::Track(_) | CopperItem::Via(_))) {
        board.warnings += 1;
    }
    if let Some(r) = doc.drc() {
        for v in r.violations.iter().filter(|v| !v.excluded) {
            board.add(v.severity);
        }
    }
    let warnings = libraries.iter_mut().map(|l| l.issues().len()).sum();
    let mut simulation = Status::default();
    for p in sim.iter().flat_map(|a| &a.problems) {
        match p.level {
            sim::Level::Error => simulation.errors += 1,
            sim::Level::Warning => simulation.warnings += 1,
            sim::Level::Note => {}
        }
    }
    [sch, board, Status { errors: 0, warnings }, simulation]
}

/// The tab to show when the panel opens: `current`, unless it's fine and another
/// category has problems (errors first).
pub fn tab_to_open(current: Category, status: &[Status; 4]) -> Category {
    let of = |c: Category| status[c as usize];
    if !of(current).is_ok() {
        return current;
    }
    let with = |f: fn(Status) -> bool| Category::ALL.into_iter().find(|&c| f(of(c)));
    with(|s| s.errors > 0).or(with(|s| !s.is_ok())).unwrap_or(current)
}

/// About the width of the tab headers.
pub const TABS_WIDTH: f32 = 390.0;

/// The tab headers (in the title bar): each with its badge. Clicking one shows it.
pub fn tabs_ui(ui: &mut egui::Ui, current: &mut Category, status: &[Status; 4]) {
    ui.spacing_mut().item_spacing.x = 2.0;
    for (c, s) in Category::ALL.into_iter().zip(status) {
        if tab(ui, c.label(), *s, *current == c).clicked() {
            *current = c;
        }
    }
}

/// A tab header: a pill (filled when active) with the label and the badge.
fn tab(ui: &mut egui::Ui, label: &str, status: Status, active: bool) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_color = if active { ui.visuals().strong_text_color() } else { theme::text_dim() };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, text_color);
    let badge_font = egui::FontId::proportional(11.0);
    let (badge_text, badge_color) = match status {
        s if s.is_ok() => (None, theme::success()),
        s if s.errors > 0 => (Some((s.errors + s.warnings).to_string()), theme::error()),
        s => (Some(s.warnings.to_string()), theme::warn()),
    };
    let badge_galley = badge_text.map(|t| ui.painter().layout_no_wrap(t, badge_font, badge_color));
    let badge_w = badge_galley.as_ref().map_or(12.0, |g| g.size().x.max(8.0) + 10.0);
    let (pad, gap, h) = (8.0, 6.0, 22.0);
    let size = egui::vec2(pad + galley.size().x + gap + badge_w + pad, h);
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let fill = if active {
            v.widgets.inactive.weak_bg_fill
        } else if r.hovered() {
            v.widgets.inactive.weak_bg_fill.gamma_multiply(0.5)
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 6, fill);
        let text_pos = egui::pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(text_pos, galley.clone(), text_color);
        let badge = egui::Rect::from_min_size(
            egui::pos2(text_pos.x + galley.size().x + gap, rect.center().y - 8.0),
            egui::vec2(badge_w, 16.0),
        );
        match badge_galley {
            None => icons::paint(ui.painter(), badge.shrink(1.0), Icon::Check, badge_color),
            Some(g) => {
                ui.painter().rect_filled(badge, 8, badge_color.gamma_multiply(theme::BADGE_TINT));
                let pos = badge.center() - g.size() / 2.0;
                ui.painter().galley(pos, g, badge_color);
            }
        }
    }
    let tip = match status {
        s if s.is_ok() => "No problems".to_string(),
        s => [(s.errors, "error"), (s.warnings, "warning")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, what)| format!("{n} {what}{}", if n == 1 { "" } else { "s" }))
            .collect::<Vec<_>>()
            .join(", "),
    };
    r.on_hover_text(tip)
}

/// Keys of all current messages (for the unseen-messages badge). Excluded findings don't
/// count.
pub fn keys(doc: &DocCore, libraries: &mut [LibraryEditor], sim: Option<&sim::Attempt>) -> Vec<u64> {
    let mut keys: Vec<u64> =
        doc.connectivity().problems.iter().filter(|p| !p.excluded).map(|p| problem_key("sch", &p.key)).collect();
    keys.extend(live_shorts(doc).map(|(nets, at)| problem_key("short", &format!("{nets:?}{at:?}"))));
    keys.extend(doc.copper().flagged().map(|c| problem_key("flag", &format!("{:?}", c.item.object()))));
    if let Some(r) = doc.drc() {
        keys.extend(r.violations.iter().filter(|v| !v.excluded).map(|v| problem_key("drc", &v.key)));
    }
    for l in libraries {
        let name = l.lib.name().to_string();
        keys.extend(l.issues().iter().map(|(_, m)| problem_key(&name, m)));
    }
    let sim_problems = sim.iter().flat_map(|a| &a.problems).filter(|p| p.level != sim::Level::Note);
    keys.extend(sim_problems.map(|p| problem_key("sim", &p.message)));
    keys
}

/// The live board shorts the DRC settings don't ignore or exclude.
fn live_shorts(doc: &DocCore) -> impl Iterator<Item = &(Vec<String>, Point)> {
    let drc = &doc.project().board.drc;
    let shown = drc.severity(ViolationKind::Short) != Severity::Ignore;
    doc.copper().shorts.iter().filter(move |(nets, _)| shown && drc.excluded(&short_key(nets)).is_none())
}

/// The panel's tab `category`. Returns a clicked message's target.
pub fn ui(
    ui: &mut egui::Ui,
    category: Category,
    doc: &mut DocCore,
    libraries: &mut [LibraryEditor],
    sim: Option<&sim::Attempt>,
) -> Option<Show> {
    let scroll = egui::ScrollArea::vertical().id_salt(("messages", category as u8)).auto_shrink([false, false]);
    scroll
        .show(ui, |ui| match category {
            Category::Schematic => schematic(ui, doc),
            Category::Board => board(ui, doc),
            Category::Libraries => library_issues(ui, libraries),
            Category::Simulation => simulation(ui, doc, sim),
        })
        .inner
}

/// "2 errors, 3 warnings" or "OK", in the colour of the worst.
fn counts_label(ui: &mut egui::Ui, errors: usize, warnings: usize) {
    let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let (text, color) = match (errors, warnings) {
        (0, 0) => ("OK".to_string(), theme::success()),
        (e, 0) => (plural(e, "error"), theme::error()),
        (0, w) => (plural(w, "warning"), theme::warn()),
        (e, w) => (format!("{}, {}", plural(e, "error"), plural(w, "warning")), theme::error()),
    };
    ui.label(RichText::new(text).color(color));
}

/// A clickable message line.
fn item(ui: &mut egui::Ui, text: &str) -> bool {
    let r = ui.add(egui::Button::selectable(false, text).truncate());
    r.on_hover_text(text).clicked()
}

/// A finding as a row of the findings table.
struct Row<'a> {
    severity: Severity,
    /// Its rule's label: the group it's listed under.
    group: &'static str,
    /// Its rule's place among the rules (groups of one severity in this order).
    rank: usize,
    message: &'a str,
    key: &'a str,
    excluded: bool,
    /// Index in the check's list of findings.
    index: usize,
}

/// What the findings table asks for.
enum TableAction {
    /// Show finding `index` (it was clicked).
    Show(usize),
    /// Exclude (true) or include again (false) these findings (key, message).
    Exclude(Vec<(String, String)>, bool),
    /// Drop the exclusions that match no finding.
    RemoveUnused,
}

/// Width of the table's Ignore column.
const IGNORE_COLUMN: f32 = 48.0;

/// Space before a group's arrow and a finding's icon (a bit less than the Ignore column
/// leaves right of its checkboxes: the arrow is inset in its slot).
fn row_padding(ui: &egui::Ui) -> f32 {
    (IGNORE_COLUMN - ui.spacing().icon_width) / 2.0 - 6.0
}
const SHOWN: usize = 300;

fn more(ui: &mut egui::Ui, total: usize) {
    if total > SHOWN {
        hint(ui, &format!("… and {} more", total - SHOWN));
    }
}

/// A table row: `right` in the Ignore column, `left` in the rest. Returns what the
/// first that returns something returns.
/// The row's background, if any.
fn table_row<T>(
    ui: &mut egui::Ui,
    fill: Option<egui::Color32>,
    right: impl FnOnce(&mut egui::Ui) -> Option<T>,
    left: impl FnOnce(&mut egui::Ui) -> Option<T>,
) -> Option<T> {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    if let Some(fill) = fill {
        // Painted first: under the row's widgets.
        ui.painter().rect_filled(egui::Rect::from_min_size(ui.cursor().min, size), 3.0, fill);
    }
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let r = ui
            .allocate_ui_with_layout(
                egui::vec2(IGNORE_COLUMN, size.y),
                egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                right,
            )
            .inner;
        let l = ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), left).inner;
        r.or(l)
    })
    .inner
}

/// The findings `rows` as a table: collapsible groups of one severity and rule (open at
/// first) with the findings, and an Ignore checkbox per finding and per group (a group's
/// sets all of its findings). `unused` exclusions match no finding any more.
fn findings_table(ui: &mut egui::Ui, salt: &str, mut rows: Vec<Row>, unused: usize) -> Option<TableAction> {
    // Sorted by group; by message within one, so rows stay put when (un)ignored.
    rows.sort_by(|a, b| (a.severity, a.rank, a.message).cmp(&(b.severity, b.rank, b.message)));
    let mut out = None;
    if !rows.is_empty() {
        // As wide as the widest finding (or group title), so Ignore sits next to them.
        let width = (finding_column_width(ui, &rows) + IGNORE_COLUMN).min(ui.available_width());
        out = ui
            .scope(|ui| {
                ui.set_max_width(width);
                table(ui, salt, &rows)
            })
            .inner;
    }
    if unused > 0 {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let text = format!("{unused} ignored finding(s) no longer occur");
            ui.label(RichText::new(text).color(theme::text_dim()));
            if ui.button("Forget them").clicked() {
                out = Some(TableAction::RemoveUnused);
            }
        });
    }
    out
}

/// The width the Finding column's content needs: a row's indent, icon and message
/// button, or a group's arrow and title.
fn finding_column_width(ui: &egui::Ui, rows: &[Row]) -> f32 {
    let spacing = ui.spacing();
    let text_width = |text: String, font: egui::FontId| {
        ui.fonts_mut(|f| f.layout_no_wrap(text, font, egui::Color32::WHITE).size().x)
    };
    // Both: the arrow's (or icon's) column and the gap; a message's button pads its end.
    let pad = row_padding(ui) + spacing.item_spacing.x;
    let row_extra = pad + spacing.indent + spacing.item_spacing.x + spacing.button_padding.x;
    let group_extra = pad + spacing.indent + spacing.item_spacing.x;
    let mut width: f32 = 0.0;
    let mut last = None;
    for (i, r) in rows.iter().enumerate() {
        let group = (r.severity, r.group);
        if last != Some(group) {
            last = Some(group);
            let n = rows[i..].iter().take_while(|o| (o.severity, o.group) == group).count();
            // Room for "(n, n ignored)".
            let title = format!("{} ({n}, {n} ignored)", r.group);
            width = width
                .max(text_width(title, theme::bold_font(egui::TextStyle::Body.resolve(ui.style()).size)) + group_extra);
        }
        width = width.max(text_width(r.message.to_string(), egui::TextStyle::Button.resolve(ui.style())) + row_extra);
    }
    width + spacing.item_spacing.x
}

/// [`findings_table`]'s rows: the column titles and the groups.
fn table(ui: &mut egui::Ui, salt: &str, rows: &[Row]) -> Option<TableAction> {
    let mut out = None;
    let size = egui::TextStyle::Body.resolve(ui.style()).size;
    let title = |ui: &mut egui::Ui, text: &str| theme::bold_label(ui, text, size, theme::text_dim());
    table_row::<()>(
        ui,
        Some(theme::table_header()),
        |ui| {
            title(ui, "Ignore");
            None
        },
        |ui| {
            ui.add_space(ui.spacing().item_spacing.x);
            title(ui, "Finding");
            None
        },
    );
    let mut rest = rows;
    while let Some(first) = rest.first() {
        let group = (first.severity, first.group);
        let n = rest.iter().position(|r| (r.severity, r.group) != group).unwrap_or(rest.len());
        let (these, others) = rest.split_at(n);
        rest = others;
        let ignored = these.iter().filter(|r| r.excluded).count();
        let id = ui.make_persistent_id((salt, group.0 as u8, group.1));
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
        let header = table_row(
            ui,
            Some(theme::table_group()),
            |ui| {
                let mut all = ignored == n;
                let check = egui::Checkbox::without_text(&mut all).indeterminate(ignored > 0 && ignored < n);
                let changed = ui.add(check).on_hover_text("Ignore all of these").changed();
                let set = these.iter().filter(|r| r.excluded != all);
                changed.then(|| TableAction::Exclude(set.map(|r| (r.key.into(), r.message.into())).collect(), all))
            },
            |ui| {
                ui.add_space(row_padding(ui));
                state.show_toggle_button(ui, egui::collapsing_header::paint_default_icon);
                let text = match ignored {
                    0 => format!("{} ({n})", group.1),
                    i => format!("{} ({n}, {i} ignored)", group.1),
                };
                if theme::bold_text(ui, &text, size, theme::text_dim(), egui::Sense::click()).clicked() {
                    state.toggle(ui);
                }
                None
            },
        );
        out = out.or(header);
        state.show_body_unindented(ui, |ui| {
            for r in these.iter().take(SHOWN) {
                let action = table_row(
                    ui,
                    None,
                    |ui| {
                        let mut excluded = r.excluded;
                        let changed = ui.add(egui::Checkbox::without_text(&mut excluded)).changed();
                        changed.then(|| TableAction::Exclude(vec![(r.key.into(), r.message.into())], excluded))
                    },
                    |ui| {
                        // The icon where a group's arrow is, the text where its title is.
                        ui.add_space(row_padding(ui));
                        let size = egui::vec2(ui.spacing().indent, ui.spacing().icon_width);
                        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        checks_ui::paint_icon(ui.painter(), rect.center(), r.severity, r.excluded);
                        ui.add_space(-ui.spacing().button_padding.x);
                        let mut text = RichText::new(r.message);
                        if r.excluded {
                            text = text.color(theme::text_dim());
                        }
                        let b = ui.add(egui::Button::selectable(false, text).truncate()).on_hover_text(r.message);
                        b.clicked().then_some(TableAction::Show(r.index))
                    },
                );
                out = out.take().or(action);
            }
            more(ui, n);
        });
    }
    out
}

/// Apply a table's exclusion change to `exclusions` (`occurs`: whether a key matches a
/// finding). False if nothing changed.
fn edit_exclusions(exclusions: &mut Vec<Exclusion>, action: TableAction, occurs: impl Fn(&str) -> bool) -> bool {
    match action {
        TableAction::Show(_) => return false,
        TableAction::Exclude(findings, true) => {
            for (key, message) in findings {
                if !exclusions.iter().any(|e| e.key == key) {
                    exclusions.push(Exclusion { key, message, comment: String::new() });
                }
            }
        }
        TableAction::Exclude(findings, false) => {
            let keys: std::collections::HashSet<String> = findings.into_iter().map(|(k, _)| k).collect();
            exclusions.retain(|e| !keys.contains(&e.key));
        }
        TableAction::RemoveUnused => exclusions.retain(|e| occurs(&e.key)),
    }
    true
}

fn schematic(ui: &mut egui::Ui, doc: &mut DocCore) -> Option<Show> {
    let problems = &doc.connectivity().problems;
    if problems.is_empty() {
        hint(
            ui,
            "No problems: every pin is connected or flagged, pin kinds go together, inputs are driven, references \
             are unique, nets are named consistently and buses are used correctly.",
        );
    }
    let erc = &doc.project().schematic.erc;
    let rows = problems
        .iter()
        .enumerate()
        .map(|(index, p)| Row {
            severity: p.severity,
            group: p.rule.label(),
            rank: ErcRule::ALL.iter().position(|&r| r == p.rule).unwrap_or(usize::MAX),
            message: &p.message,
            key: &p.key,
            excluded: p.excluded,
            index,
        })
        .collect();
    let keys: std::collections::HashSet<&str> = problems.iter().map(|p| p.key.as_str()).collect();
    let unused = erc.exclusions.iter().filter(|e| !keys.contains(e.key.as_str())).count();
    let action = findings_table(ui, "erc", rows, unused)?;
    if let TableAction::Show(i) = action {
        // The sheet of the first object that is drawn on one; only its objects are selected.
        let p = &problems[i];
        let s = &doc.project().schematic;
        let sheet = p.objects.iter().find_map(|&o| s.sheet_of(o)).or(s.root_sheet());
        let view = sheet.map_or(ViewId::root(doc.project()), ViewId::Sheet);
        let objects = p.objects.iter().copied().filter(|&o| s.sheet_of(o) == sheet).collect();
        return Some(Show::Objects(view, objects, p.pos));
    }
    let mut erc = erc.clone();
    if edit_exclusions(&mut erc.exclusions, action, |k| keys.contains(k))
        && let Err(e) = doc.set_exclusions(Check::Erc, &erc.exclusions)
    {
        hint(ui, &e.to_string());
    }
    None
}

fn board(ui: &mut egui::Ui, doc: &mut DocCore) -> Option<Show> {
    let mut show = None;
    let copper = doc.copper();
    let flagged: Vec<ObjectId> = copper
        .flagged()
        .filter(|c| matches!(c.item, CopperItem::Track(_) | CopperItem::Via(_)))
        .map(|c| c.item.object())
        .collect();
    let unconnected = copper.flagged().filter(|c| c.flag == Some(Flag::Unconnected)).count();
    let shorts: Vec<&(Vec<String>, Point)> = live_shorts(doc).collect();
    ui.label(RichText::new("Copper").strong());
    for (nets, at) in &shorts {
        if item(ui, &format!("Short: {} at {}", nets.join(", "), units::fmt_point(*at))) {
            show = Some(Show::Objects(ViewId::Board, Vec::new(), Some(*at)));
        }
    }
    if !flagged.is_empty() {
        let text = if unconnected > 0 {
            format!("{} flagged track(s)/via(s), {unconnected} touching no pad", flagged.len())
        } else {
            format!("{} flagged track(s)/via(s)", flagged.len())
        };
        if item(ui, &text) {
            show = Some(Show::Objects(ViewId::Board, flagged.clone(), None));
        }
        hint(ui, "Schematic changes never delete copper; it is flagged here instead.");
    }
    if shorts.is_empty() && flagged.is_empty() {
        hint(ui, "No shorts or flagged copper.");
    }

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Design rules").strong());
        if let Some(r) = doc.drc() {
            let count = |s: Severity| r.violations.iter().filter(|v| !v.excluded && v.severity == s).count();
            counts_label(ui, count(Severity::Error), count(Severity::Warning));
        }
        if ui.button("Run DRC").clicked() {
            doc.run_drc();
        }
        if doc.drc().is_some() && ui.button("Clear").clicked() {
            doc.clear_drc();
        }
    });
    let Some(report) = doc.drc() else {
        hint(
            ui,
            "Checks clearances, shorts, unrouted nets, keepouts, the board edge, courtyards, track widths, drills, and vias and track ends that lead nowhere.",
        );
        return show;
    };
    let outdated = report.revision != doc.revision;
    let clean = report.violations.iter().all(|v| v.excluded);
    let status = format!(
        "{} in {:.1} ms{}",
        if clean { "Clean" } else { "Found problems" },
        report.time.as_secs_f64() * 1e3,
        if outdated { " · board changed since" } else { "" }
    );
    ui.label(RichText::new(status).color(if outdated { theme::warn() } else { theme::text_dim() }).small());
    let drc = &doc.project().board.drc;
    let rows = report
        .violations
        .iter()
        .enumerate()
        .map(|(index, v)| Row {
            severity: v.severity,
            group: v.kind.label(),
            rank: v.kind as usize,
            message: &v.message,
            key: &v.key,
            excluded: v.excluded,
            index,
        })
        .collect();
    let keys: std::collections::HashSet<&str> = report.violations.iter().map(|v| v.key.as_str()).collect();
    let unused = drc.exclusions.iter().filter(|e| !keys.contains(e.key.as_str())).count();
    let Some(action) = findings_table(ui, "drc", rows, unused) else { return show };
    if let TableAction::Show(i) = action {
        let v = &report.violations[i];
        return Some(Show::Objects(ViewId::Board, v.objects.clone(), Some(v.pos)));
    }
    let mut drc = drc.clone();
    let keys: std::collections::HashSet<String> = keys.into_iter().map(String::from).collect();
    if edit_exclusions(&mut drc.exclusions, action, |k| keys.contains(k))
        && let Err(e) = doc.set_exclusions(Check::Drc, &drc.exclusions)
    {
        hint(ui, &e.to_string());
    }
    show
}

fn library_issues(ui: &mut egui::Ui, libraries: &mut [LibraryEditor]) -> Option<Show> {
    let mut show = None;
    let total: usize = libraries.iter_mut().map(|l| l.issues().len()).sum();
    if total == 0 {
        hint(ui, "The open libraries have no issues.");
    }
    for l in libraries {
        let (key, name) = (l.key, l.lib.name().to_string());
        let issues = l.issues();
        if issues.is_empty() {
            continue;
        }
        ui.label(RichText::new(format!("Library {name} ({})", issues.len())).color(theme::text_dim()));
        for (part, message) in issues.iter().take(SHOWN) {
            if item(ui, message) {
                show = Some(Show::LibraryPart(key, *part));
            }
        }
        more(ui, issues.len());
    }
    show
}

/// The last simulation attempt's problems: the netlist's (clickable when they name
/// objects), then ngspice's errors and warnings.
fn simulation(ui: &mut egui::Ui, doc: &DocCore, attempt: Option<&sim::Attempt>) -> Option<Show> {
    let Some(a) = attempt else {
        hint(ui, "Problems of the last simulation run show here (Simulation panel, ⌘R).");
        return None;
    };
    let mut show = None;
    let outcome = match &a.outcome {
        sim::Outcome::Running => "running",
        sim::Outcome::Done => "done",
        sim::Outcome::NetlistErrors => "not started: the netlist has errors",
        sim::Outcome::Failed(_) => "ngspice failed",
        sim::Outcome::Cancelled => "stopped",
    };
    ui.label(RichText::new(format!("Run of {}: {outcome}", a.name)).color(theme::text_dim()));
    if a.problems.is_empty() {
        hint(ui, "No problems.");
    }
    for p in a.problems.iter().take(SHOWN) {
        let severity = match p.level {
            sim::Level::Error => Severity::Error,
            sim::Level::Warning => Severity::Warning,
            sim::Level::Note => Severity::Ignore,
        };
        let clicked = ui
            .horizontal(|ui| {
                checks_ui::icon(ui, severity, p.level == sim::Level::Note);
                item(ui, &p.message)
            })
            .inner;
        if clicked && !p.objects.is_empty() {
            let s = &doc.project().schematic;
            let sheet = p.objects.iter().find_map(|&o| s.sheet_of(o)).or(s.root_sheet());
            let view = sheet.map_or(ViewId::root(doc.project()), ViewId::Sheet);
            let objects = p.objects.iter().copied().filter(|&o| s.sheet_of(o) == sheet).collect();
            show = Some(Show::Objects(view, objects, None));
        }
    }
    more(ui, a.problems.len());
    show
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor_core::Command;

    #[test]
    fn ignore_checkboxes_edit_exclusions() {
        let finding = |k: &str| (k.to_string(), format!("finding {k}"));
        let mut ex = vec![Exclusion { key: "a".into(), message: "kept".into(), comment: "why".into() }];
        // A group's checkbox: all of it, the one already excluded keeps its comment.
        let all = TableAction::Exclude(vec![finding("a"), finding("b"), finding("c")], true);
        assert!(edit_exclusions(&mut ex, all, |_| true));
        assert_eq!(ex.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(ex[0].comment, "why");
        // A row's: one included again.
        assert!(edit_exclusions(&mut ex, TableAction::Exclude(vec![finding("b")], false), |_| true));
        assert_eq!(ex.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        // Forgetting the ones that no longer occur.
        assert!(edit_exclusions(&mut ex, TableAction::RemoveUnused, |k| k == "c"));
        assert_eq!(ex.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["c"]);
        assert!(!edit_exclusions(&mut ex, TableAction::Show(0), |_| true));
    }

    #[test]
    fn status_counts_findings_by_category() {
        let mut doc = DocCore::new(view::demo::demo_project());
        let mut libs = [];
        assert_eq!(status(&doc, &mut libs, None), [Status::default(); 4], "the demo is clean");
        doc.run_drc();
        let unrouted = doc.drc().unwrap().violations.len();
        assert_eq!(status(&doc, &mut libs, None)[1], Status { errors: unrouted, warnings: 0 }, "the DRC's findings");
        doc.clear_drc();

        // Without wires: unwired pins, and the tracks now join different nets.
        let ids = doc.project().schematic.wires.iter().map(|w| ObjectId::Wire(w.id)).collect();
        doc.execute(Command::Delete { ids }).unwrap();
        doc.update_connectivity(false);
        let [sch, board, lib, _] = status(&doc, &mut libs, None);
        assert!(!sch.is_ok() && !board.is_ok() && lib.is_ok());
    }

    #[test]
    fn opening_shows_a_category_with_problems() {
        let ok = Status::default();
        let warn = Status { errors: 0, warnings: 2 };
        let err = Status { errors: 1, warnings: 0 };
        assert_eq!(tab_to_open(Category::Schematic, &[ok, warn, err, ok]), Category::Libraries, "errors first");
        assert_eq!(tab_to_open(Category::Schematic, &[ok, warn, ok, ok]), Category::Board);
        assert_eq!(tab_to_open(Category::Board, &[err, warn, ok, ok]), Category::Board, "it has problems itself");
        assert_eq!(tab_to_open(Category::Board, &[ok, ok, ok, err]), Category::Simulation);
        assert_eq!(tab_to_open(Category::Board, &[ok, ok, ok, ok]), Category::Board);
    }
}
