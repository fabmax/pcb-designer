//! [`DocCore`]: an open project without anything to draw it. The editor (project and
//! history), where it is saved, and what is derived from it and kept up to date: the
//! schematic's connectivity, the board's copper connectivity, the last design rule
//! check, and the route preview's edits.
//!
//! What shows it (a view per sheet and of the board, in every window that has them)
//! follows by the change log: every change set, in order, with a running number
//! ([`DocCore::log_end`], [`DocCore::changes_since`]), and a generation of each derived
//! value that goes up when it is recomputed.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use web_time::{Duration, Instant};

use crate::loose_end::LooseEnd;
use model::io::{FileError, load_project, save_project};
use model::{Check, Exclusion, Id, LayerId, ObjectId, Point, Project, Simulation, Zone};

use crate::connectivity::Connectivity;
use crate::copper::BoardConnectivity;
use crate::drc::{self, Violation};
use crate::route_check;
use crate::{Batch, BatchError, ChangeSet, Command, CommandError, Editor};

static NEXT_GROUP: AtomicU64 = AtomicU64::new(1);

/// A fresh undo group id (see [`DocCore::execute_grouped`]).
pub fn new_group() -> u64 {
    NEXT_GROUP.fetch_add(1, Ordering::Relaxed)
}

/// What a straightening pass changed.
#[derive(Clone, Debug, Default)]
pub struct StraightenOutcome {
    /// Board track chains replaced with cleaner paths.
    pub rerouted_tracks: usize,
    /// Schematic wire or bus wire chains replaced with cleaner paths.
    pub rerouted_wires: usize,
    /// Dangling branch stubs and redundant bypass loops deleted.
    pub trimmed: Vec<ObjectId>,
    /// Underlying project change set (empty when nothing changed).
    pub changes: ChangeSet,
}

impl StraightenOutcome {
    pub fn changed(&self) -> bool {
        !self.changes.is_empty()
    }
}

/// How many change sets the log keeps: a follower further behind redraws everything.
const LOG_LENGTH: usize = 256;

pub struct DocCore {
    editor: Editor,
    /// Project folder; `None` until saved.
    pub path: Option<PathBuf>,
    /// Bumped on every model change, so caches can tell when to refresh.
    pub revision: u64,
    connectivity: Connectivity,
    /// The schematic changed since `connectivity` was computed.
    connectivity_stale: bool,
    connectivity_time: Duration,
    copper: BoardConnectivity,
    /// The board (or the schematic) changed since `copper` was computed.
    copper_stale: bool,
    copper_time: Duration,
    /// The board's copper with every zone filled, at [`Self::copper_gen`], while `copper` has
    /// zones waiting.
    filled: Option<(u64, BoardConnectivity)>,
    /// How long filling a zone took, the last two times.
    fill_times: HashMap<Id, [Duration; 2]>,
    /// A zone was edited: fill once more, however long it takes.
    fill_once: bool,
    /// Zones aren't filled after every edit when that takes longer than this in all: they
    /// wait for [`Self::fill_zones`]. No limit by default (nobody waits for a frame).
    pub fill_limit: Duration,
    drc: Option<DrcReport>,
    /// The DRC settings changed: the last check is redone with them.
    drc_settings_changed: bool,
    /// The board changed since the last DRC: check which of its findings are fixed.
    drc_recheck: bool,
    /// Updates that took longer than this wait while dragging (4 ms).
    pub slow: Duration,
    /// Why edits are refused (e.g. the built-in library); `None`: editable.
    pub read_only: Option<String>,
    /// What [`Project::validate`] found when the project was opened from its files.
    pub load_issues: Vec<String>,
    /// Tracks the router pushed aside for the leg being routed.
    route_preview: Option<RoutePreview>,
    /// The copper before the drag (its undo group) that shoves.
    drag_base: Option<(u64, BoardConnectivity)>,
    /// The last change sets, the oldest first; `log_start` is the number of the first.
    log: VecDeque<ChangeSet>,
    log_start: u64,
    /// Which core this is (unique in the process): a follower notices another one.
    instance: u64,
    connectivity_gen: u64,
    copper_gen: u64,
    drc_gen: u64,
}

/// A route leg's pushed tracks, shown as real edits in an undo group of their own: retracted
/// before the next step (the router works on the board as it was) and kept by a click.
struct RoutePreview {
    group: u64,
    /// The copper before the edits (what the router works with).
    base: BoardConnectivity,
    /// The revision `base` was taken at.
    base_revision: u64,
    /// The revision after our last own step: anything else changing the document since
    /// makes this state stale.
    revision: u64,
    /// The edits are in the project now.
    applied: bool,
}

/// Result of the last design rule check.
#[derive(Clone, Debug)]
pub struct DrcReport {
    pub violations: Vec<Violation>,
    /// [`DocCore::revision`] it was run at.
    pub revision: u64,
    pub time: Duration,
}

impl DocCore {
    pub fn new(project: Project) -> Self {
        let mut doc = DocCore {
            editor: Editor::new(project),
            path: None,
            revision: 0,
            connectivity: Connectivity::default(),
            connectivity_stale: true,
            connectivity_time: Duration::ZERO,
            copper: BoardConnectivity::default(),
            copper_stale: true,
            copper_time: Duration::ZERO,
            filled: None,
            fill_times: HashMap::new(),
            fill_once: false,
            fill_limit: Duration::MAX,
            drc: None,
            drc_settings_changed: false,
            drc_recheck: false,
            slow: Duration::from_millis(4),
            read_only: None,
            load_issues: Vec::new(),
            route_preview: None,
            drag_base: None,
            log: VecDeque::new(),
            log_start: 0,
            instance: new_group(),
            connectivity_gen: 0,
            copper_gen: 0,
            drc_gen: 0,
        };
        doc.update_connectivity(false);
        doc
    }

    /// Open a project folder, or the folder of the `project.pcbproj` `path` names.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, FileError> {
        let dir = model::io::project_dir(path.as_ref());
        let project = load_project(&dir)?;
        // Files edited by hand or merged may not fit together: opened all the same, and said.
        let issues = project.validate();
        let mut doc = DocCore::new(project);
        doc.path = Some(dir);
        doc.load_issues = issues;
        Ok(doc)
    }

    /// Read the project from its folder again (git changed its files): the history goes,
    /// as when opening. The revision keeps going up and the instance changes, so what
    /// follows the document starts over. On an error nothing changes.
    pub fn reload(&mut self) -> Result<(), FileError> {
        let path = self.path.clone().ok_or_else(|| FileError::Io {
            path: PathBuf::new(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "document has no path"),
        })?;
        let fresh = DocCore::open(path)?;
        self.take_over(fresh);
        Ok(())
    }

    /// Become `fresh` (the same document read again), keeping the revision going up and
    /// the settings that aren't the document's.
    pub fn take_over(&mut self, mut fresh: DocCore) {
        fresh.revision = self.revision + 1;
        fresh.slow = self.slow;
        fresh.fill_limit = self.fill_limit;
        fresh.read_only = self.read_only.take();
        *self = fresh;
    }

    /// Save to the current path. Fails if the document has none yet.
    pub fn save(&mut self) -> Result<(), FileError> {
        let path = self.path.clone().ok_or_else(|| FileError::Io {
            path: PathBuf::new(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "document has no path"),
        })?;
        self.save_as(path)
    }

    pub fn save_as(&mut self, dir: impl AsRef<Path>) -> Result<(), FileError> {
        self.drop_route_preview();
        save_project(self.editor.project(), dir.as_ref())?;
        self.path = Some(dir.as_ref().to_path_buf());
        self.editor.mark_saved();
        Ok(())
    }

    pub fn project(&self) -> &Project {
        self.editor.project()
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    pub fn is_modified(&self) -> bool {
        self.editor.is_modified()
    }

    pub fn title(&self) -> String {
        let name = &self.project().name;
        if self.is_modified() { format!("{name} •") } else { name.clone() }
    }

    // ------------------------------------------------------------------------------------
    // The change log and the derived values' generations, for what follows the document

    /// Which core this is, unique in the process: what follows a core by its log starts
    /// over when it is given another one (a project opened in place of the last).
    pub fn instance(&self) -> u64 {
        self.instance
    }

    /// The number the next change set gets: a follower that has seen everything is here.
    pub fn log_end(&self) -> u64 {
        self.log_start + self.log.len() as u64
    }

    /// The change sets from number `seen` on, in order; `None` when the log no longer
    /// goes back that far (the follower starts over from the project as it is).
    pub fn changes_since(&self, seen: u64) -> Option<impl Iterator<Item = &ChangeSet>> {
        let skip = seen.checked_sub(self.log_start)?;
        Some(self.log.iter().skip(skip as usize))
    }

    /// Goes up when [`connectivity`](Self::connectivity) is recomputed.
    pub fn connectivity_gen(&self) -> u64 {
        self.connectivity_gen
    }

    /// Goes up when [`copper`](Self::copper) is recomputed.
    pub fn copper_gen(&self) -> u64 {
        self.copper_gen
    }

    /// Goes up when the design rule check's findings change (a run, a recheck, cleared).
    pub fn drc_gen(&self) -> u64 {
        self.drc_gen
    }

    // ------------------------------------------------------------------------------------
    // Derived values

    /// Schematic connectivity as of the last [`update_connectivity`](Self::update_connectivity).
    pub fn connectivity(&self) -> &Connectivity {
        &self.connectivity
    }

    /// Whether [`connectivity`](Self::connectivity) is up to date with the schematic.
    pub fn is_connectivity_current(&self) -> bool {
        !self.connectivity_stale
    }

    /// Up-to-date connectivity (recomputed if the schematic changed).
    pub fn current_connectivity(&mut self) -> &Connectivity {
        self.update_connectivity(false);
        &self.connectivity
    }

    /// Board connectivity (islands, nets of copper, ratsnest) as of the last
    /// [`update_connectivity`](Self::update_connectivity).
    pub fn copper(&self) -> &BoardConnectivity {
        &self.copper
    }

    /// Up-to-date board connectivity.
    pub fn current_copper(&mut self) -> &BoardConnectivity {
        self.update_connectivity(false);
        &self.copper
    }

    /// Recompute schematic and board connectivity where they changed. While `busy`
    /// (dragging), large projects whose connectivity takes long are only updated
    /// afterwards. Returns true if anything was recomputed.
    pub fn update_connectivity(&mut self, busy: bool) -> bool {
        let limit = self.slow;
        let slow = |t: Duration| busy && t > limit;
        let mut done = false;
        if self.connectivity_stale && !slow(self.connectivity_time) {
            let t = Instant::now();
            self.connectivity = Connectivity::build(self.editor.project());
            self.connectivity_time = t.elapsed();
            self.connectivity_stale = false;
            self.copper_stale = true;
            self.connectivity_gen += 1;
            done = true;
        }
        // An edited zone shows its fill once, after the drag.
        let fill_once = self.fill_once && !busy;
        if fill_once {
            self.fill_once = false;
            let zones = &self.editor.project().board.zones;
            self.copper_stale |= self.copper.unfilled.iter().any(|&z| zones.get(z).is_some_and(|z| !z.manual_fill));
        }
        if self.copper_stale && !self.connectivity_stale {
            let fill = fill_once || self.fills_are_fast();
            let fills = |z: &Zone| fill && !z.manual_fill;
            // The last time says nothing when it had fills this one won't.
            let zones = &self.editor.project().board.zones;
            let alike = self.copper.fills.iter().all(|f| zones.get(f.zone).is_none_or(fills));
            if !(alike && slow(self.copper_time)) {
                self.build_copper(&|z| fill && !z.manual_fill);
                done = true;
            }
        }
        if self.drc_settings_changed && !self.copper_stale {
            self.drc_settings_changed = false;
            if self.drc.is_some() {
                self.run_drc();
                done = true;
            }
        }
        // Not while a route is previewed: its tracks aren't the board's yet.
        // Nor while zones wait: their findings would seem fixed.
        let settled = !self.copper_stale && self.copper.unfilled.is_empty();
        if self.drc_recheck && settled && !busy && self.route_preview.is_none() {
            self.recheck_drc();
            done = true;
        }
        done
    }

    /// Whether filling the zones that aren't manual takes no longer than
    /// [`Self::fill_limit`]. Of the last two times the shorter counts: one can be a hiccup.
    fn fills_are_fast(&self) -> bool {
        let zones = self.editor.project().board.zones.iter().filter(|z| !z.manual_fill);
        let times = zones.filter_map(|z| self.fill_times.get(&z.id)).map(|[a, b]| *a.min(b));
        times.sum::<Duration>() <= self.fill_limit
    }

    /// How long filling all zones took, as far as they were filled.
    pub fn fill_time(&self) -> Duration {
        let zones = self.editor.project().board.zones.iter();
        zones.filter_map(|z| self.fill_times.get(&z.id)).map(|[a, b]| *a.min(b)).sum()
    }

    /// Whether some zone shows a fill that the next edit takes away (see
    /// [`Self::clear_fills`]).
    pub fn has_passing_fills(&self) -> bool {
        let fast = self.fills_are_fast();
        let zones = &self.editor.project().board.zones;
        self.copper.fills.iter().filter_map(|f| zones.get(f.zone)).any(|z| z.manual_fill || !fast)
    }

    fn build_copper(&mut self, fill: &dyn Fn(&Zone) -> bool) {
        let t = Instant::now();
        self.copper = BoardConnectivity::build_filling(self.editor.project(), &self.connectivity, fill);
        self.copper_time = t.elapsed();
        for &(id, time) in &self.copper.fill_times {
            let last = self.fill_times.get(&id).map_or(time, |t| t[1]);
            self.fill_times.insert(id, [last, time]);
        }
        self.copper_stale = false;
        self.filled = None;
        self.copper_gen += 1;
        self.drc_recheck = self.drc.is_some();
    }

    /// Fill all zones, manual ones too. The fills stay until the next edit of the board.
    pub fn fill_zones(&mut self) {
        self.update_connectivity(false);
        if !self.copper.unfilled.is_empty() {
            self.build_copper(&|_| true);
        }
    }

    /// Take the fills away that wouldn't come back by themselves after an edit.
    pub fn clear_fills(&mut self) {
        self.copper_stale = true;
        self.update_connectivity(false);
    }

    /// The project and its board connectivity with every zone filled, whether they show
    /// filled or wait: for checks and exports.
    pub fn filled(&mut self) -> (&Project, &BoardConnectivity) {
        self.update_connectivity(false);
        let copper = if self.copper.unfilled.is_empty() {
            &self.copper
        } else {
            if self.filled.as_ref().is_none_or(|(at, _)| *at != self.copper_gen) {
                let copper = BoardConnectivity::build(self.editor.project(), &self.connectivity);
                self.filled = Some((self.copper_gen, copper));
            }
            &self.filled.as_ref().expect("built above").1
        };
        (self.editor.project(), copper)
    }

    /// Run the design rule check on the current board, with all zones filled.
    pub fn run_drc(&mut self) -> &DrcReport {
        self.update_connectivity(false);
        let t = Instant::now();
        let (project, copper) = self.filled();
        let violations = drc::run(project, copper);
        let report = DrcReport { violations, revision: self.revision, time: t.elapsed() };
        self.drc_recheck = false;
        self.drc_gen += 1;
        self.drc.insert(report)
    }

    /// Drop the last DRC's findings that edits since have fixed (and move the markers of
    /// the others), without adding new ones: those wait for the next [`Self::run_drc`],
    /// so work in progress doesn't collect markers. The report keeps its revision (it
    /// is still outdated) and time. Runs the whole check; the copper must be current.
    fn recheck_drc(&mut self) {
        self.drc_recheck = false;
        let Some(report) = &mut self.drc else { return };
        let violations = drc::remaining(&report.violations, drc::run(self.editor.project(), &self.copper));
        if violations != report.violations {
            report.violations = violations;
            self.drc_gen += 1;
        }
    }

    /// The last design rule check (it may be outdated: compare the revision).
    pub fn drc(&self) -> Option<&DrcReport> {
        self.drc.as_ref()
    }

    /// Forget the design rule check.
    pub fn clear_drc(&mut self) {
        self.drc = None;
        self.drc_gen += 1;
    }

    // ------------------------------------------------------------------------------------
    // Routing: the preview's edits, shoving while dragging

    /// The rule copper about to be added breaks (see [`route_check::check`]).
    pub fn route_clash(
        &mut self,
        probes: &[route_check::Probe],
        net: Option<&str>,
        ends: &[(LayerId, Point)],
    ) -> Option<route_check::Clash> {
        self.update_connectivity(false);
        route_check::check(self.editor.project(), &self.copper, probes, net, ends)
    }

    /// The route preview, if nothing but its own steps changed the document since.
    fn live_preview(&mut self) -> Option<&mut RoutePreview> {
        let revision = self.revision;
        if self.route_preview.as_ref().is_some_and(|p| p.revision != revision) {
            self.route_preview = None;
        }
        self.route_preview.as_mut()
    }

    /// The board connectivity the router works with: before a route preview's edits.
    pub fn route_copper(&mut self) -> &BoardConnectivity {
        if self.live_preview().is_some() {
            return &self.route_preview.as_ref().expect("live").base;
        }
        self.current_copper()
    }

    /// The project and the router's board connectivity (call
    /// [`route_copper`](Self::route_copper) first to bring it up to date).
    pub fn route_base(&self) -> (&Project, &BoardConnectivity) {
        let copper = self.route_preview.as_ref().map_or(&self.copper, |p| &p.base);
        (self.editor.project(), copper)
    }

    /// The revision the router's board is at (a route preview's own steps don't count).
    pub fn route_revision(&mut self) -> u64 {
        match self.live_preview() {
            Some(p) => p.base_revision,
            None => self.revision,
        }
    }

    /// Take a route preview's edits out of the project (the router works on the board as
    /// it was); the preview's base stays for the next step.
    pub fn clear_route_preview(&mut self) {
        let Some(p) = self.live_preview() else { return };
        if !p.applied {
            return;
        }
        p.applied = false;
        let group = p.group;
        if self.editor.history().open_group() == Some(group) {
            self.retract(group);
        }
        if let Some(p) = self.route_preview.as_mut() {
            p.revision = self.revision;
        }
    }

    /// Show `commands` (the router's pushes) as a route preview, replacing the last one.
    pub fn set_route_preview(&mut self, commands: Vec<Command>) -> Result<(), String> {
        self.clear_route_preview();
        if self.live_preview().is_none() {
            let base = self.current_copper().clone();
            let revision = self.revision;
            self.route_preview =
                Some(RoutePreview { group: new_group(), base, base_revision: revision, revision, applied: false });
        }
        let group = self.route_preview.as_ref().expect("made above").group;
        for (i, c) in commands.into_iter().enumerate() {
            if let Err(e) = self.execute_grouped(c, Some(group)) {
                if i > 0 {
                    self.retract(group);
                }
                if let Some(p) = self.route_preview.as_mut() {
                    p.revision = self.revision;
                }
                return Err(e.to_string());
            }
            if let Some(p) = self.route_preview.as_mut() {
                p.applied = true;
            }
        }
        if let Some(p) = self.route_preview.as_mut() {
            p.revision = self.revision;
        }
        Ok(())
    }

    /// Run `commands` (the leg, a via at its end) with the route preview's edits as one
    /// undo step, and end the preview. Returns that step's [`History::top_serial`]
    /// (`None`: nothing changed).
    ///
    /// [`History::top_serial`]: crate::history::History::top_serial
    pub fn commit_route(&mut self, commands: Vec<Command>) -> Result<Option<u64>, CommandError> {
        let group = match self.live_preview().filter(|p| p.applied).map(|p| p.group) {
            Some(g) => g,
            None => new_group(),
        };
        let mut result = Ok(());
        for c in commands {
            if let Err(e) = self.execute_grouped(c, Some(group)) {
                result = Err(e);
                break;
            }
        }
        if result.is_err() && self.editor.history().open_group() == Some(group) {
            // Nothing of it stays, the preview's pushes included.
            self.retract(group);
        }
        let history = self.editor.history();
        let step = history.top_serial().filter(|_| history.open_group() == Some(group));
        self.close_group();
        self.route_preview = None;
        result.map(|()| step)
    }

    /// A drag's step starts from the board before the drag (its last step is retracted):
    /// keep that board's connectivity.
    fn start_drag_step(&mut self, group: u64) {
        if self.drag_base.as_ref().is_none_or(|b| b.0 != group) {
            let base = self.current_copper().clone();
            self.drag_base = Some((group, base));
        }
        if self.route_preview.is_some() {
            self.drop_route_preview();
        }
    }

    /// How far towards `offset` the drag with undo group `group` may move the straight
    /// track `id` for it and the tracks following it to keep the clearance: `offset` if
    /// there's room, else back to the closest place before it with room. Call it with the
    /// drag's last step retracted; it changes nothing. With `end`, the drag moves only that
    /// loose end of the track.
    pub fn clear_offset(&mut self, id: Id, end: Option<&LooseEnd>, offset: Point, group: u64) -> Point {
        self.start_drag_step(group);
        let base = &self.drag_base.as_ref().expect("set above").1;
        self.editor.clear_offset(base, id, end, offset)
    }

    /// Run `command` (a move of board objects, a track made longer) as a step of the drag
    /// with undo group `group`, pushing aside the copper in the way of the tracks and vias
    /// it changes. `Err`: something can't give way (the step is taken back).
    pub fn drag_shoving(&mut self, command: Command, group: u64) -> Result<(), String> {
        self.start_drag_step(group);
        if let Some(why) = &self.read_only {
            return Err(why.clone());
        }
        // The move and its pushes are one transaction: wires and tracks are tidied after
        // the pushes (tidied before, a track dragged onto another would merge with it).
        let base = &self.drag_base.as_ref().expect("set above").1;
        let result =
            self.editor.execute_then(command, Some(group), |project, moved| {
                match crate::router::shove_moved(project, base, moved) {
                    Ok(s) => Ok(s.commands(project)),
                    Err(c) => Err(CommandError::Invalid(format!("Can't push aside: {}", c.message))),
                }
            });
        match result {
            Ok(changes) => {
                self.changed(changes);
                Ok(())
            }
            Err(CommandError::Invalid(m)) => Err(m),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Straighten and clean up the wire, bus wire or track chains containing `ids` using
    /// the default [`crate::straighten::StraightenOptions`]. Returns `Ok(true)` when at
    /// least one chain changed (one undo step).
    pub fn straighten(&mut self, ids: &[ObjectId]) -> Result<bool, String> {
        self.straighten_with(ids, crate::straighten::StraightenOptions::default()).map(|o| o.changed())
    }

    /// Straighten and clean up the wire, bus wire or track chains containing `ids` with
    /// `options`, returning what changed (committed as a single undo step).
    pub fn straighten_with(
        &mut self,
        ids: &[ObjectId],
        options: crate::straighten::StraightenOptions,
    ) -> Result<StraightenOutcome, String> {
        self.straighten_except(ids, options, &std::collections::HashSet::new())
    }

    /// Like [`Self::straighten_with`], but leaves out every re-routed chain that has a
    /// track or wire in `skip`, and every removal in `skip` (the Straighten tool's review).
    pub fn straighten_except(
        &mut self,
        ids: &[ObjectId],
        options: crate::straighten::StraightenOptions,
        skip: &std::collections::HashSet<ObjectId>,
    ) -> Result<StraightenOutcome, String> {
        let mut tracks = Vec::new();
        let mut wires = Vec::new();
        for &id in ids {
            match id {
                ObjectId::Track(t) => tracks.push(t),
                ObjectId::Wire(_) | ObjectId::BusWire(_) => wires.push(id),
                _ => {}
            }
        }
        if let Some(why) = &self.read_only {
            return Err(why.clone());
        }
        let mut outcome = StraightenOutcome::default();
        let mut commands = Vec::new();
        if !tracks.is_empty() {
            self.drop_route_preview();
            self.current_copper();
            let mut plan = crate::straighten::plan_tracks_with(self.editor.project(), &self.copper, &tracks, options);
            plan.paths.retain(|p| !p.tracks.iter().any(|&t| skip.contains(&ObjectId::Track(t))));
            plan.remove.retain(|id| !skip.contains(id));
            outcome.rerouted_tracks = plan.paths.len();
            outcome.trimmed.extend_from_slice(&plan.remove);
            if !plan.remove.is_empty() {
                commands.push(Command::Delete { ids: plan.remove });
            }
            if !plan.paths.is_empty() {
                commands.push(Command::SetTrackPaths { paths: plan.paths });
            }
        }
        if !wires.is_empty() {
            let mut plan = crate::straighten::plan_wires_with(self.editor.project(), &wires, options);
            plan.paths.retain(|p| !p.wires.iter().any(|w| skip.contains(w)));
            plan.remove.retain(|id| !skip.contains(id));
            outcome.rerouted_wires = plan.paths.len();
            outcome.trimmed.extend_from_slice(&plan.remove);
            if !plan.remove.is_empty() {
                commands.push(Command::Delete { ids: plan.remove });
            }
            if !plan.paths.is_empty() {
                commands.push(Command::SetWirePaths { paths: plan.paths });
            }
        }
        if commands.is_empty() {
            return Ok(outcome);
        }
        let mut iter = commands.into_iter();
        let first = iter.next().expect("non-empty");
        let rest: Vec<Command> = iter.collect();
        let changes = if rest.is_empty() {
            self.execute(first).map_err(|e| e.to_string())?
        } else {
            // Apply removals and reroutes in one transaction so segment tidying runs once
            // at the end and can't invalidate ids referenced by the second command.
            let changes = self.editor.execute_then(first, None, |_, _| Ok(rest)).map_err(|e| e.to_string())?;
            self.changed(changes.clone());
            changes
        };
        outcome.changes = changes;
        Ok(outcome)
    }

    /// End a route preview, taking its edits out.
    pub fn drop_route_preview(&mut self) {
        self.clear_route_preview();
        self.route_preview = None;
    }

    // ------------------------------------------------------------------------------------
    // Editing

    pub fn execute(&mut self, command: Command) -> Result<ChangeSet, CommandError> {
        self.execute_grouped(command, None)
    }

    pub fn execute_grouped(&mut self, command: Command, group: Option<u64>) -> Result<ChangeSet, CommandError> {
        if self.route_preview.as_ref().is_some_and(|p| Some(p.group) != group) {
            self.drop_route_preview();
        }
        if let Some(why) = &self.read_only {
            return Err(CommandError::Forbidden(why.clone()));
        }
        let command = self.with_class_sizes(command);
        let command = self.with_zone_anchors(command);
        let changes = self.editor.execute_grouped(command, group)?;
        self.changed(changes.clone());
        Ok(changes)
    }

    /// Run several commands as one transaction and one undo step; if one fails, nothing
    /// changes (see [`Editor::execute_all`]). Each step makes its command from the project
    /// as the earlier ones left it.
    pub fn execute_all<S>(&mut self, steps: impl IntoIterator<Item = S>) -> Result<Batch, BatchError>
    where
        S: FnOnce(&Project) -> Result<Command, CommandError>,
    {
        self.drop_route_preview();
        if let Some(why) = &self.read_only {
            return Err(BatchError { index: 0, error: CommandError::Forbidden(why.clone()) });
        }
        // Net class sizes need the copper as the earlier commands left it: computed for
        // the commands that ask for it only.
        let steps = steps.into_iter().map(|step| {
            |project: &Project| {
                let command = step(project)?;
                let (sizes, anchors) = (wants_class_sizes(project, &command), sets_zone_net(&command));
                if !sizes && !anchors {
                    return Ok(command);
                }
                let copper = BoardConnectivity::build_filling(project, &Connectivity::build(project), &|_| false);
                let command = if sizes { with_class_sizes(project, &copper, command) } else { command };
                Ok(with_zone_anchors(project, &copper, command))
            }
        });
        let batch = self.editor.execute_all(steps)?;
        self.changed(batch.changes.clone());
        Ok(batch)
    }

    /// Run `commands` as one undo step (nothing when there are none).
    pub fn execute_commands(&mut self, commands: Vec<Command>) -> Result<(), CommandError> {
        if commands.is_empty() {
            return Ok(());
        }
        self.execute_all(commands.into_iter().map(|c| |_: &Project| Ok(c))).map(drop).map_err(|e| e.error)
    }

    /// Make the simulation setup `after`, changing only what differs from the current one
    /// ([`Command::simulation_edits`]), as one undo step.
    pub fn set_simulation(&mut self, after: Simulation) -> Result<(), CommandError> {
        let edits = Command::simulation_edits(&self.project().schematic.simulation, &after);
        self.execute_commands(edits)
    }

    /// Make the exclusions of a check `after`, changing only what differs
    /// ([`Command::exclusion_edits`]), as one undo step.
    pub fn set_exclusions(&mut self, check: Check, after: &[Exclusion]) -> Result<(), CommandError> {
        let p = self.project();
        let before = match check {
            Check::Erc => &p.schematic.erc.exclusions,
            Check::Drc => &p.board.drc.exclusions,
        };
        let edits = Command::exclusion_edits(check, before, after);
        self.execute_commands(edits)
    }

    /// A track or via added without sizes gets those of the net class of the copper it
    /// starts on (the command alone would take the board's: it doesn't know the nets).
    fn with_class_sizes(&mut self, command: Command) -> Command {
        if !wants_class_sizes(self.editor.project(), &command) {
            return command;
        }
        self.update_connectivity(false);
        with_class_sizes(self.editor.project(), &self.copper, command)
    }

    /// A zone inserted or updated remembers a pad of its net (see [`with_zone_anchors`]).
    fn with_zone_anchors(&mut self, command: Command) -> Command {
        if !sets_zone_net(&command) {
            return command;
        }
        self.update_connectivity(false);
        with_zone_anchors(self.editor.project(), &self.copper, command)
    }

    /// See [`Editor::set_library_name`].
    pub fn set_library_name(&mut self, name: String) {
        self.editor.set_library_name(name);
    }

    /// Mark the current state as saved (for documents saved by other means).
    pub fn mark_saved(&mut self) {
        self.editor.mark_saved();
    }

    /// Unsaved changes from the start (a project restored from a recovery copy).
    pub fn mark_unsaved(&mut self) {
        self.editor.mark_unsaved();
    }

    pub fn close_group(&mut self) {
        self.editor.close_group();
    }

    pub fn undo(&mut self) -> Option<ChangeSet> {
        self.drop_route_preview();
        let changes = self.editor.undo()?;
        self.changed(changes.clone());
        Some(changes)
    }

    /// See [`Editor::retract`].
    pub fn retract(&mut self, group: u64) -> Option<ChangeSet> {
        let changes = self.editor.retract(group)?;
        self.changed(changes.clone());
        Some(changes)
    }

    pub fn redo(&mut self) -> Option<ChangeSet> {
        self.drop_route_preview();
        let changes = self.editor.redo()?;
        self.changed(changes.clone());
        Some(changes)
    }

    /// The project changed by `changes`: what is derived from it is out of date, and the
    /// set goes into the log for what follows the document.
    fn changed(&mut self, changes: ChangeSet) {
        if changes.is_empty() {
            return;
        }
        self.revision += 1;
        if changes.changes.iter().any(|c| c.affects_connectivity()) || changes.erc_changed() {
            self.connectivity_stale = true;
        }
        if changes.drc_changed() {
            self.drc_settings_changed = true;
        }
        if changes.changes.iter().any(|c| matches!(c.id, ObjectId::Zone(_))) {
            self.fill_once = true;
        }
        if changes.touches_board() || self.connectivity_stale {
            self.copper_stale = true;
        }
        if self.log.len() == LOG_LENGTH {
            self.log.pop_front();
            self.log_start += 1;
        }
        self.log.push_back(changes);
    }
}

/// Whether `command` adds a track or via whose sizes a net class may give.
fn wants_class_sizes(project: &Project, command: &Command) -> bool {
    !project.board.rules.net_classes.is_empty()
        && match command {
            Command::AddTrack { width, .. } => width.is_none(),
            Command::AddVia { diameter, drill, .. } => diameter.is_none() || drill.is_none(),
            _ => false,
        }
}

/// `command` with the sizes of the net class of the copper it starts on (see
/// [`wants_class_sizes`]); `copper` is the board's as it is now.
fn with_class_sizes(project: &Project, copper: &BoardConnectivity, mut command: Command) -> Command {
    let rules = &project.board.rules;
    let net_at = |points: &[(LayerId, Point)]| {
        points.iter().find_map(|&(l, p)| copper.net_of(copper.at(p, l)?.item).map(|n| rules.for_net(Some(n))))
    };
    match &mut command {
        Command::AddTrack { layer, points, width: width @ None, .. } => {
            let ends: Vec<_> = points.first().into_iter().chain(points.last()).map(|&p| (*layer, p)).collect();
            *width = net_at(&ends).map(|r| r.track_width);
        }
        Command::AddVia { pos, diameter, drill, span } => {
            let [from, to] = span.unwrap_or([LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER]);
            let (lo, hi) = (from.0.min(to.0), from.0.max(to.0));
            let layers: Vec<(LayerId, Point)> =
                project.board.copper_layers().filter(|l| (lo..=hi).contains(&l.id.0)).map(|l| (l.id, *pos)).collect();
            if let Some(r) = net_at(&layers) {
                diameter.get_or_insert(r.via_diameter);
                drill.get_or_insert(r.via_drill);
            }
        }
        _ => {}
    }
    command
}

/// Does `command` put a zone on a net (so that it wants an anchor)?
fn sets_zone_net(command: &Command) -> bool {
    let (Command::Insert { objects } | Command::Update { objects }) = command else { return false };
    objects.iter().any(|o| matches!(o, model::Object::Zone(z) if !z.net.is_empty()))
}

/// `command` with its zones anchored: a zone binds to its net by name, and remembers a
/// pad of that net ([`model::Zone::anchor`]) so that it follows when the net is renamed
/// in the schematic. The command alone can't know the nets; `copper` is the board's as
/// it is now.
///
/// * The net was just set (a new zone, or another name than before): a pad of it, or
///   none when the board has no such net (the design rule check will say so).
/// * The name is as before and still a net: a pad of it (again, should the old one
///   have moved to another net).
/// * The name is as before but no net is called that any more: the zone takes the name
///   its pad's net has now.
fn with_zone_anchors(project: &Project, copper: &BoardConnectivity, mut command: Command) -> Command {
    let (Command::Insert { objects } | Command::Update { objects }) = &mut command else { return command };
    for object in objects {
        let model::Object::Zone(z) = object else { continue };
        let kept = project.board.zones.get(z.id).is_some_and(|before| before.net == z.net);
        if z.net.is_empty() {
            z.anchor = None;
        } else if copper.net_index(&z.net).is_some() || !kept {
            z.anchor = copper.anchor_of(&z.net);
        } else {
            z.net = copper.zone_net(z).to_string();
        }
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::{Junction, Object};

    /// The log hands a follower every change set once, in order, and says when it no
    /// longer goes back far enough.
    #[test]
    fn followers_read_the_change_log() {
        let mut doc = DocCore::new(Project::new("t"));
        let sheet = doc.project().schematic.root_sheet().unwrap();
        let seen = doc.log_end();
        let add = |doc: &mut DocCore, x: f64| {
            doc.execute(Command::AddJunction { sheet: Some(sheet), pos: Point::mm(x, 0.0) }).unwrap();
        };
        add(&mut doc, 1.0);
        add(&mut doc, 2.0);
        let sets: Vec<&ChangeSet> = doc.changes_since(seen).unwrap().collect();
        assert_eq!(sets.len(), 2);
        assert!(
            matches!(&sets[0].changes[0].after, Some(Object::Junction(Junction { pos, .. })) if *pos == Point::mm(1.0, 0.0))
        );
        let seen = doc.log_end();
        assert_eq!(doc.changes_since(seen).unwrap().count(), 0);
        doc.undo().unwrap();
        assert_eq!(doc.changes_since(seen).unwrap().count(), 1, "undo is a change like any other");

        // A follower that fell behind the log's length starts over.
        for i in 0..LOG_LENGTH + 5 {
            add(&mut doc, 10.0 + i as f64);
        }
        assert!(doc.changes_since(seen).is_none());
        assert_eq!(doc.changes_since(doc.log_end() - 3).unwrap().count(), 3);
    }

    /// The derived values' generations go up when they are recomputed, not before.
    #[test]
    fn generations_follow_recomputation() {
        let mut doc = DocCore::new(Project::new("t"));
        let (c, b) = (doc.connectivity_gen(), doc.copper_gen());
        doc.execute(Command::AddJunction { sheet: None, pos: Point::mm(1.0, 0.0) }).unwrap();
        assert_eq!(doc.connectivity_gen(), c);
        assert!(!doc.is_connectivity_current());
        assert!(doc.update_connectivity(false));
        assert_eq!((doc.connectivity_gen(), doc.copper_gen()), (c + 1, b + 1));
        assert!(!doc.update_connectivity(false));
        let d = doc.drc_gen();
        doc.run_drc();
        doc.clear_drc();
        assert_eq!(doc.drc_gen(), d + 2);
    }
}
