# Git (`vcs`, `session::git`, `app::git_ui`)

Basic git, IntelliJ style: a panel of changes with commit and push, a branch menu, an
update that merges file by file. Desktop only.

## Layers

- **`vcs`**: git through its command line (`std::process`), so the user's SSH agent,
  credential helpers, hooks and signing apply; libgit2 and gitoxide would need our own
  credential handling (gitoxide can't push reliably). Every call blocks. Runs with
  `GIT_TERMINAL_PROMPT=0` (a push needing a password fails with git's message instead of
  hanging), `GIT_LITERAL_PATHSPECS=1` (paths are paths, never globs), `core.quotepath=off`,
  `-z` output; `CREATE_NO_WINDOW` on Windows. Paths in and out are repository-relative
  with `/`; `Repo::relative` matches through symbolic links (macOS `/var` →
  `/private/var`). Tests run real repositories with `GIT_CONFIG_GLOBAL` pointed at the
  null device (`Git::with_env`).
- **`session::git`**: which repositories the project folder and the library files are in
  (`scan`), and their changes as items (`What`: a project `Part` by file, a library by
  path, else a file). `unsaved_parts` serializes the project (`model::io::project_texts`,
  what `save_project` writes) and compares with the files: which parts saving would
  change. That's how unsaved edits show per item without saving.
  `tree` lays the items out for the panel (an item with files, `Part::has_files`, as a group
  of them; other files in folders), `picks` turns the ticks (`Pick`: an item, or a file by
  path) into what a commit takes: an item whose files are all ticked goes whole (so files
  saving adds go too), else its ticked files one by one. `init` writes a `GITIGNORE` for
  the files operating systems leave (`.DS_Store`) unless there is a `.gitignore`.
- **`app::git_ui`** (`GitState`, one per project in `ProjectState`): the scan and
  operation jobs (`background::spawn`), the message, ticks, the conflict dialog; returns
  `GitAct`s. **`app/git.rs`** (a child module of `app`, so it reaches `WindowCtx`'s
  private state): carries them out. The lead window drives the jobs (`git_frame`); other
  windows forward acts to it (`for_lead`).

## Decisions and gotchas

- **Scans:** keyed by (project path, modified, libraries' paths and modified, and while the
  Git panel shows: the revision); a changed key scans after 400 ms of quiet. Also on
  window focus (changes made in a terminal), after each operation, and on Refresh. No file
  watcher. The project is cloned for `unsaved_parts` only while the panel shows.
- **Commit saves first** (decided with the user): the ticked unsaved items' documents
  are saved (the whole project, if any project item is ticked), then the job scans again
  and commits the ticked items' paths, one commit per repository. `Repo::commit` uses
  `git add -A -- paths` then `git commit -- paths` (only those, whatever else is staged).
  Amend works on one repository (the ticked items', else the project's); with nothing
  ticked it's `--only` (a new message). A pushed last commit only gets a warning: no
  forced push.
- **Reload:** checkout, update and discard change the files under the open documents.
  `DocCore::reload` / `LibraryDoc::reload` read them again and `take_over` the fresh core:
  the history goes (an undoable reload would put the document out of step with its files),
  the revision keeps rising and the instance changes, so every window's `ViewSet` redraws
  and `follow_project` drops stale selections and closed sheets' tabs. A file that doesn't
  load leaves the document as it was. Unsaved edits are asked about first (Save / Don't
  Save, `git_unsaved_then`).
- **Update** (`plan_update`, then `update`): fetch; behind only → `merge --ff-only`;
  diverged → `merge --no-ff --no-commit`, then each file both sides changed since the
  merge base takes the chosen side whole (`checkout HEAD|MERGE_HEAD -- f`, or `rm` when
  that side deleted it), then commit; any failure aborts the merge. Files are never merged
  line by line: valid JSON from two versions can still not fit together. When files
  changed on both sides, the plan comes back first and the dialog (`conflict_ui`) asks,
  before the work tree is touched. Merge, not rebase (decided with the user).
- **Ticks** are kept as the unticked picks per repository root: what's new is ticked.
  A group's box ticks its leaves; some ticked shows as indeterminate. The panel's title
  row has the project repository's branch; repository headers only show with several.
- **Branch button:** laid out right to left after the Project header's buttons, in what's
  left: the default left width (300 points) fits a short name; narrower, the name is
  shortened, then only the icon shows (the name in the tooltip).
- The browser build has no git: `Panel::Git` isn't available there, `session::git` and
  `vcs` aren't compiled for wasm.

## Later

- Rebase as an update strategy.
- Merging objects instead of files: objects have UUIDs and `Store`s keep a stable order,
  so a three-way merge per object is mostly mechanical; the hard parts are the dialog for
  real conflicts and the checks afterwards (dangling references, names, the board's sync).
  Then the file-level choice only for real conflicts.
- Smart checkout (stash, checkout, unstash), a history view, branch rename and delete,
  tags, forced push for an amended pushed commit, a credentials dialog.
- Branch menus for libraries in repositories of their own.
- MCP tools (`git_status`, `commit`).
- Watching files for changes made outside.
