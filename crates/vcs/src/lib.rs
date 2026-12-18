//! Git through its command-line tool, so the user's own setup applies (SSH keys and agent,
//! credential helpers, hooks, signing). Every call blocks until git is done: run them off
//! the frame. Paths in and out are relative to the repository's root, with `/`.
//!
//! Git never asks on a terminal (`GIT_TERMINAL_PROMPT=0`): a push that needs a password
//! fails with git's message instead of hanging.

mod parse;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use parse::{Branch, Change, ChangeKind, Status};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Git was not found. Is it installed?")]
    NotFound,
    /// Git's own message.
    #[error("{0}")]
    Git(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected output of git: {0}")]
    Parse(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// How git is run: the program and extra environment (tests isolate it from the user's
/// configuration this way).
#[derive(Clone, Debug)]
pub struct Git {
    program: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl Default for Git {
    fn default() -> Self {
        Git { program: "git".into(), env: Vec::new() }
    }
}

impl Git {
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs git with `key=value` in its environment as well.
    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Git's version (`2.45.1`), or [`Error::NotFound`].
    pub fn version(&self) -> Result<String> {
        let out = self.run(Path::new("."), &["--version"], None)?;
        Ok(out.trim().trim_start_matches("git version ").to_string())
    }

    /// The repository `path` (a file or folder) is in, if any.
    pub fn open(&self, path: &Path) -> Result<Option<Repo>> {
        let mut dir = path;
        // A file, or a folder not made yet: ask from the closest folder there is.
        while !dir.is_dir() {
            match dir.parent() {
                Some(p) => dir = p,
                None => return Ok(None),
            }
        }
        let out = self.output(dir, &["rev-parse", "--show-toplevel"], None)?;
        if !out.status.success() {
            return Ok(None);
        }
        let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if root.is_empty() {
            // Inside `.git` itself.
            return Ok(None);
        }
        Ok(Some(Repo::new(self.clone(), PathBuf::from(root))))
    }

    /// Makes `dir` a repository (`git init`).
    pub fn init(&self, dir: &Path) -> Result<Repo> {
        self.run(dir, &["init"], None)?;
        self.open(dir)?.ok_or_else(|| Error::Git(format!("{} is no repository after git init", dir.display())))
    }

    fn command(&self, dir: &Path) -> Command {
        let mut c = Command::new(&self.program);
        c.current_dir(dir)
            .args(["-c", "core.quotepath=off", "-c", "color.ui=false"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        c
    }

    fn output(&self, dir: &Path, args: &[&str], stdin: Option<&str>) -> Result<std::process::Output> {
        let mut c = self.command(dir);
        c.args(args).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        let mut child = c.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error::NotFound,
            _ => Error::Io(e),
        })?;
        if let Some(text) = stdin {
            use std::io::Write;
            // Dropped at the end of the block: git sees the end of its input.
            let mut pipe = child.stdin.take().expect("piped");
            pipe.write_all(text.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        log::debug!("git {} → {}", args.join(" "), out.status);
        Ok(out)
    }

    /// Runs git in `dir`; its output, or its message as the error.
    fn run(&self, dir: &Path, args: &[&str], stdin: Option<&str>) -> Result<String> {
        let out = self.output(dir, args, stdin)?;
        if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(failure(&out)) }
    }
}

/// Git's message of a failed run: what it wrote to stderr, else to stdout ("nothing to
/// commit" goes there).
fn failure(out: &std::process::Output) -> Error {
    let err = String::from_utf8_lossy(&out.stderr);
    let msg = if err.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { err };
    let msg = msg.trim();
    Error::Git(if msg.is_empty() { format!("git failed ({})", out.status) } else { msg.to_string() })
}

/// A side of a merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Ours: what this branch has.
    Mine,
    /// What the upstream branch has.
    Theirs,
}

/// What an update would do, found without touching the work tree (after a fetch).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdatePlan {
    pub upstream: String,
    /// Commits only here.
    pub ahead: usize,
    /// Commits only upstream.
    pub behind: usize,
    /// Both sides changed these files since they parted: each takes one side whole.
    pub both_changed: Vec<String>,
}

/// What an update did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Updated {
    UpToDate,
    FastForward,
    Merged,
}

/// A repository, by its root folder.
#[derive(Clone, Debug)]
pub struct Repo {
    git: Git,
    root: PathBuf,
    /// The root as the file system names it (symbolic links resolved), to match paths.
    canonical: PathBuf,
}

impl Repo {
    fn new(git: Git, root: PathBuf) -> Self {
        let canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
        Repo { git, root, canonical }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        self.git.run(&self.root, args, None)
    }

    fn run_in(&self, args: &[&str], stdin: &str) -> Result<String> {
        self.git.run(&self.root, args, Some(stdin))
    }

    /// `path` relative to the root, with `/`; `None` outside the repository. The path
    /// needn't exist (a deleted file).
    pub fn relative(&self, path: &Path) -> Option<String> {
        let path = canonical_lenient(path);
        let rel = path.strip_prefix(&self.canonical).ok()?;
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        Some(parts.join("/"))
    }

    /// The absolute path of a repository path.
    pub fn absolute(&self, rel: &str) -> PathBuf {
        rel.split('/').fold(self.root.clone(), |p, part| p.join(part))
    }

    /// The branch, its upstream and the changed files (untracked ones one by one).
    pub fn status(&self) -> Result<Status> {
        let out = self.run(&["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all"])?;
        parse::status(&out)
    }

    /// Local branches, then remote ones (without `origin/HEAD`).
    pub fn branches(&self) -> Result<Vec<Branch>> {
        let out = self.run(&[
            "for-each-ref",
            "--format=%(refname)%00%(HEAD)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(symref)",
            "refs/heads",
            "refs/remotes",
        ])?;
        parse::branches(&out)
    }

    fn has_commits(&self) -> bool {
        self.run(&["rev-parse", "--verify", "-q", "HEAD"]).is_ok()
    }

    /// Commits `paths` (changed files of [`status`](Self::status), new ones too) with
    /// `message`, leaving other changes alone, staged or not. `amend` replaces the last
    /// commit (`paths` may then be empty: a new message only).
    pub fn commit(&self, paths: &[String], message: &str, amend: bool) -> Result<()> {
        if message.trim().is_empty() {
            return Err(Error::Git("The commit message is empty".into()));
        }
        if paths.is_empty() && !amend {
            return Err(Error::Git("Nothing to commit".into()));
        }
        if !paths.is_empty() {
            let mut add = vec!["add", "-A", "--"];
            add.extend(paths.iter().map(String::as_str));
            self.run(&add)?;
        }
        let mut args = vec!["commit", "--cleanup=whitespace", "-F", "-"];
        if amend {
            args.push("--amend");
        }
        if paths.is_empty() {
            args.push("--only");
        } else {
            args.push("--");
            args.extend(paths.iter().map(String::as_str));
        }
        self.run_in(&args, message)?;
        Ok(())
    }

    /// The last commit's message (for amending).
    pub fn last_message(&self) -> Result<Option<String>> {
        if !self.has_commits() {
            return Ok(None);
        }
        Ok(Some(self.run(&["log", "-1", "--format=%B"])?.trim_end().to_string()))
    }

    /// Whether a remote branch has the last commit already (amending it means a forced
    /// push then).
    pub fn head_pushed(&self) -> Result<bool> {
        if !self.has_commits() {
            return Ok(false);
        }
        let out = self.run(&["for-each-ref", "--contains", "HEAD", "--format=%(refname)", "refs/remotes"])?;
        Ok(!out.trim().is_empty())
    }

    /// The remotes (`origin` …).
    pub fn remotes(&self) -> Result<Vec<String>> {
        Ok(self.run(&["remote"])?.lines().map(str::to_string).filter(|r| !r.is_empty()).collect())
    }

    /// Pushes the branch; a branch without upstream gets one on `origin` (or the only
    /// remote).
    pub fn push(&self) -> Result<()> {
        let status = self.status()?;
        let Some(branch) = status.branch else {
            return Err(Error::Git("Not on a branch: check out a branch to push".into()));
        };
        if status.upstream.is_some() {
            self.run(&["push"])?;
            return Ok(());
        }
        let remotes = self.remotes()?;
        let remote = match remotes.iter().find(|r| *r == "origin").or(remotes.first()) {
            Some(r) => r.clone(),
            None => return Err(Error::Git("The repository has no remote to push to".into())),
        };
        self.run(&["push", "-u", &remote, &format!("HEAD:refs/heads/{branch}")])?;
        Ok(())
    }

    /// Fetches the remotes' branches (deleted ones go).
    pub fn fetch(&self) -> Result<()> {
        if self.remotes()?.is_empty() {
            return Ok(());
        }
        self.run(&["fetch", "--all", "--prune"])?;
        Ok(())
    }

    /// Whether `name` can name a new branch.
    pub fn valid_branch_name(&self, name: &str) -> bool {
        !name.is_empty() && self.run(&["check-ref-format", "--branch", name]).is_ok()
    }

    /// Makes a branch at the current commit and checks it out.
    pub fn create_branch(&self, name: &str) -> Result<()> {
        if !self.valid_branch_name(name) {
            return Err(Error::Git(format!("\"{name}\" is no valid branch name")));
        }
        self.run(&["checkout", "-b", name])?;
        Ok(())
    }

    /// Checks out a branch of [`branches`](Self::branches). A remote one checks out the
    /// local branch of its name, made to track it if there's none.
    pub fn checkout(&self, branch: &Branch) -> Result<()> {
        if !branch.remote {
            self.run(&["checkout", &branch.name, "--"])?;
            return Ok(());
        }
        let local = branch.local_name();
        let exists = self.run(&["rev-parse", "--verify", "-q", &format!("refs/heads/{local}")]).is_ok();
        if exists {
            self.run(&["checkout", local, "--"])?;
        } else {
            self.run(&["checkout", "--track", &branch.name])?;
        }
        Ok(())
    }

    /// Throws changes away: changed files get the last commit's content back, new ones are
    /// deleted.
    pub fn discard(&self, changes: &[Change]) -> Result<()> {
        let mut restore = Vec::new();
        let mut delete = Vec::new();
        for c in changes {
            match c.kind {
                ChangeKind::New => delete.push(c.path.as_str()),
                ChangeKind::Renamed => {
                    delete.push(c.path.as_str());
                    restore.extend(c.from.as_deref());
                }
                ChangeKind::Modified | ChangeKind::Deleted | ChangeKind::Conflicted => restore.push(c.path.as_str()),
            }
        }
        if !delete.is_empty() {
            let mut args = vec!["rm", "--cached", "-q", "-f", "--ignore-unmatch", "--"];
            args.extend(&delete);
            self.run(&args)?;
            for p in &delete {
                let path = self.absolute(p);
                if path.exists() {
                    std::fs::remove_file(path)?;
                }
            }
        }
        if !restore.is_empty() {
            let mut args = vec!["checkout", "HEAD", "--"];
            args.extend(&restore);
            self.run(&args)?;
        }
        Ok(())
    }

    /// What [`update`](Self::update) would do, from what was fetched last.
    pub fn plan_update(&self) -> Result<UpdatePlan> {
        let status = self.status()?;
        let Some(upstream) = status.upstream else {
            return Err(Error::Git("The branch has no upstream branch to update from".into()));
        };
        let counts = self.run(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"])?;
        let mut n = counts.split_whitespace().map(|s| s.parse::<usize>());
        let (Some(Ok(ahead)), Some(Ok(behind))) = (n.next(), n.next()) else {
            return Err(Error::Parse(counts));
        };
        let mut both_changed = Vec::new();
        if ahead > 0 && behind > 0 {
            let base = self.run(&["merge-base", "HEAD", "@{upstream}"])?.trim().to_string();
            let changed = |to: &str| -> Result<Vec<String>> {
                let out = self.run(&["diff", "--name-only", "--no-renames", "-z", &base, to])?;
                Ok(out.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect())
            };
            let theirs = changed("@{upstream}")?;
            both_changed = changed("HEAD")?.into_iter().filter(|p| theirs.contains(p)).collect();
        }
        Ok(UpdatePlan { upstream, ahead, behind, both_changed })
    }

    /// Brings the upstream's commits in: a fast-forward, or a merge where a file changed
    /// on one side takes that side, and one changed on both the side `choose` gives. Files
    /// are never merged line by line. Fails, changing nothing, when uncommitted changes
    /// are in the way.
    pub fn update(&self, plan: &UpdatePlan, choose: impl Fn(&str) -> Side) -> Result<Updated> {
        if plan.behind == 0 {
            return Ok(Updated::UpToDate);
        }
        if plan.ahead == 0 {
            self.run(&["merge", "--ff-only", "@{upstream}"])?;
            return Ok(Updated::FastForward);
        }
        let out = self.git.output(&self.root, &["merge", "--no-ff", "--no-commit", "@{upstream}"], None)?;
        if !out.status.success() && !self.merging() {
            return Err(failure(&out));
        }
        let resolved = self.resolve(plan, choose).and_then(|_| self.run(&["commit", "--no-edit"]).map(drop));
        if let Err(e) = resolved {
            let _ = self.run(&["merge", "--abort"]);
            return Err(e);
        }
        Ok(Updated::Merged)
    }

    /// Whether a merge is under way (`MERGE_HEAD`).
    pub fn merging(&self) -> bool {
        self.run(&["rev-parse", "--verify", "-q", "MERGE_HEAD"]).is_ok()
    }

    fn resolve(&self, plan: &UpdatePlan, choose: impl Fn(&str) -> Side) -> Result<()> {
        for path in &plan.both_changed {
            let source = match choose(path) {
                Side::Mine => "HEAD",
                Side::Theirs => "MERGE_HEAD",
            };
            let exists = self.run(&["cat-file", "-e", &format!("{source}:{path}")]).is_ok();
            if exists {
                self.run(&["checkout", source, "--", path])?;
            } else {
                self.run(&["rm", "-q", "-f", "--ignore-unmatch", "--", path])?;
            }
        }
        let left = self.run(&["diff", "--name-only", "--diff-filter=U"])?;
        if !left.trim().is_empty() {
            return Err(Error::Git(format!("Files still conflict: {}", left.trim())));
        }
        Ok(())
    }
}

/// `path` with symbolic links resolved, as far as it exists (a deleted file's folder).
fn canonical_lenient(path: &Path) -> PathBuf {
    if let Ok(p) = path.canonicalize() {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => canonical_lenient(parent).join(name),
        _ => path.to_path_buf(),
    }
}
