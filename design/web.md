# Web (browser build)

Experimental. `crates/app` also builds for `wasm32-unknown-unknown` with Trunk
(`index.html`, `Trunk.toml`; output in `target/web/`). It opens `?example=NAME`, else
the last project, else the audio amplifier; projects are saved in the browser's storage, and
files come in and go out through the file dialog's Upload and Download.

## Building and serving

- **Entry:** `main.rs` picks `desktop::main` (command line, window, headless commands)
  or `web::start` (eframe's `WebRunner` on the page's canvas). `Options::new` is shared.
  The wasm build allows dead code crate-wide: the desktop build still checks it.
- **WebGPU only:** eframe's `wgpu_no_default_features` and egui-wgpu without default
  features leave out wgpu's `webgl` (2.5 MB of wasm, ~0.7 MB brotli). Native backends
  come from the workspace `wgpu`'s defaults (checked: unchanged). Without
  `navigator.gpu` the page says so (`web.rs`). Size (release, `wasm-opt -Oz`): 19 MB,
  3.6 MB brotli.
- **Loading screen:** `#loading` in `index.html`, its progress bar fed by Trunk's
  initializer (`data-initializer="loading.mjs"`), which streams the wasm download. Its
  total is the size Trunk writes into `index.html`; Trunk 0.22 takes it before wasm-opt
  (26 instead of 20 MB), so the post-build hook `scripts/web-wasm-size.sh` puts the
  served file's size there. `web::start` removes `#loading` once the app runs, or shows
  why it couldn't start. ngspice isn't part of it (its worker loads on the first run).
- **Hosting:** GitHub Pages (`.github/workflows/pages.yml`, on version tags and by
  hand), one site with the documentation (`docs/` with mdBook, `docs/book.toml`, the
  sidebar `docs/SUMMARY.md`) at `/pcb-designer/` and the app at `/pcb-designer/app/`
  (`trunk build --public-url`; every URL the app fetches itself, `ngspice/…`, is
  relative to the page). Both deploy together (Pages replaces the whole site), so the
  docs describe the release; docs links to files outside `docs/` point at GitHub. The origin
  `fabmax.github.io` is shared with the owner's other Pages sites, so is the browser
  storage's quota. No custom headers there (COOP/COEP for threads would need another
  host, e.g. Cloudflare Pages: 25 MB per file, the app's wasm is 19 MB). The workflow
  fails when the site has no `ngspice/` (the hook skips it without Emscripten).
- **Seeing it:** `node crates/app/web-shot.mjs URL OUT.png "STEPS"` drives headless
  Chrome (see AGENTS.md).

## Files

- **Files (`model::fs`):** every file access of code the browser runs goes through it:
  `std::fs`'s functions plus `exists`/`is_file`/`is_dir` (not `Path::exists`, which asks
  the real file system), `list_dir`, `modified` (ms), `temp_dir`. On the desktop they
  are `std::fs` (re-exported or one-line wrappers), so nothing changes there. In the
  browser a `MemFs` (rooted at `/`, behaving like std where the app relies on it: a
  write needs its folder, unchanged writes aren't recorded) in a thread-local. Tests set
  up files with `std::fs`, which is the same on the desktop. Not converted: `desktop.rs`
  (desktop only), `recovery.rs` (needs OS file locks; `recovery::root` is `None` in the
  browser), and in `kicad` the library download (`download.rs`) and the search for a
  KiCad installation (`catalog::default_paths`). KiCad projects and library folders are
  read through it, so uploaded ones import in the browser.
- **Storage (`web_store.rs`):** `MemFs` kept in IndexedDB (`pcb-designer`, store
  `files`, key = path, value = kind byte, 8-byte mtime, content). `web::start` loads all
  of it before the app starts; `web::after_frame` (in `WindowCtx::begin_frame`) writes
  `MemFs::take_changes` in a transaction (they run in order), saves the workspace about
  once a second (no `on_exit` in a page) and keeps the unsaved state for a
  `beforeunload` warning. Layout: projects in `/Projects` (`web::HOME`), settings and
  keymap in `/config` (`settings::config_dir`), the LED demo's library in `/tmp`.
- **File dialogs:** `file_dialog::FileDialog` is a builder with rfd's method names; the
  desktop turns it into rfd's `AsyncFileDialog` as before. In the browser `Dialog::open`
  opens a `file_browser::Browser` (a modal drawn by `Dialog::poll`, which callers
  already call each frame) that resolves the same answer future. It starts in the
  dialog's folder (a project folder's parent; `HOME` otherwise); folder pickers list
  folders only and a double-clicked project folder is chosen. Upload (rfd's browser
  `pick_files`, read as bytes, polled like the answer) adds files without replacing
  any (`name 2.ext`) and unpacks a `.zip` (as is when everything in it is in one folder,
  else into a folder named after it; only plain relative paths). Download hands a file,
  or a folder as `<name>.zip` with the folder in it (`gerber::zip::zip`;
  `gerber::zip::unzip` reads stored or deflated entries), to the browser (`web::download`:
  a blob URL and an `<a download>` click).
- **Files panel (`files_panel.rs`, `Panel::Files`):** the storage as a tree (rows
  keyed by `path_hash`; a collapsed folder lists one level so it knows it has entries),
  under Project in the left bar, open by default. `Panel::available` / `Action::available` keep it out
  of the desktop (dock, `--panel`, keymap settings); the variant exists in both builds
  so settings parse the same. New folder and Rename go through the app's rename dialog
  (`Naming::NewFolder` / `RenamePath`, name preselected; renaming a folder holding the
  open project is refused), Delete through `ask::confirm`. Files in: `web_files.js`
  (a wasm-bindgen module) picks files or a folder (`<input webkitdirectory>`) or reads a
  drop with `webkitGetAsEntry` (folders recursively; the entries must be taken during
  the event), as `[path, bytes | null]`; `files_panel::add_entries` writes them (top
  names never replace: `name 2`; a loose `.zip` unpacks). eframe's drop handling has no
  position and no folders, so `web::watch_drops` listens on the window's capture phase
  (eframe still sees the events and calls `preventDefault`): the drag position (canvas
  CSS pixels over `zoom_factor`) for the drop target's outline, and the drop's position
  and files. `begin_frame` hands each drop to the panel every frame (`receive`), which
  takes it only when it lands on its tree (last frame's rows), else drops it.
- **Reveal / open:** in the browser `project_panel::reveal` and `open_file` download
  (labelled "Download"; "Open" of output files isn't offered twice); the Gerber folder
  downloads the manufacturer's zip next to it.

## What the browser lacks

- **What the browser lacks**, and how the build copes:
  - Threads: `std::thread::spawn` panics. App work goes through `background::spawn`
    (a thread on the desktop, run in place in the browser). sim's workers and the
    offscreen renderer's threads are unreachable there (no MCP; ngspice runs in Web
    Workers, below).
  - Clocks: `std::time::Instant::now()` panics; use `web_time::{Instant, SystemTime}`
    (std's types on the desktop). `recovery.rs` keeps std's `SystemTime` for file times.
  - Files: `std::fs` compiles and fails at run time and `std::env::temp_dir()` panics:
    use `model::fs` (above).
  - Clipboard: no arboard; keyboard copy and paste go through egui's web clipboard,
    menu Paste finds nothing (`clipboard::read`).
  - Crates: `mcp` builds `server`/`stdio` for the desktop only (a stub `McpServer`
    that never starts, `server_web.rs`; tokio with `sync` only). `sim` loads no
    libngspice (`sim::browser` instead). `kicad` downloads through `download::get`,
    an error in the browser (no `ureq`). `model` gets `uuid`'s `js` randomness.
  - Keys: eframe calls `preventDefault` on every event, so Cmd+S, Cmd+D … reach the
    app; Cmd+W, Cmd+N, Cmd+T, Cmd+Q stay the browser's.
- **Menus:** no Quit in the browser (a page isn't quit).
- **Message boxes (`ask.rs`):** in-app modal dialogs (`theme::dialog`), identical in the
  browser and on the desktop (no `window.confirm` workarounds).
- **Wheel:** eframe passes every wheel event as `MouseWheelSource::Unknown`, and Chrome
  and Safari report mouse wheels in pixels like trackpads (the canvas would pan). A
  capture listener on the window (before eframe's on the canvas) classifies each event
  (`wheel::classify`: lines are a wheel, sideways is a trackpad, a trackpad's legacy
  `wheelDeltaY` is exactly −3× its pixels, a wheel's counts notches of 120);
  `canvas.rs` takes it for `Unknown` (`web::wheel_source`, the last event's). A browser
  mouse wheel zooms a step per event (pixels per notch vary by system).
- **Window title:** eframe ignores `ViewportCommand::Title` on the web; `update_title`
  sets `document.title` instead.

## Simulation

- **Runs (`sim::browser`):** each run goes to a Web Worker
  (`crates/sim/web/ngspice-worker.mjs`) running the Emscripten ngspice (below) as
  libngspice: `ngSpice_Circ`, a synchronous `run`, `write` to its `FS`. Messages back,
  by run id: `init` (vectors), `data` (points batched every 50 ms), `stat`, `done` (log,
  raw file, exited / not loaded), `failed`. The decoding (`Stream`, `finish`, `stopped`)
  is plain Rust tested on the desktop.
  - Workers: the pool (`web`, thread-local) keeps idle workers for the next run and
    starts more for sweeps. Stop terminates the worker (it's busy in `run` and reads no
    messages) and returns the streamed points (`stopped`); a dropped run (abandoned:
    Run again while one goes) terminates its worker too; the tuner never abandons
    (`tune_pending` waits for the run going), so its reruns reuse warm workers. A worker
    whose script fails is marked dead and removed later (not inside its own callback,
    which it owns). After ngspice asks to exit, the worker starts a fresh instance from
    its compiled module.
  - Each instance gets the code models written to `/cm` in its `FS` and loaded with
    `codemodel` (fetched once per worker; what spinit does on the desktop); ngspice's
    start-up output (no spinit) isn't the first run's log.
  - Shipping: `scripts/web-ngspice.sh` (Trunk post-build hook) copies the module and
    worker into `ngspice/` of the site, building it first when Emscripten is there;
    without it the site has no `ngspice/`, and `web::has_ngspice` (a HEAD request at
    start) makes `Engine::find` say so.
  - Checked: the amp example's op equals the desktop's; KiCad's sallen_key demo (the
    AD8051's POLY sources) runs.
- **ngspice (Emscripten):** `scripts/build-ngspice-wasm.sh` builds the pinned release
  into `target/ngspice/wasm32-emscripten/` (`ngspice.mjs` + `.wasm`: 5 MB, 1.1 MB
  brotli); `node scripts/ngspice-wasm-test.mjs` runs an op and a transient through the
  shared API. It can't link into the Rust wasm (different ABIs), hence the workers.
  - Build gotchas: no `-pthread` (Emscripten's pthread functions are stubs; ngspice's
    non-pthread branch is Windows-only, and only `bg_run` starts a thread, so commands
    run synchronously: `run`, not `bg_run`); libtool can't make shared libraries there,
    so `make STATIC= libngspice_la_CFLAGS= libngspice_la_LDFLAGS=` builds a static
    `libngspice.a`, linked with `em++` (HICUM is C++); XSPICE stays on (47 doesn't
    compile without it); `cmpp` is built with the host compiler first; `ivlng` is
    dropped.
  - Code models, no patch: ngspice is an Emscripten `MAIN_MODULE=2` and each `.cm` a
    `SIDE_MODULE` (wasm, ~350 kB together, table.cm left out as on the desktop) that
    ngspice's own `dlopen` loads from its `FS` (synchronous compiling: fine in a worker).
    `MAIN_MODULE=2` exports only what's listed: the side modules' imports (libc and
    `stderr`; ngspice's functions reach them through `coreitf`), read with Node's
    `WebAssembly.Module.imports` (a linked side module has no symbols for `nm`). Their
    link flags in ngspice's `icm` makefile go by the host's `uname` (`-bundle` on
    macOS): `LDFLAGS="-sSIDE_MODULE=1"` overrides them, and everything is built `-fPIC`.
  - Results: `write` a raw file into Emscripten's `FS`, read it back (`sim::raw`).
    `ControlledExit` (e.g. after "Missing token") spends the instance as on the desktop;
    a new instance from the same compiled `WebAssembly.Module` takes ~2 ms, so the
    browser replaces it instead of falling back to processes.
  - Init adds `set no_mem_check`: configured on Linux, ngspice reads free RAM from
    `/proc/meminfo` (absent: 0 bytes) and would warn on every transient
    (`scripts/ngspice-wasm-test.mjs` fails on that warning).
  - Speed: ~1.4× native (a 20k-point nonlinear transient, 190 vs 133 ms).

## Later

Things decided to do later. Remove an entry when it's done; add what a change defers.

- CI (pushes, pull requests) doesn't build or test the browser's ngspice; the Pages
  workflow does, on releases.
- MCP for agents in the browser (no sockets: a WebSocket bridge, or an extension).
- Performance with `--stress`-sized boards; threads need COOP/COEP headers.
- Menu Paste in the browser (the async clipboard API), and opening a real folder
  (File System Access API, Chromium only).
- Recovery copies in the browser (`recovery.rs` relies on file locks; a closed tab
  loses unsaved changes, after the `beforeunload` warning).
- The browser's storage can be evicted (`navigator.storage.persist()` asks to keep it);
  no quota handling yet.
