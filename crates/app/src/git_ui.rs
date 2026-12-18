//! Git: the Git panel (the changes by item, the commit message, commit and push), the
//! branch menu in the Project panel's header, and the update's dialog for files both
//! sides changed. Git runs in the background (`session::git` over `vcs`); [`GitState`]
//! keeps the jobs and what they found, the app carries out what the user asks
//! ([`GitAct`]): saving first, asking about unsaved edits, reading files again.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use egui::{Color32, RichText, Sense, Ui, vec2};
use session::background::{self, Job};
use session::git::{self as sg, Input, Item, Node, Part, Pick, RepoState, Row, Scan, What};
use vcs::{Branch, ChangeKind, Repo, Side, UpdatePlan};
use web_time::Instant;

use crate::icons::{self, Icon};
use crate::theme;

/// What the user asked for in the Git panel or the branch menu.
#[derive(Clone, Debug)]
pub enum GitAct {
    Commit {
        push: bool,
    },
    Push,
    Update,
    /// Ask for a branch name, then make the branch and check it out.
    NewBranch,
    Checkout(Branch),
    /// Throw changes away (asking first): of a repository, what they are, and their name.
    Discard(PathBuf, Vec<Pick>, String),
    /// `git init` the project folder.
    Init,
    /// Look at the files again.
    Refresh,
    /// Show the Git panel with the keyboard in the message.
    ShowCommit,
}

/// What a finished git operation asks of the app.
#[derive(Default)]
pub struct Done {
    pub status: String,
    /// Read the project again (its repository's files changed).
    pub reload_project: bool,
    /// Read these library files again.
    pub reload_libraries: Vec<PathBuf>,
    /// The update found files both sides changed: ask which side each takes.
    pub conflict: Option<Conflict>,
    /// A commit went through: the message box empties.
    pub committed: bool,
}

type OpResult = Result<Done, String>;

/// Files an update found changed on both sides, each taking one side.
pub struct Conflict {
    repo: Repo,
    plan: UpdatePlan,
    /// Path, label and the side it takes.
    files: Vec<(String, String, Side)>,
}

/// A project's git state: shared by its windows.
pub struct GitState {
    git: vcs::Git,
    pub scan: Option<Scan>,
    /// Why the last scan failed (git missing, …).
    pub error: Option<String>,
    scan_job: Option<Job<Result<Scan, String>>>,
    /// What the last scan was of ([`GitState::tick`]'s key).
    scanned: Option<u64>,
    /// A changed key and when it changed: it's scanned after a pause.
    pending: Option<(u64, Instant)>,
    /// Scan again as soon as nothing runs.
    force: bool,
    op: Option<(String, Job<OpResult>)>,
    pub message: String,
    pub amend: bool,
    /// The message typed before Amend put the last commit's in.
    typed: String,
    /// Items not to commit, by repository root (all are ticked at first).
    unticked: HashSet<(PathBuf, Pick)>,
    /// The tree's open groups and folders, by repository root and node id.
    expanded: HashSet<(PathBuf, String)>,
    /// The last operation's outcome, and whether it failed.
    pub outcome: Option<(String, bool)>,
    pub conflict: Option<Conflict>,
    /// The message box takes the keyboard in the next frame.
    pub focus_message: bool,
    branch_filter: String,
}

impl Default for GitState {
    fn default() -> Self {
        GitState {
            git: vcs::Git::new(),
            scan: None,
            error: None,
            scan_job: None,
            scanned: None,
            pending: None,
            force: false,
            op: None,
            message: String::new(),
            amend: false,
            typed: String::new(),
            unticked: HashSet::new(),
            expanded: HashSet::new(),
            outcome: None,
            conflict: None,
            focus_message: false,
            branch_filter: String::new(),
        }
    }
}

/// How long the project stays unchanged before the panel looks again.
const PAUSE: Duration = Duration::from_millis(400);

impl GitState {
    /// The running operation's label ("Pushing…").
    pub fn busy(&self) -> Option<&str> {
        self.op.as_ref().map(|(label, _)| label.as_str())
    }

    /// Look at the files again as soon as possible.
    pub fn refresh(&mut self) {
        self.force = true;
    }

    /// Whether to scan now: `key` (what the project and libraries are, saved or not)
    /// changed and stayed so for a moment, or a refresh was asked for. `Err` says when to
    /// ask again (`None`: not before something changes).
    pub fn due(&mut self, key: u64) -> Result<(), Option<Duration>> {
        if self.scan_job.is_some() || self.op.is_some() {
            return Err(Some(Duration::from_millis(100)));
        }
        if !self.force && self.scanned == Some(key) {
            self.pending = None;
            return Err(None);
        }
        let now = Instant::now();
        let since = match self.pending {
            Some((k, t)) if k == key => now - t,
            _ => {
                self.pending = Some((key, now));
                Duration::ZERO
            }
        };
        // The first look, and a refresh, don't wait.
        if !self.force && self.scanned.is_some() && since < PAUSE {
            return Err(Some(PAUSE - since));
        }
        self.force = false;
        self.pending = None;
        self.scanned = Some(key);
        Ok(())
    }

    /// Scans `input` in the background; with `project`, its unsaved edits too (compared
    /// with its files).
    pub fn start_scan(&mut self, mut input: Input, project: Option<model::Project>) {
        let git = self.git.clone();
        self.scan_job = Some(background::spawn(move || {
            if let (Some(project), Some(dir)) = (project, &input.project_dir) {
                input.unsaved_parts = sg::unsaved_parts(&project, dir);
            }
            sg::scan(&git, &input).map_err(|e| e.to_string())
        }));
    }

    /// Whether a job runs (the frame polls again soon).
    pub fn running(&self) -> bool {
        self.scan_job.is_some() || self.op.is_some()
    }

    /// Takes finished jobs: a scan's result is kept, an operation's returned.
    pub fn poll(&mut self) -> Option<OpResult> {
        if self.scan_job.as_ref().is_some_and(Job::is_finished) {
            match self.scan_job.take().unwrap().join() {
                Ok(Ok(scan)) => {
                    self.error = None;
                    self.scan = Some(scan);
                }
                Ok(Err(e)) => {
                    self.error = Some(e);
                    self.scan = None;
                }
                Err(_) => self.error = Some("Looking at the git repository failed".into()),
            }
        }
        if self.op.as_ref().is_some_and(|(_, j)| j.is_finished()) {
            let (_, job) = self.op.take().unwrap();
            self.force = true;
            let result = job.join().unwrap_or_else(|_| Err("Git failed".into()));
            self.outcome = Some(match &result {
                Ok(done) => (done.status.clone(), false),
                Err(e) => (e.clone(), true),
            });
            if let Ok(done) = &result
                && done.committed
            {
                self.message.clear();
                self.typed.clear();
                self.amend = false;
            }
            return Some(result);
        }
        None
    }

    /// Runs `f` in the background unless an operation runs already.
    fn start(&mut self, label: &str, f: impl FnOnce(&vcs::Git) -> OpResult + Send + 'static) -> bool {
        if self.op.is_some() {
            return false;
        }
        let git = self.git.clone();
        self.outcome = None;
        self.op = Some((label.to_string(), background::spawn(move || f(&git))));
        true
    }

    /// The repository with this root, as last scanned.
    pub fn repo(&self, root: &std::path::Path) -> Option<&RepoState> {
        self.scan.as_ref()?.repos.iter().find(|r| r.repo.root() == root)
    }

    fn ticked(&self, root: &std::path::Path, pick: &Pick) -> bool {
        !self.unticked.contains(&(root.to_path_buf(), pick.clone()))
    }

    fn set_ticked(&mut self, root: &std::path::Path, pick: Pick, on: bool) {
        let key = (root.to_path_buf(), pick);
        if on {
            self.unticked.remove(&key);
        } else {
            self.unticked.insert(key);
        }
    }

    /// What a commit takes ([`sg::picks`]): by repository root, with whether it has
    /// unsaved edits.
    pub fn selection(&self) -> Vec<(PathBuf, Pick, bool)> {
        let Some(scan) = &self.scan else { return Vec::new() };
        let mut out = Vec::new();
        for r in &scan.repos {
            let root = r.repo.root();
            let picks = sg::picks(&r.items, |p| self.ticked(root, p));
            out.extend(picks.into_iter().map(|(p, unsaved)| (root.to_path_buf(), p, unsaved)));
        }
        out
    }

    /// Why Commit can't go now, if it can't.
    pub fn commit_issue(&self) -> Option<&'static str> {
        let selection = self.selection();
        let repos: HashSet<&PathBuf> = selection.iter().map(|(r, _, _)| r).collect();
        if self.message.trim().is_empty() {
            Some("Type a commit message")
        } else if selection.is_empty() && !self.amend {
            Some("Tick what to commit")
        } else if self.amend && repos.len() > 1 {
            Some("Amend works on one repository: tick items of one only")
        } else {
            None
        }
    }

    /// Commits the ticked items (saved by now) with the message, one commit per
    /// repository, and pushes those if `push`. `input` is what is open, all saved.
    pub fn commit(&mut self, input: Input, push: bool) -> bool {
        let selection: Vec<(PathBuf, Pick)> = self.selection().into_iter().map(|(r, p, _)| (r, p)).collect();
        let (message, amend) = (self.message.clone(), self.amend);
        // Amending with nothing ticked: the project's repository (its message only).
        let amend_root = selection
            .first()
            .map(|(r, _)| r.clone())
            .or_else(|| self.scan.as_ref()?.project_repo().map(|r| r.repo.root().to_path_buf()));
        let label = if push { "Committing and pushing…" } else { "Committing…" };
        self.start(label, move |git| {
            let scan = sg::scan(git, &input).map_err(|e| e.to_string())?;
            let mut done = Vec::new();
            for r in &scan.repos {
                let root = r.repo.root();
                let picks: Vec<Pick> = selection.iter().filter(|(sr, _)| sr == root).map(|(_, p)| p.clone()).collect();
                let changes = sg::changes(&r.items, &picks);
                let paths: Vec<String> = changes.iter().flat_map(|c| c.paths().map(str::to_string)).collect();
                let amending = amend && amend_root.as_deref() == Some(root);
                if paths.is_empty() && !amending {
                    continue;
                }
                r.repo.commit(&paths, &message, amending).map_err(|e| format!("{}: {e}", r.name()))?;
                done.push(r);
            }
            if done.is_empty() {
                return Err("Nothing changed to commit".into());
            }
            if push {
                for r in &done {
                    r.repo.push().map_err(|e| format!("Committed, but the push failed: {e}"))?;
                }
            }
            let names: Vec<String> = done.iter().map(|r| r.name()).collect();
            let what = match (amend, push) {
                (true, true) => "Amended and pushed",
                (true, false) => "Amended the last commit",
                (false, true) => "Committed and pushed",
                (false, false) => "Committed",
            };
            Ok(Done { status: format!("{what} ({})", names.join(", ")), committed: true, ..Default::default() })
        })
    }

    /// Pushes the repositories with commits to push (or a branch without upstream).
    pub fn push(&mut self) -> bool {
        let Some(scan) = &self.scan else { return false };
        let repos: Vec<Repo> = (scan.repos.iter())
            .filter(|r| r.status.ahead > 0 || (r.status.upstream.is_none() && r.last_message.is_some()))
            .map(|r| r.repo.clone())
            .collect();
        if repos.is_empty() {
            self.outcome = Some(("Nothing to push".into(), false));
            return false;
        }
        self.start("Pushing…", move |_| {
            for r in &repos {
                r.push().map_err(|e| e.to_string())?;
            }
            Ok(Done { status: "Pushed".into(), ..Default::default() })
        })
    }

    /// What reading files again after a change of `repo`'s work tree takes.
    fn reload_of(r: &RepoState) -> (bool, Vec<PathBuf>) {
        (r.has_project, r.libraries.clone())
    }

    /// Fetches and updates the project's repository: at once when no file changed on both
    /// sides, else after [`GitState::conflict`] was answered.
    pub fn update(&mut self) -> bool {
        let Some(r) = self.scan.as_ref().and_then(Scan::project_repo) else { return false };
        let state = r.clone();
        self.start("Updating…", move |_| {
            let repo = &state.repo;
            repo.fetch().map_err(|e| e.to_string())?;
            let plan = repo.plan_update().map_err(|e| e.to_string())?;
            if !plan.both_changed.is_empty() {
                let n = plan.both_changed.len();
                let files = if n == 1 { "1 file".to_string() } else { format!("{n} files") };
                let status = format!("{files} changed here and on {}: choose a side", plan.upstream);
                let files = plan.both_changed.iter().map(|p| (p.clone(), state.label(p), Side::Mine)).collect();
                let conflict = Conflict { repo: repo.clone(), plan, files };
                return Ok(Done { status, conflict: Some(conflict), ..Default::default() });
            }
            let updated = repo.update(&plan, |_| Side::Mine).map_err(|e| e.to_string())?;
            let (reload_project, reload_libraries) = Self::reload_of(&state);
            Ok(match updated {
                vcs::Updated::UpToDate => Done { status: "Up to date".into(), ..Default::default() },
                vcs::Updated::FastForward | vcs::Updated::Merged => Done {
                    status: format!("Updated from {} ({} commits)", plan.upstream, plan.behind),
                    reload_project,
                    reload_libraries,
                    ..Default::default()
                },
            })
        })
    }

    /// Merges with the sides the conflict dialog chose.
    fn finish_update(&mut self, c: Conflict) -> bool {
        let reload = self.repo(c.repo.root()).map(Self::reload_of).unwrap_or((true, Vec::new()));
        self.start("Updating…", move |_| {
            let side = |p: &str| c.files.iter().find(|(f, _, _)| f == p).map_or(Side::Mine, |(_, _, s)| *s);
            c.repo.update(&c.plan, side).map_err(|e| e.to_string())?;
            Ok(Done {
                status: format!("Merged {} ({} commits)", c.plan.upstream, c.plan.behind),
                reload_project: reload.0,
                reload_libraries: reload.1,
                ..Default::default()
            })
        })
    }

    pub fn checkout(&mut self, branch: Branch) -> bool {
        let Some(r) = self.scan.as_ref().and_then(Scan::project_repo) else { return false };
        let (repo, (reload_project, reload_libraries)) = (r.repo.clone(), Self::reload_of(r));
        self.start("Checking out…", move |_| {
            repo.checkout(&branch).map_err(|e| e.to_string())?;
            let status = format!("Checked out {}", branch.local_name());
            Ok(Done { status, reload_project, reload_libraries, ..Default::default() })
        })
    }

    pub fn new_branch(&mut self, name: String) -> bool {
        let Some(r) = self.scan.as_ref().and_then(Scan::project_repo) else { return false };
        let repo = r.repo.clone();
        self.start("Making the branch…", move |_| {
            repo.create_branch(&name).map_err(|e| e.to_string())?;
            Ok(Done { status: format!("On the new branch {name}"), ..Default::default() })
        })
    }

    /// Whether `name` would do for a new branch of the project's repository (checked in
    /// the dialog as it's typed).
    pub fn branch_name_issue(&self, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return Some("A branch needs a name".into());
        }
        let bad = name.contains(char::is_whitespace)
            || name.contains("..")
            || name.starts_with(['-', '/'])
            || name.ends_with(['/', '.'])
            || name.ends_with(".lock")
            || name.contains(['~', '^', ':', '?', '*', '[', '\\'])
            || name.contains("@{");
        if bad {
            return Some("Not a valid branch name".into());
        }
        let r = self.scan.as_ref().and_then(Scan::project_repo)?;
        r.branches.iter().any(|b| !b.remote && b.name == name).then(|| "A branch of this name exists".into())
    }

    /// Throws away an item's changes in its files.
    /// The items of a repository `picks` touch: what reading again after a discard takes.
    pub fn touched(&self, root: &std::path::Path, picks: &[Pick]) -> Vec<What> {
        let Some(r) = self.repo(root) else { return Vec::new() };
        let changes = sg::changes(&r.items, picks);
        let hit =
            |i: &&Item| picks.contains(&Pick::Item(i.what.clone())) || i.changes.iter().any(|c| changes.contains(c));
        r.items.iter().filter(hit).map(|i| i.what.clone()).collect()
    }

    /// Throws away the changes `picks` stand for (`label` names them).
    pub fn discard(&mut self, root: PathBuf, picks: Vec<Pick>, label: String) -> bool {
        let Some(r) = self.repo(&root) else { return false };
        let (repo, changes) = (r.repo.clone(), sg::changes(&r.items, &picks));
        let touched = self.touched(&root, &picks);
        let reload_project = touched.iter().any(|w| matches!(w, What::Project(_)));
        let reload_libraries =
            touched.into_iter().filter_map(|w| if let What::Library(p) = w { Some(p) } else { None }).collect();
        self.start("Discarding…", move |_| {
            repo.discard(&changes).map_err(|e| e.to_string())?;
            Ok(Done {
                status: format!("Discarded the changes of {label}"),
                reload_project,
                reload_libraries,
                ..Default::default()
            })
        })
    }

    pub fn init(&mut self, dir: PathBuf) -> bool {
        self.start("Creating the repository…", move |git| {
            sg::init(git, &dir).map_err(|e| e.to_string())?;
            Ok(Done { status: format!("Created a git repository in {}", dir.display()), ..Default::default() })
        })
    }

    /// The branch the project's repository is on, for the header ("main").
    pub fn branch(&self) -> Option<String> {
        let r = self.scan.as_ref()?.project_repo()?;
        Some(r.status.branch.clone().unwrap_or_else(|| "detached".into()))
    }

    // ------------------------------------------------------------------------------------
    // The panel

    /// The Git panel. `saved`: the project has a folder.
    pub fn panel_ui(&mut self, ui: &mut Ui, saved: bool) -> Option<GitAct> {
        let mut act = None;
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(theme::warn()));
            return None;
        }
        if !saved {
            ui.label(RichText::new("Save the project to put it under version control.").color(theme::text_dim()));
            return None;
        }
        let Some(scan) = &self.scan else {
            ui.label(RichText::new("Looking for changes…").color(theme::text_dim()));
            return None;
        };
        let scan = scan.clone();
        // The commit box at the bottom, the changes above it.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            if let Some(a) = self.commit_box_ui(ui, &scan) {
                act = Some(a);
            }
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(ui.available_size(), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if let Some(a) = self.changes_ui(ui, &scan) {
                        act = Some(a);
                    }
                });
            });
        });
        act
    }

    fn changes_ui(&mut self, ui: &mut Ui, scan: &Scan) -> Option<GitAct> {
        let mut act = None;
        if scan.project_outside {
            ui.label(RichText::new("The project folder is in no git repository.").color(theme::text_dim()));
            if ui.button("Create repository").on_hover_text("git init in the project folder").clicked() {
                act = Some(GitAct::Init);
            }
            ui.add_space(8.0);
        }
        // One repository: its branch is in the title row. Several: a header each.
        let several = scan.repos.len() > 1 || scan.repos.first().is_some_and(|r| !r.has_project);
        for r in &scan.repos {
            if several {
                repo_header_ui(ui, r);
            }
            if r.items.is_empty() {
                ui.label(RichText::new("No changes").color(theme::text_dim()));
            }
            let root = r.repo.root().to_path_buf();
            for node in sg::tree(&r.items) {
                if let Some(a) = self.node_ui(ui, &root, &node, 0) {
                    act = Some(a);
                }
            }
            ui.add_space(8.0);
        }
        if !scan.outside.is_empty() {
            let names: Vec<String> =
                scan.outside.iter().filter_map(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned()).collect();
            ui.label(
                RichText::new(format!("In no git repository: {}", names.join(", "))).color(theme::text_dim()).small(),
            );
        }
        act
    }

    /// A row of the change tree, with its children when open.
    fn node_ui(&mut self, ui: &mut Ui, root: &std::path::Path, node: &Node, depth: usize) -> Option<GitAct> {
        let mut act = None;
        let group = !node.children.is_empty();
        let key = (root.to_path_buf(), node.id.clone());
        let open = self.expanded.contains(&key);
        let leaves = node.leaves();
        let on = leaves.iter().filter(|p| self.ticked(root, p)).count();
        let row = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(depth as f32 * INDENT);
                let (chevron, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                if group {
                    crate::project_panel::chevron_paint(ui.painter(), chevron, open, theme::text_dim());
                }
                // A group's box ticks all below it; some ticked shows as mixed.
                let mut all = on == leaves.len() && on > 0;
                let check = egui::Checkbox::new(&mut all, "").indeterminate(on > 0 && on < leaves.len());
                if ui.add(check).changed() {
                    let tick = on < leaves.len();
                    for p in &leaves {
                        self.set_ticked(root, p.clone(), tick);
                    }
                }
                let icon = node_icon(node);
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                icons::paint(ui.painter(), rect, icon, crate::project_panel::icon_color(icon));
                ui.add(egui::Label::new(&node.label).selectable(false));
                let (text, color) = node_state(node);
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(text).color(color).size(11.5)).selectable(false));
            });
        });
        let tip = match &node.row {
            Row::Item(item) if item.changes.is_empty() => "Unsaved: saved when committed".to_string(),
            Row::Item(item) => item.paths().collect::<Vec<_>>().join("\n"),
            Row::File(c) => c.paths().collect::<Vec<_>>().join(" ← "),
            Row::Folder => String::new(),
        };
        let response = if tip.is_empty() { row.response } else { row.response.on_hover_text(tip) };
        if group && response.clicked() {
            if open {
                self.expanded.remove(&key);
            } else {
                self.expanded.insert(key);
            }
        }
        let has_changes = match &node.row {
            Row::Item(item) => !item.changes.is_empty(),
            Row::File(_) | Row::Folder => true,
        };
        response.context_menu(|ui| {
            if has_changes && ui.button("Discard changes…").clicked() {
                act = Some(GitAct::Discard(root.to_path_buf(), leaves.clone(), node.label.clone()));
                ui.close();
            }
            if ui.button("Refresh").clicked() {
                act = Some(GitAct::Refresh);
                ui.close();
            }
        });
        if group && open {
            for child in &node.children {
                if let Some(a) = self.node_ui(ui, root, child, depth + 1) {
                    act = Some(a);
                }
            }
        }
        act
    }

    /// The commit message, Amend, and the buttons (drawn bottom up).
    fn commit_box_ui(&mut self, ui: &mut Ui, scan: &Scan) -> Option<GitAct> {
        let mut act = None;
        if let Some(label) = self.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(label).color(theme::text_dim()));
            });
        } else if let Some((text, failed)) = &self.outcome {
            let color = if *failed { theme::error() } else { theme::text_dim() };
            ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
        }
        let issue = self.commit_issue();
        let idle = self.op.is_none();
        ui.horizontal(|ui| {
            let commit = ui
                .add_enabled(idle && issue.is_none(), egui::Button::new("Commit"))
                .on_disabled_hover_text(issue.unwrap_or("Git is busy"));
            if commit.clicked() {
                act = Some(GitAct::Commit { push: false });
            }
            let both = ui
                .add_enabled(idle && issue.is_none(), egui::Button::new("Commit and Push"))
                .on_disabled_hover_text(issue.unwrap_or("Git is busy"));
            if both.clicked() {
                act = Some(GitAct::Commit { push: true });
            }
        });
        // Amend: the last commit's message to change, and a warning when it was pushed.
        let target = self.amend_target(scan);
        if self.amend && target.is_some_and(|r| r.head_pushed) {
            ui.label(
                RichText::new(
                    "The last commit was pushed: pushing the amended one needs a forced push, which isn't done here.",
                )
                .color(theme::warn())
                .small(),
            );
        }
        let can_amend = target.is_some_and(|r| r.last_message.is_some());
        let mut amend = self.amend;
        let check = ui
            .add_enabled(can_amend, egui::Checkbox::new(&mut amend, "Amend the last commit"))
            .on_hover_text("Replace the last commit: with the ticked changes, and the message as edited here")
            .on_disabled_hover_text("Amend works on one repository with a commit");
        if check.changed() {
            self.set_amend(amend, target.and_then(|r| r.last_message.clone()));
        }
        let edit = egui::TextEdit::multiline(&mut self.message)
            .hint_text("Commit message")
            .desired_rows(4)
            .desired_width(f32::INFINITY);
        let response = ui.add(edit);
        if std::mem::take(&mut self.focus_message) {
            response.request_focus();
        }
        // Cmd+Enter in the message commits.
        if response.has_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
            && idle
            && issue.is_none()
        {
            act = Some(GitAct::Commit { push: false });
        }
        act
    }

    /// The panel header's buttons (laid out right to left): refresh, push, update.
    pub fn header_ui(&mut self, ui: &mut Ui) -> Option<GitAct> {
        let mut act = None;
        let Some(scan) = &self.scan else { return None };
        let header = crate::project_panel::header_button;
        if header(ui, Icon::Refresh, "Look for changes again", false).clicked() {
            act = Some(GitAct::Refresh);
        }
        let ahead: usize = scan.repos.iter().map(|r| r.status.ahead).sum();
        let push = match ahead {
            0 => "Push".to_string(),
            1 => "Push (1 commit)".to_string(),
            n => format!("Push ({n} commits)"),
        };
        if header(ui, Icon::Push, &push, false).clicked() {
            act = Some(GitAct::Push);
        }
        if scan.project_repo().is_some() && header(ui, Icon::Update, "Update project: fetch and merge", false).clicked()
        {
            act = Some(GitAct::Update);
        }
        // The project's branch next to the title, in what the buttons leave.
        if let Some(r) = scan.project_repo() {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(4.0);
                branch_label_ui(ui, r);
            });
        }
        act
    }

    /// The repository Amend works on: the ticked items', else the project's.
    fn amend_target<'a>(&self, scan: &'a Scan) -> Option<&'a RepoState> {
        let roots: HashSet<PathBuf> = self.selection().into_iter().map(|(r, _, _)| r).collect();
        match roots.len() {
            0 => scan.project_repo(),
            1 => scan.repos.iter().find(|r| roots.contains(r.repo.root())),
            _ => None,
        }
    }

    fn set_amend(&mut self, on: bool, last: Option<String>) {
        self.amend = on;
        if on {
            self.typed = std::mem::take(&mut self.message);
            self.message = last.unwrap_or_default();
        } else {
            self.message = std::mem::take(&mut self.typed);
        }
    }

    // ------------------------------------------------------------------------------------
    // The branch menu

    /// The branch button in the Project panel's header, with its menu.
    pub fn branch_button_ui(&mut self, ui: &mut Ui) -> Option<GitAct> {
        let branch = self.branch()?;
        let mut act = None;
        // What the title on the left leaves (laid out right to left after the buttons;
        // a long name is shortened, no room at all leaves the icon).
        let room = ui.available_width() - 8.0;
        let font = egui::FontId::proportional(12.5);
        let mut job = egui::text::LayoutJob::simple_singleline(branch.clone(), font, ui.visuals().text_color());
        job.wrap = egui::text::TextWrapping::truncate_at_width((room - 26.0).max(0.0));
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let width = if room < 50.0 { 22.0 } else { galley.size().x + 26.0 };
        let (rect, button) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
        if button.hovered() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&button)) {
            ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let icon = egui::Rect::from_center_size(rect.left_center() + vec2(11.0, 0.0), vec2(14.0, 14.0));
        icons::paint(ui.painter(), icon, Icon::Branch, theme::text_dim());
        if width > 22.0 {
            let text_pos = rect.left_center() + vec2(20.0, -galley.size().y / 2.0);
            ui.painter().galley(text_pos, galley, ui.visuals().text_color());
        }
        let button = button.on_hover_text(format!("On {branch}: branches, update, commit and push"));
        egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(280.0);
            act = self.branch_menu_ui(ui);
            if act.is_some() {
                ui.close();
            }
        });
        act
    }

    fn branch_menu_ui(&mut self, ui: &mut Ui) -> Option<GitAct> {
        let mut act = None;
        // The app's field look: a menu's style has no padding for it.
        let search = ui
            .scope(|ui| {
                *ui.style_mut() = (*ui.ctx().global_style()).clone();
                crate::fields::search_field(ui, &mut self.branch_filter, |e| e.hint_text("Search branches"))
            })
            .inner;
        if ui.memory(|m| m.focused().is_none()) {
            search.request_focus();
        }
        let filter = self.branch_filter.trim().to_lowercase();
        let entry = |ui: &mut Ui, icon: Icon, label: &str| menu_row(ui, icon, theme::text_dim(), label, "");
        if filter.is_empty() {
            ui.add_space(4.0);
            let idle = self.op.is_none();
            ui.add_enabled_ui(idle, |ui| {
                if entry(ui, Icon::Update, "Update Project").clicked() {
                    act = Some(GitAct::Update);
                }
                if entry(ui, Icon::Commit, "Commit…").clicked() {
                    act = Some(GitAct::ShowCommit);
                }
                if entry(ui, Icon::Push, "Push").clicked() {
                    act = Some(GitAct::Push);
                }
                ui.separator();
                if entry(ui, Icon::Plus, "New Branch…").clicked() {
                    act = Some(GitAct::NewBranch);
                }
            });
        }
        let Some(r) = self.scan.as_ref().and_then(Scan::project_repo) else { return act };
        let matches = |b: &&Branch| filter.is_empty() || b.name.to_lowercase().contains(&filter);
        let local: Vec<&Branch> = r.branches.iter().filter(|b| !b.remote).filter(matches).collect();
        let remote: Vec<&Branch> = r.branches.iter().filter(|b| b.remote).filter(matches).collect();
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for (title, list) in [("Local", local), ("Remote", remote)] {
                if list.is_empty() {
                    continue;
                }
                ui.separator();
                ui.label(RichText::new(title).color(theme::text_dim()).small());
                for b in list {
                    if let Some(a) = branch_row_ui(ui, b) {
                        act = Some(a);
                    }
                }
            }
        });
        act
    }

    // ------------------------------------------------------------------------------------
    // The update's question

    /// The dialog for files both sides changed. Returns whether it was answered (the
    /// update goes on, or was cancelled).
    pub fn conflict_ui(&mut self, ctx: &egui::Context) -> bool {
        let Some(c) = &mut self.conflict else { return false };
        let mut answer = None;
        let modal = theme::dialog(ctx, crate::ids::unique("git-conflict"), "Update project", 460.0, |ui| {
            ui.label(format!(
                "These changed here and on {} too. Each takes one side whole: \
                 the other side's changes to it are lost.",
                c.plan.upstream
            ));
            ui.add_space(8.0);
            egui::Grid::new("git-conflict-files").num_columns(3).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                for (_, label, side) in &mut c.files {
                    ui.label(label.as_str());
                    ui.radio_value(side, Side::Mine, "Keep mine");
                    ui.radio_value(side, Side::Theirs, "Take theirs");
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("All mine").clicked() {
                    c.files.iter_mut().for_each(|f| f.2 = Side::Mine);
                }
                if ui.button("All theirs").clicked() {
                    c.files.iter_mut().for_each(|f| f.2 = Side::Theirs);
                }
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if theme::accent_button(ui, "Merge").clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_none() && modal.should_close() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                let c = self.conflict.take().unwrap();
                self.finish_update(c);
                true
            }
            Some(false) => {
                self.conflict = None;
                self.outcome = Some(("Update cancelled: nothing changed".into(), false));
                true
            }
            None => false,
        }
    }
}

/// A repository's name and branch, above its changes (when there are several).
fn repo_header_ui(ui: &mut Ui, r: &RepoState) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(r.name()).strong()).on_hover_text(r.repo.root().display().to_string());
        branch_label_ui(ui, r);
    });
}

/// A repository's branch, with the commits to push (↑) and to update from (↓).
fn branch_label_ui(ui: &mut Ui, r: &RepoState) {
    let branch = r.status.branch.as_deref().unwrap_or("detached");
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    icons::paint(ui.painter(), rect, Icon::Branch, theme::text_dim());
    let s = &r.status;
    let mut sync = Vec::new();
    if s.ahead > 0 {
        sync.push(format!("↑{}", s.ahead));
    }
    if s.behind > 0 {
        sync.push(format!("↓{}", s.behind));
    }
    let name = egui::Label::new(RichText::new(branch).color(theme::text_dim())).truncate();
    ui.add(name).on_hover_text(branch);
    if !sync.is_empty() {
        let upstream = s.upstream.as_deref().unwrap_or("upstream");
        let tip = format!("{} to push, {} to update from {upstream}", s.ahead, s.behind);
        ui.label(RichText::new(sync.join(" ")).color(theme::accent())).on_hover_text(tip);
    } else if s.upstream.is_none() && r.last_message.is_some() {
        ui.label(RichText::new("not pushed").color(theme::text_dim()).small())
            .on_hover_text("The branch has no upstream branch yet: Push makes one");
    }
}

/// A row of the branch menu: an icon, a label, and dim text at the right.
fn menu_row(ui: &mut Ui, icon: Icon, icon_color: Color32, label: &str, detail: &str) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 22.0), Sense::click());
    let enabled = ui.is_enabled();
    if response.hovered() && enabled {
        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.5) };
    let icon_rect = egui::Rect::from_center_size(rect.left_center() + vec2(12.0, 0.0), vec2(14.0, 14.0));
    icons::paint(ui.painter(), icon_rect, icon, fade(icon_color));
    let font = egui::FontId::proportional(13.0);
    let text = fade(ui.visuals().text_color());
    ui.painter().text(rect.left_center() + vec2(26.0, 0.0), egui::Align2::LEFT_CENTER, label, font, text);
    let small = egui::FontId::proportional(11.5);
    let right = rect.right_center() - vec2(6.0, 0.0);
    ui.painter().text(right, egui::Align2::RIGHT_CENTER, detail, small, theme::text_dim());
    response
}

fn branch_row_ui(ui: &mut Ui, b: &Branch) -> Option<GitAct> {
    let mut detail = b.upstream.clone().unwrap_or_default();
    if b.gone {
        detail = "upstream gone".into();
    } else if b.ahead + b.behind > 0 {
        detail = format!("{detail} ↑{} ↓{}", b.ahead, b.behind);
    }
    let (icon, color) = if b.current { (Icon::Check, theme::accent()) } else { (Icon::Branch, theme::text_dim()) };
    let response = menu_row(ui, icon, color, &b.name, &detail);
    let tip = if b.current { "Checked out" } else { "Check out" };
    (response.on_hover_text(tip).clicked() && !b.current).then(|| GitAct::Checkout(b.clone()))
}

/// How far a tree row goes in per level.
const INDENT: f32 = 16.0;

fn node_icon(node: &Node) -> Icon {
    match &node.row {
        Row::Item(item) => item_icon(&item.what),
        Row::Folder => Icon::Folder,
        Row::File(c) => match c.path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
            Some("pdf") => Icon::FilePdf,
            Some("csv") => Icon::Spreadsheet,
            Some("svg" | "png" | "jpg" | "jpeg") => Icon::Image,
            _ => Icon::File,
        },
    }
}

/// A row's state and its colour: an item's, a file's change, a folder's count.
fn node_state(node: &Node) -> (String, Color32) {
    match &node.row {
        Row::Item(item) => item_state(item),
        Row::File(c) => change_state(c.kind),
        Row::Folder => {
            let n = node.leaves().len();
            (if n == 1 { "1 file".into() } else { format!("{n} files") }, theme::text_dim())
        }
    }
}

fn change_state(kind: ChangeKind) -> (String, Color32) {
    let (text, color) = match kind {
        ChangeKind::New => ("new", theme::success()),
        ChangeKind::Modified => ("modified", theme::accent()),
        ChangeKind::Deleted => ("deleted", theme::text_dim()),
        ChangeKind::Renamed => ("renamed", theme::accent()),
        ChangeKind::Conflicted => ("conflict", theme::error()),
    };
    (text.into(), color)
}

fn item_icon(what: &What) -> Icon {
    match what {
        What::Project(Part::Schematic) => Icon::Schematic,
        What::Project(Part::Board) | What::Project(Part::Gerber) => Icon::Board,
        What::Project(Part::Library) | What::Library(_) => Icon::Library,
        What::Project(Part::Settings) => Icon::Project,
        What::Project(Part::Images) => Icon::Image,
        What::Project(Part::Assembly) => Icon::Part,
        What::Project(Part::Outputs) => Icon::FilePdf,
        What::File(_) => Icon::File,
    }
}

/// An item's state ("modified · unsaved") and its colour.
fn item_state(item: &Item) -> (String, Color32) {
    let all = |k: ChangeKind| !item.changes.is_empty() && item.changes.iter().all(|c| c.kind == k);
    let (mut text, color) = if item.changes.iter().any(|c| c.kind == ChangeKind::Conflicted) {
        ("conflict".to_string(), theme::error())
    } else if all(ChangeKind::New) {
        ("new".to_string(), theme::success())
    } else if all(ChangeKind::Deleted) {
        ("deleted".to_string(), theme::text_dim())
    } else if item.changes.is_empty() {
        (String::new(), theme::accent())
    } else {
        ("modified".to_string(), theme::accent())
    };
    if item.changes.len() > 1 {
        text = format!("{text} · {} files", item.changes.len());
    }
    if item.unsaved {
        text = if text.is_empty() { "unsaved".into() } else { format!("{text} · unsaved") };
    }
    (text, color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcs::Change;

    fn item(kinds: &[ChangeKind], unsaved: bool) -> Item {
        let changes =
            kinds.iter().enumerate().map(|(i, k)| Change { path: format!("f{i}"), kind: *k, from: None }).collect();
        Item { what: What::File("f".into()), label: "f".into(), changes, unsaved }
    }

    #[test]
    fn item_states_say_what_changed() {
        assert_eq!(item_state(&item(&[ChangeKind::Modified], false)).0, "modified");
        assert_eq!(item_state(&item(&[ChangeKind::New, ChangeKind::New], false)).0, "new · 2 files");
        assert_eq!(item_state(&item(&[ChangeKind::New, ChangeKind::Deleted], true)).0, "modified · 2 files · unsaved");
        assert_eq!(item_state(&item(&[], true)).0, "unsaved");
        assert_eq!(item_state(&item(&[ChangeKind::Deleted], false)).0, "deleted");
    }

    #[test]
    fn branch_names_are_checked() {
        let g = GitState::default();
        assert!(g.branch_name_issue("").is_some());
        assert!(g.branch_name_issue("has space").is_some());
        assert!(g.branch_name_issue("a..b").is_some());
        assert!(g.branch_name_issue("feature/").is_some());
        // Without a scan the existing branches aren't known: fine otherwise.
        assert_eq!(g.branch_name_issue("feature/zones"), None);
    }

    #[test]
    fn commit_needs_a_message_and_a_ticked_item() {
        let mut g = GitState::default();
        assert_eq!(g.commit_issue(), Some("Type a commit message"));
        g.message = "Fix".into();
        assert_eq!(g.commit_issue(), Some("Tick what to commit"));
        g.amend = true;
        assert_eq!(g.commit_issue(), None, "amending the message only");
    }
}
