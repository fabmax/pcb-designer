# Session and MCP

## Session (`session`)

What one open project is, without a GUI: a crate on `view`, `sim`, `kicad` and `easyeda`,
below `mcp` and `app`. The shells (the app, the MCP host without a window) drive the same
code, and it is tested without a window. The windows of a project share one session,
several projects are several sessions: nothing in here may be per window (cameras,
selections, tabs, panel state) or reach for egui.

- `Session`: `project` (the project's `LibraryDoc`: its `DocCore`, edited as the Project
  Library; `doc()` / `doc_mut()`; no views, those are a window's) and `libraries` (`Libraries` of `Lib {key, doc}`: the
  built-in library first, the project's library files and unsaved ones, `missing`,
  `sync` after `view::project_libs`). A library's key stays while it is loaded; shells
  keep their own state by it. `mcp::HeadlessHost` holds a `session` and the app does
  (`ProjectState::session`); `mcp::library::respond` works on a `Workspace {session,
  offscreen}`, the same code for both.
- `Session::import_into` puts imported symbols, footprints and parts into a loaded
  library (by key, else a new unsaved one with a free name): the app's import windows
  and the headless host's KiCad and LCSC imports use it. `imports::lcsc_fetch` fetches
  and converts LCSC parts.
- Two sources of parts are the process's, not a project's (one each, shared by windows
  and agents; GUI-free, in this crate):
  - `KicadLibraries`: the folders searched (the settings', the command line's, then the
    downloaded release or an installed KiCad), their `Catalog` (`catalog()` scans now,
    `try_catalog()` in the background and says `None` meanwhile), the download of
    releases and the check for newer ones (`start_download`, `poll` hands the result
    out, `remote`). `generation` goes up when the catalog is forgotten (folders changed,
    a download ended): what was made from it drops its caches (`KicadUi::follow`).
    Background work calls the shell's `Wake` (the app repaints). The app's import
    window is `kicad_import::KicadImport` (query, picks, previews) and `KicadUi {libs,
    win}` pairs it with the libraries for what shows them; the headless host has a
    `KicadLibraries` too (`download_now` waits). `mcp::host::kicad_search` answers
    agents for both.
  - `lcsc::Lcsc` (desktop only): searches, fetches and conversions as background jobs.
    The app holds an `Arc` of it (a new one when the settings move its cache), the
    import window's LCSC page another.
  `app::Agent` keeps the agents' `Responder`s waiting for a download
  (`kicad_downloaded`) and their LCSC imports being fetched (`lcsc_fetched`), and the
  app inserts and answers when they are done.
- `session::background` is the job helper (a thread; in the browser run at once).
- A view's selection is its `view::Interaction` (also the grid and a drag going on;
  `Interaction::for_view` has an editor's usual grid). It is a window's: the app keeps
  one in each `Pane` beside the canvas, the headless host in `session::Interactions`.
  `mcp::Host::interaction(view)` hands out the document with it, and `selection` /
  `set_selection` are the same code for both hosts (ids that don't exist are left out,
  the view highlights the rest).
- `mcp::Host` is what a shell adds to the session: `session()` and `workspace()` (the
  session with the host's offscreen renderer) are required, and the document, the
  libraries, their sync and the library tools are answered from them for every host.
  The rest is the shell's: a selection, a camera, a window, runs and imports that
  answer later. Library requests are answered at once in the app too (they change the
  session, not tabs: the app's `sync_libraries` after `Agent::process` brings its tab
  lists in line).
- The app's side of a library is `library::LibTabs` (a window's item tabs of it, by
  key, in `WindowState::lib_tabs`; `project_tabs` for the Project Library, key
  `PROJECT_LIB`). `LibraryEditor<'a>` and `LibraryRef<'a>` pair a session library with
  its tabs for the length of a borrow (`library::editors` / `refs`, `WindowCtx::lib` /
  `lib_ref` / `all_libs` …); they deref to the tabs. Gotchas: `editors` first brings the tab lists in line with the loaded
  libraries (`reconcile_tabs` after anything loads or unloads one: `refs` skips a
  library without a list); a pair borrows all of `self` through the helper methods, so
  next to another field in use, pair the fields
  (`library::refs(&self.proj.session.libraries, &self.win.lib_tabs)`) or use the session's libraries directly when only the documents
  matter. Methods that hand out something living as long as the borrow take the pair by
  value (`LibraryRef::tabs`, `LibraryEditor::into_editor`).
- `Session::sim` is the `SimRunner`: the simulation runs. ngspice as found (once per
  settings), the `sim::Session` (the run going on, results), Run all's queue and how the
  batch went, failed attempts, which results are out of date (`check_stale`, at most
  once a second) and the tuned values runs use (`Tuner`, a dragged control;
  `overrides`). Replacing the project clears it. The app's `SimPanel` (per window) is
  the panel's widget state only (the analysis shown, plots' views, filters, the overlay cache);
  `sim_ui::SimUi {runner, state}` pairs it with the session's runner for the length of
  a borrow (`SimUi::of(&mut self.proj.session.sim, &mut self.win.sim)`), and the methods that
  show or drive runs are its (`ui`, `poll`, `overlay`, `tune_run` …; `plot_ui` and
  `tune_ui` take it). What needs no runner stays on `SimPanel` (`current`,
  `toggle_probe`, the forms). An agent's run (`mcp::simulation`) starts on the
  runner's `session` and is checked after the runner's `poll`; the headless host does
  the same in a loop.

## MCP (`mcp`)

- rmcp Streamable HTTP on its own tokio thread, loopback only, browser Origins refused.
  Every request needs the token (`?token=…`, `check_token`; `McpSettings::token`, made at
  the first start: `None` is "not made yet", empty turns the check off). A wrong one is a
  403, not a 401: clients answer a 401 with an OAuth login. `McpServer::url` has the
  token; what shows a URL uses `agent::shown_url`.
  Calls go over a channel to the app, run between frames (not mid-drag), and wake it
  with `request_repaint`; 60 s timeout (`simulate` 130 s). Headless: `--mcp-stdio` with a
  `HeadlessHost`.
- The `Host` trait is implemented by the app and the headless host. `document()` is
  read-only and `document_mut()` mutable, so requests can read the document while
  holding `libraries()` references (no library clones). `render_scene` takes an
  optional camera (the simulation plot is drawn in pixels). `Request` variants are
  handled in `describe` and `respond` (`host.rs`). In the app, KiCad library imports
  and a KiCad project replacing the open one answer later (`agent::Job`): they open tabs
  or ask about unsaved changes first.
- `execute` takes a batch of commands (one undo step, all-or-nothing) and advertises the
  full command JSON schema. Commands arrive as JSON and are parsed one by one just
  before they run (`run_commands`), so `sheet` / `parent` given by name or path can
  name a sheet an earlier command of the batch added. `resolve_command` also turns pins
  given as places (`"U3.QA"`, `query::find_pin`) into positions, for the commands in
  `PIN_COMMANDS`; `commands_schema` patches the advertised schema of the same list, so a
  new schematic command with a `pos` or `points` goes there. A label placed on a pin gets
  its direction (`PinEnd::outward`) unless it has a `rotation`. `screenshot`, `get_selection`
  and `set_selection` take a `sheet` (`ViewSpec::resolve`). `edit_library` takes the file format with merges by id or
  name, refuses edits that add new `Library::issues`, and reports pad coverage.
- **Several projects in the app:** one server and one `Agent` (queue, activity log) for
  the process. The app's server adds an optional `project` argument to every tool's
  schema (`with_project_arg`, in our own `list_tools` / `get_tool` / `call_tool`, since
  rmcp's `#[tool_handler]` only fills in the methods we don't write) and takes it out of
  the arguments before the tool parses them (tools deny unknown fields), passing it on
  in `Call::project` through a task-local. Each project's lead runs `Agent::process`
  with its own session: `agent::route` sends a call to the project named (name, folder
  path or folder name; ambiguous or unknown is an error listing the open ones), else to
  `focused_project`. A connection can belong to a project: `mcp::PROJECT_HEADER` with
  `ProjectState::id` (`Call::bound`, read from the HTTP head rmcp keeps with each
  message) takes the place of `focused_project`; once that project closed its calls are
  errors, never another project's. A call for another project stays queued and repaints that lead.
  LCSC imports carry their project id back. Headless has no `project` argument.
- Replies are compact JSON (an agent pays for every character, and clients cut long
  ones). A reply never drops part of a list silently: page it, or count it. Lists answer in short
  and take an argument for more (`execute` `verbose`, `get_netlist` `positions`,
  `list_library_parts` `query`). Pins in replies are what `find_pin` takes (`PinNames`).
- The server's instructions stay under 4096 bytes (a test): clients cut them there. What
  one command does belongs to its doc comment (the schema's description), what one tool
  does to its description.
- `screenshot` takes a `rect` or `parts` (`AreaSpec`), resolved to a `ViewArea` before the
  host draws.
- Tools are listed in [docs/agents.md](../docs/agents.md).
