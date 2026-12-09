# Windows of a project

A project can have several windows and the process several projects. This file is how
they share state and work; what one window shows is in [app.md](app.md).

## Structure

- `PcbApp { shared: Arc<Mutex<Shared { app: AppState, projects: Vec<ProjectState> }>>,
  win: WindowState, project: u64, more: Vec<Arc<Mutex<OtherWindow { win, project, closed
  }>>> }`: what the process has once (settings, keymap, agent server, KiCad and LCSC
  services, native menu, dev script), the open projects (session, outputs, recovery
  slot, remembered tool settings; `ProjectState::id`), and all windows: `win` is the
  first (the root viewport), `more` the others, each with its project's id. A new field
  goes where "would two windows of one project disagree about it?" and "would two
  projects?" say.
- Each other window is a **deferred** viewport: egui calls its callback when that window
  needs a frame, not with the first's. The callbacks must be `Send + Sync + 'static`, so
  they hold `Arc`s and lock: `Shared`, then their `OtherWindow`. eframe runs every
  viewport on the main thread, one at a time, so nothing waits; the lock only satisfies
  the types (`lock` ignores poisoning). Hence everything in `AppState`, `ProjectState`
  and `WindowState` is `Send`: stored callbacks (`Then`, `OnAsk`, the `impl FnOnce`s
  that become them) are `+ Send`, the file dialog's future is (desktop), and the macOS
  menu (muda's `Rc`s) sits in `main_thread::MainThread`, which checks the thread on
  every access. The browser has one window and isn't `Send`: `show_more_windows` is a
  no-op there.
- The first window's frame (`PcbApp::ui`) declares the others every time
  (`show_more_windows`, `window_builder`): egui drops a deferred viewport its parent
  didn't declare in its last frame, and keeps it while the parent idles. It also takes
  `AppState::new_windows` and drops the closed (`follow_windows`: an `OtherWindow` marks
  itself `closed` and wakes the first), and keeps `ProjectState::windows` (every window
  of the project, to wake them). Release the lock before declaring: where viewports are
  embedded the callback runs inside `show_viewport_deferred`.
- Nearly everything the app does is a method of `WindowCtx {app, proj, win}`: the three
  borrowed for one window's turn (`PcbApp::with_ctx` for the first, and for eframe's
  hooks; the callback of each other window). So the same code runs in any window.
  Callbacks kept for later (`Then`, `OnAsk`) take `&mut WindowCtx<'_>`: write them as
  closures (`|a| a.export_gerber()`); a method path (`Self::export_gerber`) is tied to
  one lifetime and doesn't fit.
- The frame is phases (`WindowCtx::ui`): `begin_frame`, `draw`, `answer_agents`,
  `follow_project`, `run_simulations`, `dialogs`, `wake_on_change`. A project's main
  window **leads** (`WindowCtx::lead`): it alone does what the project needs (agents'
  calls, simulation runs, outputs, recovery copies, its dialogs), and the first window
  what the process needs (see the two roles below). The others run `second_ui`:
  `begin_frame`, `draw`, `follow_project` (their views, selection, highlights),
  `dialogs` and `wake_on_change`, plus `answer_agents` and `run_simulations` when they
  lead another project. Connectivity is not the lead's:
  whichever window draws brings it up to date, waiting while any window is busy
  (`ProjectState::busy`, a set of windows), so the window whose drag ends catches up
  even when the lead idles.
- Two roles: the **lead** of a project (`WindowCtx::lead`, `ProjectState::lead`: its
  agents' calls, simulations, LCSC imports, recovery offers, unsaved-changes questions)
  and the process's **first** window (`WindowCtx::first`, the root viewport: KiCad
  catalog results, startup recovery offers, reopening, the dev script). The first is
  always its project's lead. The settings window is in neither: it shows in the window
  it was opened from (`AppState::settings_in`, set by `show_settings`, the only way to
  open it; `dialog_window` picks).
  What it changes reaches every project: the style and settings epochs repaint all
  windows (`repaint_all_windows`; `wake_on_change` only wakes the project's own), and
  each project's `SimRunner` finds ngspice again when the settings it was found with
  differ. Ask which of the two a once-per-frame piece of work is before gating it.
- **The process's stays the process's:** the display unit (`units::UNIT`),
  `kicad_import::LCSC_ON`, the colour settings (`theme::set_styles`). Don't give
  these a meaning per window or per project.

## Waking and following

- Windows draw only when they need to, so they wake each other: `wake_on_change`
  hashes what the windows show of the shared state (`WindowCtx::marks`: the core's
  revision, log and derived generations, path and modified flag, the libraries'
  revisions, the passed-on selection, a simulation run and its progress, outputs
  outdated, the KiCad catalog generation, the style and settings epochs, the unit) and
  repaints the project's other windows when it moved. Something the windows show that
  isn't in `marks` shows late in the others: add it there. Work for the lead wakes it
  (`for_lead`), a new window wakes the first, native menu picks wake the window with the
  keyboard, a file dialog's answer wakes the window that asked (`file_dialog::Repaint`).
  Background work that calls `request_repaint` from another thread wakes the first
  only (agents, KiCad catalog); what it changes reaches the others through `marks`. A
  window that is covered or minimised gets no frames from eframe; the first's `ui` still
  runs while any of the project's windows shows.
- Between windows: edits need nothing (every window's `ViewSet` follows the core). The
  selection is passed on: `sync_selection` publishes a selection made in a window as
  `ProjectState::selected` (`Selected {seq, window, from, selection}`), and every other
  window shows it (`show_selection`, the same cross-probe as inside a window; its own
  `from` view takes the selection itself). Colours: a settings change bumps
  `AppState::style_epoch`, a window behind redraws (`follow_style`). Busy: each window
  reports itself in `ProjectState::busy` (by viewport id).
- Keys: each viewport gets its own input, and `raw_input_hook` sees every window's
  (`raw.viewport_id`): the dev script goes into the first's, the pointer filter is per
  window (`AppState::pointer_filters`). The native menu (macOS) is the process's: it
  shows the menus of the window with the keyboard (`AppState::focused`), its commands go
  to that window (`menu_cmds`), and its key equivalents go into that window's input
  when the hook is for it, else are queued for it (`menu_keys`, put into its input in
  `begin_frame`) and it is woken.
- Ids: `crate::ids::unique` instead of `egui::Id::unique` (the window drawn is mixed
  in; `ids::set_window` at the start of each window's frame). Ids from a `Ui` need
  nothing: every viewport's root `Ui` has its own id, and panels hang off it.
- The canvases: `CanvasResources` (one renderer, a GPU scene per canvas id) are in
  egui-wgpu's callback resources, which all viewports share. A scene uploads only its
  changes, so a canvas has to have had all of it first: a moved tab's `Pane` takes its
  canvas along and the window it left makes a new one for the same scene. A canvas
  remembers which scene its GPU copy is of (`Canvas::fed`, `Scene::take_upload_for`)
  and gets the whole scene when that changes.
- **What a window costs:** `PCB_DESIGNER_FRAME_STATS=1` prints each window's frame
  times when a `--screenshot` run ends. `--release --stress 10000 --no-vsync`,
  dragging a symbol in the first window with the board in a second (`window board`),
  on the machine this was built on: frames 8.3 ms apart (p50) with one window; with
  two, 25 ms with immediate viewports (the second's paint and present ran inside the
  first's frame) and 8.7 ms with deferred ones (the board window drew 57 times, when
  the drag moved something, instead of 278). For comparison, `edit_bench` with one
  window: dragging one symbol 0.63 ms a frame (p50), one footprint with connectivity
  3.1 ms, rotating all 10k about 275 ms.

## Work for the project

- What is about the project as a whole is the lead's to carry out, because the
  workspace and the close flow are there: another window queues it with `for_lead`
  (closures in `ProjectState::window_cmds`, run in that window's `begin_frame`;
  `run_action` for New, Open, Save of the project, the exports; `run_menu_cmd` for
  recent, examples, KiCad project import and export). `replace_document` closes the
  other windows (`close_windows`). `follow_windows` sends commands for a window that
  closed to the lead.
- What the user sees of that work shows where they are: `dialog_window` is the
  project's window with the keyboard (`AppState::focused`), else the lead.
  - The project's question (`ProjectState::ask`: save, confirm, where to open) and the
    import report show in `dialogs_in`, picked by `place_dialogs` when the first of
    them opens and kept while one is open (the lead's if that window closes). An
    answer runs in the window that asked (`Ask::from`, `answer_ask`, through
    `for_window`), so the callbacks keep running in the lead. `ask_close` pins the
    question to the window closing (its close button may be clicked without focusing
    it). A window's own prompts (a bus's name, the sheet picker) stay in it.
  - `set_status` writes into `dialog_window`'s status bar (`for_window` when that is
    another window).
  - The window showing a dialog comes to the front when it isn't focused
    (`WindowState::dialog_shown`: only when one newly opens).
- Actions (`WindowCtx::run_action`): `Action::scope` sorts every action once
  (`Panel`, `Global`, `Clipboard`, `Editor`); it is the one exhaustive match, so the
  handlers name only what they do. An `Editor` action goes to the editor with the
  keyboard (`focused_editor`: `Editor::View`, `Item`, `Gerber`, `Plot`; a closed tab's
  focus falls back to the view worked on), which says whether it took it; what it
  leaves is the project's (`project_action`: undo, redo, save, and the selection
  commands that say why they don't apply). A library's tab takes everything (other
  editors' keys do nothing there) and saves its own library.

## Tabs between windows

- Tabs move with `move_tab(tab, to)` (`Action::MoveTabToWindow`, no default key; View
  menu and the tab's context menu through `Deferred::MoveTab`). `take_tab` removes it
  as a `MovedTab` with what is the tab's but kept per window (a view's `Pane`: camera,
  grid, selection; an item tab's `ItemTab`; the `GerberPane`; a simulation's plot views),
  `put_tab` adds it next to the tab worked on. To a new window (`to: None`): a
  `new_window_state` with an empty tree, the source's tool settings and a
  `Dock::reduced` (only Properties, plus Parts for a view or Simulation for a
  simulation), handed to `PcbApp` by `AppState::new_windows`; its `ViewSet` is its own
  (undrawn). To an existing window: queued in `AppState::moved_tabs` with the target's
  viewport id and that window woken; it takes it in `begin_frame`, and
  `follow_windows` sends entries whose window closed to the first. A window other than
  the first closes once it has no tabs (`second_ui`: a tab closed or moved
  away); the first window keeps its last tab.
- Tear-off (`tab_drag.rs`): the window a drag started in keeps the pointer while the
  button is down (AppKit, `SetCapture`, X11's grab), with positions outside its rect.
  `draw` notes a dragged tab past `tab_drag::outside` (24 pt margin) before the tree's
  `ui`; `TreeBehavior::tearing_off` hides egui_tiles' drop preview (`paint_drag_preview`)
  and adds "→ new window" to the dragged label (`drag_ui`, held at the window's edge).
  Every window records where it is on the screen and when it last got the keyboard
  (`ProjectState::placed`, in `begin_frame`); `tab_drag::window_at` finds the project's
  window under the pointer (the one used last where they overlap; another app's window
  on top isn't known). The source publishes `ProjectState::tab_drag` and wakes that
  window, which draws the tab group under the pointer outlined and the tab's name
  (`tab_drop_ui`, after the tree; falls back to the group of its tab worked on).
  On release egui_tiles has already put the tab back at the nearest place (its drop
  ignores whether the pointer is inside), then `Deferred::TearOff` → `tear_off`:
  `Drop::Window` goes through `move_tab` with `MovedTab::dropped_at`, which `put_tab`
  turns into the group there (`tab_group_at`); `Drop::NewWindow` opens a window whose
  top left is the drop minus `GRAB`, from the window's `inner_rect` (`None` on Wayland:
  the system places it, and no other window can be found).
- Windows are numbered (`WindowState::number`, 1 for the first; `ProjectState::windows`
  lists the open ones with numbers, rebuilt by `follow_windows`): the title gets
  " — Window N" (`window_name`), the tab menu's "Move to window" lists the others.
- The workspace file keeps the other windows in `Workspace::more`, each a `Workspace`
  of its own (tabs, cameras, panels, frame; no `tools`). `PcbApp::ui` brings
  `ProjectState::other_windows` up to date every frame, since the lead writes the file
  and can't reach the other windows; `restore_workspace` opens them again
  (`restore_window` on a `WindowCtx` of the new window, `WindowState::opens_at` for its
  frame; not in scripted runs). A window whose tabs are all gone isn't opened. Only the
  lead writes the file: `save_workspace` in another window asks it (`for_lead`), else
  that window's frame and panels would become the lead's and the others be lost.

## Several projects

- Projects are `ProjectState`s in `Shared::projects`, one window each at least; the
  process ends with the last. `open_in_new_window(open)` makes a project with its lead
  window (`AppState::new_projects`, `new_windows`) and runs `open` on it (New window,
  Open in a new window, examples, a recovery copy for another project, reopening).
  `follow_windows` (in the first's `ui`) adds them, drops windows that closed, a
  project whose lead closed, and `close_windows` (replaced project: all but the lead;
  handled before the new windows go in, else a project opened into a new window loses
  it), and rebuilds `AppState::open_projects` (id, name, folder, lead), which
  `window_of_project` (no project opens twice), `quit` and agents read. Ids: windows
  from `AppState::window_count`, projects from `project_count`.
- eframe ends the app when the root viewport closes, so the first window can't close
  while others are open. **Swap**: its project closes (`handle_close` cancels the close,
  runs `on_exit`, sets `swap_root`), then `PcbApp::swap_root` swaps the root's
  `WindowState` with another project's lead and closes that viewport: the root takes
  its tabs and frame (`InnerSize` before `OuterPosition`: macOS keeps the bottom left
  corner when resizing, and the move would land wrong on a screen of another scale),
  `id` becomes ROOT, the title is cleared so `update_title` sends it. It flickers
  briefly. The alternative, a hidden root that never shows (spiked, not taken): eframe
  throttles hidden windows (a 100 ms interval, 10 ms sleeps when invisible), which
  stalls every child's frames, and the first window's duties need another home.
- Quit (`quit`, every Quit command, any window): `quitting`, Close to every other lead;
  each asks about its unsaved changes in its window and closes; the first refuses
  (`handle_close`) until it is alone, then `PcbApp::ui` closes it. A Cancel clears
  `quitting`. `quit_projects` snapshots the saved projects at Quit; the last project's
  `on_exit` writes `Settings::last_project` (itself) and `reopen` (the others), so
  closing windows one by one reopens only the last; `on_exit` of a project that isn't
  the last open writes neither. At start (`Startup::Last`, not scripted) the first
  window opens `reopen` in new windows (`AppState::reopen`, `begin_frame`).
- Placement: a project's window opens at its workspace's frame, else `cascade`d
  `CASCADE` down and right of the window it was opened from, past the windows there
  (`AppState::window_pos`, from `track_window`, plus the windows made this frame).
- Recovery copies (`AppState::recover`, `Option<project id>`): startup offers (`None`)
  show in the first window and restore into it when it's blank, else into a new window;
  an offer for a project shows in its lead. Offers for a project that closed go.
- Agents: see [session.md](session.md), "Several projects in the app".

## Testing

- Checked so far: the first window by `--script`; a second window's drawing, the
  selection passed between windows and windows restored from the workspace file by
  capturing them; by hand on macOS: a second window, tear-off and drops onto another
  window, the first coming to the front for its dialogs, several projects (New
  window, Open in a new window, the swap also across screens of different scale,
  closing one, Quit with unsaved changes, reopening at start, recovery offers),
  agents' calls by project. Not checked: Windows and Linux (the Windows branch of
  `main_menu` for a window without our title bar has never been compiled; the swap),
  and writing the windows into the workspace file on a real quit.

## Later

Things decided to do later. Remove an entry when it's done; add what a change defers.

- On Windows the other windows keep the system's title bar with the egui menu bar
  under it (macOS has our strip in every window). `win_title_bar.rs` needs the
  window's `HWND` (only the first has an `eframe::Frame`; `GetActiveWindow` while the
  viewport is focused would find it, as macOS's strip finds its `NSWindow`) and keeps
  the strip's layout and button state in one global the subclass reads: it would
  become a map by `HWND`. Can't be built on macOS (`ring` wants the Windows SDK
  headers); do it on Windows. The swap moves another project's window into the root,
  so there it gains our title bar.
- A window for a moved tab opens at a fixed size (`SECOND_WINDOW`) when it has no
  frame of its own (Move tab to new window; a tear-off is placed at the drop).
- A tab dropped onto another window goes into a tab group, not a split; the target
  isn't raised while hovered.
- Recovery offers for a project show in its main window and startup ones in the
  first, not where the user is. Native file dialogs aren't attached to a window.
- Agents see the selection and cameras of their project's main window (`AppHost`),
  not of the window used last. The Agent activity panel doesn't say which project a
  call was for.
- Closing a window other than a project's main one closes its tabs instead of
  handing them back to the main window.
- `--script`, `--screenshot` and `--select` drive the first window only (the
  script's `window board` moves a tab out; there's no step for New window or a second
  project), so what happens inside another window is checked by hand (capture one
  with `screencapture -l ID`; the ids come from `CGWindowListCopyWindowInfo`; System
  Events' `keystroke`, its windows' close buttons and posted `CGEvent` clicks reach a
  raised window; a capture of a covered window is its last frame).
- An edit made in one window redraws all the project's windows (each in its own
  frame). Throttling the others while a drag goes on (`request_repaint_after`) would
  save more, at the cost of a less live view there.
- One route preview per core: a second window starting to route drops the first's.
- One process: a crash takes every open project down (separate processes isolated
  them); recovery copies are per project.
