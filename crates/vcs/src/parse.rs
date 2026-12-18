//! Git's machine-readable output.

use crate::{Error, Result};

/// A repository's state: its branch and changed files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// `None`: no branch checked out (detached).
    pub branch: Option<String>,
    /// The branch it tracks (`origin/main`).
    pub upstream: Option<String>,
    /// Commits not pushed to the upstream branch.
    pub ahead: usize,
    /// Commits of the upstream branch not here.
    pub behind: usize,
    pub changes: Vec<Change>,
}

/// A changed file, staged or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
    /// A renamed file's old path.
    pub from: Option<String>,
}

impl Change {
    /// The paths a commit of this change takes (a rename's both).
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.path.as_str()).chain(self.from.as_deref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Not in the last commit (untracked or added).
    New,
    Modified,
    Deleted,
    Renamed,
    /// A merge left it unresolved.
    Conflicted,
}

/// A local or remote branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// `main`, or with the remote `origin/main`.
    pub name: String,
    pub remote: bool,
    /// Checked out.
    pub current: bool,
    /// A local branch's upstream (`origin/main`).
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    /// The upstream branch is gone from the remote.
    pub gone: bool,
}

impl Branch {
    /// The local branch's name: a remote one's without the remote.
    pub fn local_name(&self) -> &str {
        if self.remote { self.name.split_once('/').map_or(self.name.as_str(), |(_, b)| b) } else { &self.name }
    }
}

/// `git status --porcelain=v2 -z --branch`.
pub fn status(out: &str) -> Result<Status> {
    let mut s = Status::default();
    let mut records = out.split('\0').filter(|r| !r.is_empty());
    while let Some(r) = records.next() {
        let bad = || Error::Parse(r.to_string());
        if let Some(header) = r.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.head" if value != "(detached)" => s.branch = Some(value.to_string()),
                "branch.upstream" => s.upstream = Some(value.to_string()),
                "branch.ab" => {
                    let mut n = value.split(' ').map(|v| v.trim_start_matches(['+', '-']).parse::<usize>());
                    s.ahead = n.next().and_then(|n| n.ok()).ok_or_else(bad)?;
                    s.behind = n.next().and_then(|n| n.ok()).ok_or_else(bad)?;
                }
                _ => {}
            }
            continue;
        }
        let (kind, rest) = r.split_once(' ').ok_or_else(bad)?;
        let change = match kind {
            "?" => Change { path: rest.to_string(), kind: ChangeKind::New, from: None },
            "1" => {
                let f: Vec<&str> = rest.splitn(8, ' ').collect();
                let path = f.get(7).ok_or_else(bad)?;
                Change { path: path.to_string(), kind: kind_of(f[0]), from: None }
            }
            "2" => {
                let f: Vec<&str> = rest.splitn(9, ' ').collect();
                let path = f.get(8).ok_or_else(bad)?;
                let from = records.next().ok_or_else(bad)?;
                Change { path: path.to_string(), kind: ChangeKind::Renamed, from: Some(from.to_string()) }
            }
            "u" => {
                let f: Vec<&str> = rest.splitn(10, ' ').collect();
                let path = f.get(9).ok_or_else(bad)?;
                Change { path: path.to_string(), kind: ChangeKind::Conflicted, from: None }
            }
            "!" => continue,
            _ => return Err(bad()),
        };
        s.changes.push(change);
    }
    Ok(s)
}

/// A tracked file's kind from its `XY` (index, work tree).
fn kind_of(xy: &str) -> ChangeKind {
    if xy.contains('D') {
        ChangeKind::Deleted
    } else if xy.starts_with('A') {
        ChangeKind::New
    } else {
        ChangeKind::Modified
    }
}

/// `git for-each-ref` with refname, HEAD, upstream:short, upstream:track,nobracket and
/// symref, separated by NUL.
pub fn branches(out: &str) -> Result<Vec<Branch>> {
    let mut list = Vec::new();
    for line in out.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\0').collect();
        let [refname, head, upstream, track, symref] = f[..] else {
            return Err(Error::Parse(line.to_string()));
        };
        if !symref.is_empty() {
            continue;
        }
        let (name, remote) = if let Some(n) = refname.strip_prefix("refs/heads/") {
            (n, false)
        } else if let Some(n) = refname.strip_prefix("refs/remotes/") {
            (n, true)
        } else {
            continue;
        };
        let mut b = Branch {
            name: name.to_string(),
            remote,
            current: head == "*",
            upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
            ahead: 0,
            behind: 0,
            gone: track == "gone",
        };
        for part in track.split(", ") {
            if let Some(n) = part.strip_prefix("ahead ") {
                b.ahead = n.parse().unwrap_or(0);
            } else if let Some(n) = part.strip_prefix("behind ") {
                b.behind = n.parse().unwrap_or(0);
            }
        }
        list.push(b);
    }
    list.sort_by_key(|b| b.remote);
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reads_branch_and_changes() {
        let out = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
                   1 .M N... 100644 100644 100644 a a board.json\0\
                   1 D. N... 100644 000000 000000 a a old file.json\0\
                   1 A. N... 000000 100644 100644 a a images/logo.svg\0\
                   2 R. N... 100644 100644 100644 a a R100 new.pcblib\0old.pcblib\0\
                   u UU N... 100644 100644 100644 100644 a b c schematic.json\0\
                   ? notes.txt\0";
        let s = status(out).unwrap();
        assert_eq!((s.branch.as_deref(), s.upstream.as_deref()), (Some("main"), Some("origin/main")));
        assert_eq!((s.ahead, s.behind), (2, 1));
        let kinds: Vec<(&str, ChangeKind)> = s.changes.iter().map(|c| (c.path.as_str(), c.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("board.json", ChangeKind::Modified),
                ("old file.json", ChangeKind::Deleted),
                ("images/logo.svg", ChangeKind::New),
                ("new.pcblib", ChangeKind::Renamed),
                ("schematic.json", ChangeKind::Conflicted),
                ("notes.txt", ChangeKind::New),
            ]
        );
        assert_eq!(s.changes[3].paths().collect::<Vec<_>>(), ["new.pcblib", "old.pcblib"]);
    }

    #[test]
    fn a_detached_head_has_no_branch() {
        let s = status("# branch.oid abc\0# branch.head (detached)\0").unwrap();
        assert_eq!(s.branch, None);
    }

    #[test]
    fn branches_read_upstream_and_tracking() {
        let out = "refs/remotes/origin/HEAD\0\0\0\0refs/remotes/origin/main\n\
                   refs/remotes/origin/main\0 \0\0\0\n\
                   refs/heads/main\0*\0origin/main\0ahead 1, behind 2\0\n\
                   refs/heads/old\0 \0origin/old\0gone\0\n";
        let b = branches(out).unwrap();
        let names: Vec<&str> = b.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["main", "old", "origin/main"], "local first, no origin/HEAD");
        assert!(b[0].current && (b[0].ahead, b[0].behind) == (1, 2));
        assert!(b[1].gone);
        assert_eq!(b[2].local_name(), "main");
    }
}
