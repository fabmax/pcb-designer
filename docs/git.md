# Git

A project folder in a git repository can be committed, pushed and updated from the app:
the **Git** panel (⌘5) and the branch button in the Project panel's header. The app runs
the `git` program you have installed, so your own setup applies: SSH keys, credential
helpers, hooks, signing. Without git, the panel says so. (The browser version has no git.)

## The Git panel

The panel lists what changed, by what it is rather than by file:

| Item | Files |
| --- | --- |
| Schematic, PCB, Project Library | `schematic.json`, `board.json`, `library.json` |
| Project settings | `project.pcbproj` |
| Images | `images/` |
| Gerber, Assembly, Outputs | `output/gerber/`, `output/assembly/`, the rest of `output/` (the schematic PDF) |
| a library | its `.pcblib` file |
| any other file | by its path |

Each item says how: **new**, **modified** or **deleted**, and **unsaved** when the open
project or library has edits not saved yet. Hover over an item for its files.

A library can be in another repository than the project (or in none): the panel then
shows a group per repository, each with its branch. **↑2 ↓1** next to a branch counts the
commits to push and those to update from its remote branch.

- **Commit:** tick what to commit, type a message, and click **Commit** (⌘Enter in the
  message). What's ticked and unsaved is saved first, so the commit has what you see.
  Items of several repositories make a commit in each, with the same message. Unticked
  items stay as they are.
- **Commit and Push** pushes right after.
- **Amend the last commit** replaces the last commit: the message box gets its message to
  edit, and the ticked items go in too (nothing ticked: a new message only). If the last
  commit was pushed already, the panel warns: pushing the amended one needs a forced
  push, which the app doesn't do.
- **Discard changes…** (right-click an item) puts its files back to the last commit and
  reads them again. Unsaved edits of the project or library go too. This can't be undone.

The header's buttons: **Update project** (↙), **Push** (↗) and **Refresh**. A project that
isn't in a repository yet gets **Create repository** (`git init` in the project folder).

The panel looks at the files again when you come back to the app, after saving, and after
each git action; Refresh does it now.

## Branches

The branch button in the Project panel's header (the name shows when the panel is wide
enough) opens a menu: **Update Project**, **Commit…**, **Push**, **New Branch…**, and the
local and remote branches. Type to search them. Click a branch to check it out; a remote
branch checks out a local branch of its name that tracks it. Before a checkout with
unsaved edits, the app asks to save them (Don't Save discards them). The project's files
are read again after the checkout, and the undo history starts over.

## Update

**Update project** (⌘T) fetches, then brings in the remote branch's commits:

- Only the remote branch has new commits: they come in (a fast-forward).
- Both sides have: a merge commit. A file changed on one side only takes that side.
  For files both sides changed, a dialog asks for each: **Keep mine** or **Take theirs**
  (or all one way). The file takes that side whole; the other side's changes to it are
  lost. Cancel changes nothing.

Files are never merged line by line: a design file mixed from two versions could load,
yet not fit together (a track whose net is gone). Uncommitted changes git would overwrite
stop the update with git's message: commit or discard them first.

| Shortcut | |
| --- | --- |
| ⌘5 | Show or hide the Git panel |
| ⌘K | Commit: the Git panel, with the keyboard in the message |
| ⇧⌘K | Push |
| ⌘T | Update project |

A push or fetch that needs a password you haven't stored fails with git's message (the
app doesn't ask for passwords): use an SSH key or a credential helper.
