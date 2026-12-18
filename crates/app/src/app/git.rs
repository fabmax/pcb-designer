//! The window's side of git ([`crate::git_ui`]): what the panel and branch menu ask for
//! carried out (saving before a commit, asking about unsaved edits before a checkout),
//! the jobs driven by the project's lead window, and the project read again when git
//! changed its files.

use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use session::git::{Input, LibraryInput, Pick, What};

use super::*;
use crate::git_ui::{Done, GitAct};

impl WindowCtx<'_> {
    /// Once per frame, in the project's lead window: take finished jobs, look at the files
    /// again when the project or its libraries changed, show the update's question.
    pub(super) fn git_frame(&mut self, ctx: &egui::Context) {
        if !self.lead() {
            return;
        }
        if let Some(result) = self.proj.git.poll() {
            self.git_done(result);
        }
        // Coming back to the window: files may have changed outside (a terminal).
        let focused = ctx.input(|i| i.focused);
        if focused && !self.win.git_focused {
            self.proj.git.refresh();
        }
        self.win.git_focused = focused;
        // Unsaved edits are compared with the files only while the panel shows them.
        let panel = self.win.dock.is_open(Panel::Git);
        let key = self.git_key(panel);
        match self.proj.git.due(key) {
            Ok(()) => {
                let (input, project) = self.git_input(panel);
                self.proj.git.start_scan(input, project);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(Some(wait)) => ctx.request_repaint_after(wait),
            Err(None) => {}
        }
        if self.proj.git.running() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.proj.git.conflict_ui(ctx);
    }

    /// What the project and its libraries are, saved or not: a scan follows its changes.
    fn git_key(&self, unsaved: bool) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let doc = self.doc();
        (&doc.path, doc.is_modified(), unsaved).hash(&mut h);
        if unsaved && doc.is_modified() {
            doc.revision.hash(&mut h);
        }
        for l in self.proj.session.libraries.iter() {
            (&l.doc.path, l.doc.is_modified()).hash(&mut h);
        }
        h.finish()
    }

    /// What a scan looks at; with `unsaved`, the project to compare with its files.
    fn git_input(&self, unsaved: bool) -> (Input, Option<Project>) {
        let doc = self.doc();
        let libraries = (self.proj.session.libraries.iter())
            .filter_map(|l| {
                let path = l.doc.path.clone()?;
                Some(LibraryInput { path, name: l.doc.name().to_string(), unsaved: l.doc.is_modified() })
            })
            .collect();
        let project = (unsaved && doc.is_modified()).then(|| doc.project().clone());
        (Input { project_dir: doc.path.clone(), unsaved_parts: Vec::new(), libraries }, project)
    }

    /// A finished operation: files read again, the outcome said.
    fn git_done(&mut self, result: Result<Done, String>) {
        match result {
            Ok(done) => {
                if done.reload_project || !done.reload_libraries.is_empty() {
                    self.reload_from_disk(&done.reload_libraries);
                }
                if let Some(c) = done.conflict {
                    self.proj.git.conflict = Some(c);
                } else {
                    self.set_status(done.status);
                }
            }
            Err(e) => {
                self.set_status(format!("Git: {e}"));
                self.win.dock.show(Panel::Git);
            }
        }
    }

    /// Reads the project and the library files `libraries` again after git changed them.
    fn reload_from_disk(&mut self, libraries: &[PathBuf]) {
        match self.proj.session.reload(libraries) {
            Ok(r) => {
                // What was unsaved is gone with the files' new contents.
                if let Some(slot) = &mut self.proj.recovery {
                    slot.clear();
                }
                for l in r.dropped {
                    self.close_lib_tabs(l.key);
                }
                self.reconcile_tabs();
                self.drop_orphan_tabs();
                self.refresh_outputs();
                if !r.failed.is_empty() {
                    self.set_status(format!("Libraries not read again: {}", r.failed.join("; ")));
                }
            }
            Err(e) => self.set_status(format!(
                "The project's files changed, but they don't load ({e}): the project stays as it was"
            )),
        }
    }

    /// The Git panel.
    pub(super) fn git_panel_ui(&mut self, ui: &mut egui::Ui) {
        let saved = self.doc().path.is_some();
        if let Some(act) = self.proj.git.panel_ui(ui, saved) {
            self.git_act(act);
        }
        if self.proj.git.running() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    /// The Git panel's header buttons.
    pub(super) fn git_header_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(act) = self.proj.git.header_ui(ui) {
            self.git_act(act);
        }
    }

    /// The branch button in the Project panel's header.
    pub(super) fn git_branch_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(act) = self.proj.git.branch_button_ui(ui) {
            self.git_act(act);
        }
    }

    /// The keyboard's git actions.
    pub(super) fn git_action(&mut self, action: Action) {
        match action {
            Action::GitCommit => self.git_act(GitAct::ShowCommit),
            Action::GitPush => self.git_act(GitAct::Push),
            Action::GitUpdate => self.git_act(GitAct::Update),
            _ => {}
        }
    }

    /// Carries out what the panel or the branch menu asked for: in the lead window, which
    /// runs the project's git jobs.
    pub(super) fn git_act(&mut self, act: GitAct) {
        if !self.lead() {
            if let GitAct::ShowCommit = act {
                self.show_commit();
            }
            return self.for_lead(Box::new(move |a| a.git_act(act)));
        }
        if self.proj.git.busy().is_some() && !matches!(act, GitAct::ShowCommit | GitAct::Refresh) {
            return self.set_status("Git is busy");
        }
        let no_repo = self.proj.git.scan.as_ref().and_then(|s| s.project_repo()).is_none();
        match act {
            GitAct::ShowCommit => self.show_commit(),
            GitAct::Refresh => self.proj.git.refresh(),
            GitAct::Commit { push } => self.git_commit(push),
            GitAct::Push => {
                self.proj.git.push();
            }
            GitAct::Update | GitAct::Checkout(_) | GitAct::NewBranch if no_repo => {
                self.set_status("The project is in no git repository");
            }
            GitAct::Update => self.git_unsaved_then("updating", |a| {
                a.proj.git.update();
            }),
            GitAct::Checkout(branch) => {
                let what = format!("checking out {}", branch.local_name());
                self.git_unsaved_then(&what, move |a| {
                    a.proj.git.checkout(branch);
                });
            }
            GitAct::NewBranch => {
                self.win.rename = Some(Rename { what: Naming::NewBranch, text: String::new(), focused: false });
            }
            GitAct::Discard(root, picks, label) => self.git_discard(root, picks, label),
            GitAct::Init => {
                if let Some(dir) = self.doc().path.clone() {
                    self.proj.git.init(dir);
                }
            }
        }
    }

    fn show_commit(&mut self) {
        self.win.dock.show(Panel::Git);
        self.proj.git.focus_message = true;
    }

    /// Commit: what's ticked and unsaved is saved first, then committed.
    fn git_commit(&mut self, push: bool) {
        if let Some(issue) = self.proj.git.commit_issue() {
            self.win.dock.show(Panel::Git);
            return self.set_status(issue);
        }
        let selection = self.proj.git.selection();
        let mut project = false;
        for (_, what, unsaved) in &selection {
            match what {
                Pick::Item(What::Project(_)) if *unsaved => project = true,
                Pick::Item(What::Library(path)) if *unsaved => {
                    let key =
                        self.proj.session.libraries.iter().find(|l| l.doc.path.as_ref() == Some(path)).map(|l| l.key);
                    if let Some(key) = key
                        && !matches!(self.save_library(key, false, None), SaveOutcome::Saved)
                    {
                        return;
                    }
                }
                _ => {}
            }
        }
        if project && !matches!(self.save(false, None), SaveOutcome::Saved) {
            return;
        }
        let (input, _) = self.git_input(false);
        self.proj.git.commit(input, push);
    }

    /// Runs `then` once the project and libraries have no unsaved edits: saved, or (Don't
    /// Save) to be lost when git's files are read.
    fn git_unsaved_then(&mut self, what: &str, then: impl FnOnce(&mut WindowCtx<'_>) + Send + 'static) {
        let libs: Vec<u64> = self
            .proj
            .session
            .libraries
            .iter()
            .filter(|l| l.doc.is_modified() && l.doc.path.is_some())
            .map(|l| l.key)
            .collect();
        if !self.doc().is_modified() && libs.is_empty() {
            return then(self);
        }
        let question = format!("Save the unsaved changes before {what}? Don't Save discards them.");
        self.show_ask(crate::ask::Prompt::save(
            question,
            Box::new(move |a, answer| match answer {
                crate::ask::Answer::Primary => {
                    for key in libs {
                        if !matches!(a.save_library(key, false, None), SaveOutcome::Saved) {
                            return;
                        }
                    }
                    if a.doc().is_modified() && !matches!(a.save(false, None), SaveOutcome::Saved) {
                        return;
                    }
                    then(a);
                }
                crate::ask::Answer::Secondary => then(a),
                crate::ask::Answer::Cancel | crate::ask::Answer::Selected(_) => {}
            }),
        ));
    }

    /// Discard changes (`picks` of the repository `root`, called `label`), asking first:
    /// the files go back to the last commit.
    fn git_discard(&mut self, root: PathBuf, picks: Vec<Pick>, label: String) {
        let touched = self.proj.git.touched(&root, &picks);
        let lib_unsaved = |p: &PathBuf| {
            self.proj.session.libraries.iter().any(|l| l.doc.path.as_ref() == Some(p) && l.doc.is_modified())
        };
        let unsaved = touched.iter().any(|w| match w {
            What::Project(_) => self.doc().is_modified(),
            What::Library(p) => lib_unsaved(p),
            What::File(_) => false,
        });
        let mut question = format!("Discard the changes of {label}? Its files go back to the last commit.");
        if unsaved {
            question += " The unsaved edits of the project or library are lost too.";
        }
        self.show_ask(crate::ask::Prompt::confirm(
            "Discard changes",
            question,
            "Discard",
            Box::new(move |a, answer| {
                if answer == crate::ask::Answer::Primary {
                    a.proj.git.discard(root, picks, label);
                }
            }),
        ));
    }
}
