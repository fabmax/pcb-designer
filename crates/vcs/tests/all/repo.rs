//! Real repositories in temporary folders, with git isolated from the user's settings.

use std::fs;
use std::path::Path;

use vcs::{ChangeKind, Git, Repo, Side, Updated};

fn git() -> Git {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    Git::new()
        .with_env("GIT_CONFIG_GLOBAL", null)
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_env("GIT_AUTHOR_NAME", "Test")
        .with_env("GIT_AUTHOR_EMAIL", "test@example.com")
        .with_env("GIT_COMMITTER_NAME", "Test")
        .with_env("GIT_COMMITTER_EMAIL", "test@example.com")
}

fn repo(dir: &Path) -> Repo {
    let r = git().init(dir).unwrap();
    git_in(dir, &["checkout", "-q", "-b", "main"]);
    r
}

/// Runs git directly (setting up what the crate has no call for).
fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

fn changes(r: &Repo) -> Vec<(String, ChangeKind)> {
    r.status().unwrap().changes.into_iter().map(|c| (c.path, c.kind)).collect()
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn opens_the_repository_of_a_path_inside() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(git().open(tmp.path()).unwrap().is_none(), "no repository yet");
    let r = repo(tmp.path());
    let sub = tmp.path().join("project");
    fs::create_dir(&sub).unwrap();
    let inner = git().open(&sub.join("board.json")).unwrap().expect("found from a file not made yet");
    assert_eq!(inner.relative(&sub.join("board.json")).as_deref(), Some("project/board.json"));
    assert_eq!(r.relative(Path::new("/elsewhere/x")), None);
    assert_eq!(r.absolute("project/board.json"), r.root().join("project").join("board.json"));
}

#[test]
fn commits_only_the_paths_given() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let r = repo(d);
    write(d, "board.json", "1");
    write(d, "schematic.json", "1");
    assert_eq!(r.status().unwrap().branch.as_deref(), Some("main"), "a branch before the first commit");
    r.commit(&paths(&["board.json", "schematic.json"]), "First", false).unwrap();
    assert!(changes(&r).is_empty());

    write(d, "board.json", "2");
    write(d, "schematic.json", "2");
    write(d, "images/logo.svg", "<svg/>");
    git_in(d, &["add", "schematic.json"]);
    assert_eq!(
        changes(&r),
        [
            ("board.json".into(), ChangeKind::Modified),
            ("schematic.json".into(), ChangeKind::Modified),
            ("images/logo.svg".into(), ChangeKind::New)
        ]
    );
    r.commit(&paths(&["board.json", "images/logo.svg"]), "Board\n\nwith a logo", false).unwrap();
    assert_eq!(changes(&r), [("schematic.json".into(), ChangeKind::Modified)], "the staged file stays out");
    assert_eq!(r.last_message().unwrap().as_deref(), Some("Board\n\nwith a logo"));

    fs::remove_file(d.join("board.json")).unwrap();
    assert_eq!(changes(&r)[0], ("board.json".into(), ChangeKind::Deleted));
    r.commit(&paths(&["board.json"]), "No board", false).unwrap();
    assert_eq!(changes(&r), [("schematic.json".into(), ChangeKind::Modified)]);
    assert!(r.commit(&[], "x", false).is_err(), "nothing selected");
    assert!(r.commit(&paths(&["schematic.json"]), "  ", false).is_err(), "no message");
}

#[test]
fn amends_the_last_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let r = repo(d);
    write(d, "board.json", "1");
    r.commit(&paths(&["board.json"]), "Frist", false).unwrap();
    write(d, "schematic.json", "1");
    r.commit(&[], "First", true).unwrap();
    assert_eq!(r.last_message().unwrap().as_deref(), Some("First"));
    assert_eq!(changes(&r), [("schematic.json".into(), ChangeKind::New)], "a new message only");
    r.commit(&paths(&["schematic.json"]), "First, both", true).unwrap();
    assert_eq!(git_in(d, &["rev-list", "--count", "HEAD"]).trim(), "1");
    assert!(changes(&r).is_empty());
    assert!(!r.head_pushed().unwrap());
}

#[test]
fn discards_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let r = repo(d);
    write(d, "board.json", "1");
    write(d, "schematic.json", "1");
    r.commit(&paths(&["board.json", "schematic.json"]), "First", false).unwrap();
    write(d, "board.json", "2");
    fs::remove_file(d.join("schematic.json")).unwrap();
    write(d, "images/new.svg", "<svg/>");
    git_in(d, &["add", "images/new.svg"]);
    r.discard(&r.status().unwrap().changes).unwrap();
    assert!(changes(&r).is_empty());
    assert_eq!((read(d, "board.json"), read(d, "schematic.json")), ("1".into(), "1".into()));
    assert!(!d.join("images/new.svg").exists());
}

#[test]
fn branches_are_made_and_checked_out() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let r = repo(d);
    write(d, "board.json", "1");
    r.commit(&paths(&["board.json"]), "First", false).unwrap();
    assert!(!r.valid_branch_name("no spaces"));
    assert!(r.create_branch("no spaces").is_err());
    r.create_branch("feature/zones").unwrap();
    write(d, "board.json", "2");
    r.commit(&paths(&["board.json"]), "Zones", false).unwrap();
    let branches = r.branches().unwrap();
    let names: Vec<(&str, bool)> = branches.iter().map(|b| (b.name.as_str(), b.current)).collect();
    assert_eq!(names, [("feature/zones", true), ("main", false)]);
    r.checkout(&branches[1]).unwrap();
    assert_eq!(read(d, "board.json"), "1");
    assert_eq!(r.status().unwrap().branch.as_deref(), Some("main"));
}

/// A bare "remote" with a clone of it.
struct Remote {
    _tmp: tempfile::TempDir,
    remote: std::path::PathBuf,
    a: Repo,
}

impl Remote {
    fn new() -> Remote {
        let tmp = tempfile::tempdir().unwrap();
        let remote = tmp.path().join("remote.git");
        git_in(tmp.path(), &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        let a = Self::clone_to(tmp.path(), &remote, "a");
        Remote { _tmp: tmp, remote, a }
    }

    fn clone_to(dir: &Path, remote: &Path, name: &str) -> Repo {
        git_in(dir, &["clone", "-q", remote.to_str().unwrap(), name]);
        git().open(&dir.join(name)).unwrap().unwrap()
    }

    fn clone(&self, name: &str) -> Repo {
        Self::clone_to(self._tmp.path(), &self.remote, name)
    }
}

#[test]
fn pushes_and_sets_the_upstream() {
    let rem = Remote::new();
    let (a, d) = (&rem.a, rem.a.root().to_path_buf());
    write(&d, "board.json", "1");
    a.commit(&paths(&["board.json"]), "First", false).unwrap();
    a.push().unwrap();
    let s = a.status().unwrap();
    assert_eq!((s.upstream.as_deref(), s.ahead), (Some("origin/main"), 0));
    assert!(a.head_pushed().unwrap());

    a.create_branch("feature").unwrap();
    write(&d, "board.json", "2");
    a.commit(&paths(&["board.json"]), "Feature", false).unwrap();
    a.push().unwrap();
    assert_eq!(a.status().unwrap().upstream.as_deref(), Some("origin/feature"));

    // Another clone checks out the remote branch: a local one tracking it.
    let b = rem.clone("b");
    let feature = b.branches().unwrap().into_iter().find(|x| x.name == "origin/feature").unwrap();
    b.checkout(&feature).unwrap();
    let s = b.status().unwrap();
    assert_eq!((s.branch.as_deref(), s.upstream.as_deref()), (Some("feature"), Some("origin/feature")));
    assert_eq!(read(b.root(), "board.json"), "2");
}

/// `a` and `b` share a first commit with board and schematic.
fn shared() -> (Remote, Repo) {
    let rem = Remote::new();
    let d = rem.a.root().to_path_buf();
    write(&d, "board.json", "board 0\n");
    write(&d, "schematic.json", "line 1\nline 2\nline 3\n");
    write(&d, "library.json", "lib 0\n");
    rem.a.commit(&paths(&["board.json", "schematic.json", "library.json"]), "First", false).unwrap();
    rem.a.push().unwrap();
    let b = rem.clone("b");
    (rem, b)
}

#[test]
fn update_fast_forwards() {
    let (rem, b) = shared();
    let a = &rem.a;
    assert_eq!(a.update(&a.plan_update().unwrap(), |_| Side::Mine).unwrap(), Updated::UpToDate);
    write(b.root(), "board.json", "board b\n");
    b.commit(&paths(&["board.json"]), "B", false).unwrap();
    b.push().unwrap();
    a.fetch().unwrap();
    let plan = a.plan_update().unwrap();
    assert_eq!((plan.ahead, plan.behind, plan.both_changed.len()), (0, 1, 0));
    assert_eq!(a.update(&plan, |_| Side::Mine).unwrap(), Updated::FastForward);
    assert_eq!(read(a.root(), "board.json"), "board b\n");
}

#[test]
fn update_merges_file_by_file() {
    let (rem, b) = shared();
    let a = &rem.a;
    // Both change the schematic (different lines: git would merge them, we don't), a the
    // board and b the library.
    write(b.root(), "schematic.json", "line 1 b\nline 2\nline 3\n");
    write(b.root(), "library.json", "lib b\n");
    b.commit(&paths(&["schematic.json", "library.json"]), "B", false).unwrap();
    b.push().unwrap();
    write(a.root(), "schematic.json", "line 1\nline 2\nline 3 a\n");
    write(a.root(), "board.json", "board a\n");
    a.commit(&paths(&["schematic.json", "board.json"]), "A", false).unwrap();

    a.fetch().unwrap();
    let plan = a.plan_update().unwrap();
    assert_eq!((plan.ahead, plan.behind), (1, 1));
    assert_eq!(plan.both_changed, ["schematic.json"]);
    assert_eq!(changes(a), [], "planning touches nothing");

    assert_eq!(a.update(&plan, |_| Side::Theirs).unwrap(), Updated::Merged);
    assert_eq!(read(a.root(), "schematic.json"), "line 1 b\nline 2\nline 3\n", "theirs, whole");
    assert_eq!(read(a.root(), "board.json"), "board a\n", "only a changed it");
    assert_eq!(read(a.root(), "library.json"), "lib b\n", "only b changed it");
    assert!(changes(a).is_empty() && !a.merging());
    let s = a.status().unwrap();
    assert_eq!((s.ahead, s.behind), (2, 0), "a's commit and the merge");
    a.push().unwrap();
}

#[test]
fn update_keeps_mine_through_a_real_conflict_and_a_deletion() {
    let (rem, b) = shared();
    let a = &rem.a;
    write(b.root(), "schematic.json", "line 1 b\nline 2\nline 3\n");
    fs::remove_file(b.root().join("board.json")).unwrap();
    b.commit(&paths(&["schematic.json", "board.json"]), "B", false).unwrap();
    b.push().unwrap();
    write(a.root(), "schematic.json", "line 1 a\nline 2\nline 3\n");
    write(a.root(), "board.json", "board a\n");
    a.commit(&paths(&["schematic.json", "board.json"]), "A", false).unwrap();

    a.fetch().unwrap();
    let plan = a.plan_update().unwrap();
    assert_eq!(plan.both_changed, ["board.json", "schematic.json"]);
    let choice = |p: &str| if p == "board.json" { Side::Theirs } else { Side::Mine };
    assert_eq!(a.update(&plan, choice).unwrap(), Updated::Merged);
    assert_eq!(read(a.root(), "schematic.json"), "line 1 a\nline 2\nline 3\n");
    assert!(!a.root().join("board.json").exists(), "theirs deleted it");
    assert!(changes(a).is_empty() && !a.merging());
}

#[test]
fn update_refuses_over_uncommitted_changes() {
    let (rem, b) = shared();
    let a = &rem.a;
    write(b.root(), "board.json", "board b\n");
    b.commit(&paths(&["board.json"]), "B", false).unwrap();
    b.push().unwrap();
    write(a.root(), "library.json", "lib a\n");
    a.commit(&paths(&["library.json"]), "A", false).unwrap();
    write(a.root(), "board.json", "unsaved a\n");

    a.fetch().unwrap();
    let plan = a.plan_update().unwrap();
    assert!(a.update(&plan, |_| Side::Mine).is_err());
    assert!(!a.merging(), "no merge left behind");
    assert_eq!(read(a.root(), "board.json"), "unsaved a\n");
}
