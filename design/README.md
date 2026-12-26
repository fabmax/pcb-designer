# PCB Designer – design notes

User documentation is in [docs/](../docs/README.md). These files hold the decisions, the
current design of each area with the gotchas a change needs to know, and the things to do
**later**: each area's at the end of its file, what spans areas here.

## Areas

- [Model and files (`model`)](model.md)
- [Commands, undo and sync (`editor-core`)](commands.md)
- [Connectivity, copper, DRC and routing (`editor-core`)](connectivity.md)
- [Gerber, assembly files and PDF (`gerber`)](gerber.md)
- [Simulation (`sim`)](simulation.md)
- [Rendering (`render`)](rendering.md)
- [Views and editing (`view`)](views.md)
- [Libraries, KiCad and LCSC parts](libraries.md)
- [Windows of a project](windows.md)
- [Session and MCP](session.md)
- [Agent chat](chat.md)
- [App (`app`)](app.md)
- [Git (`vcs`, `session::git`, `git_ui`)](git.md)
- [Web (browser build)](web.md)
- [Performance (Apple M4, release)](performance.md)

## Decisions

| Topic | Decision |
|---|---|
| UI | egui / eframe, egui_tiles for tabs and splits. Dark and light themes |
| Canvas | Custom wgpu renderer (SDF instanced primitives) inside egui paint callbacks |
| Schematic → PCB | Always live, inside the same command transaction. PCB → schematic: never |
| Copper | Tracks have no stored net; nets come from the pads they touch. Copper whose net no longer fits is flagged, never deleted |
| Library parts | Copied into the project (Project Library). Each copy keeps `source` (library id, part id, content hash) for "update from library" |
| Imported library data | Parts, symbols and footprints keep `attribution` (`model::Attribution`: source, reference, links, notice verbatim), set by importers (`kicad::import`, not project imports: those are the user's own), read-only in the UI (`fields::attribution`) and kept in copies. Not `source`, which is about our libraries |
| Schematic scope | KiCad's concepts, so KiCad projects can be imported and exported: buses, label scopes (local / global / hierarchical / power), net names and hierarchical sheets with sheet pins as KiCad does. Multi-unit parts work |
| Files | JSON, pretty, stable order, integer nm. A project is a folder of any name, recognised by its `project.pcbproj` (JSON; with `library.json`, `schematic.json`, `board.json`; `model::io::is_project_dir`). Opening accepts the folder or its `project.pcbproj` (`project_dir`). 0.4.0 named the project file `project.json`: still read (only when its `format` is ours), deleted when the new one is saved. Saving into a folder that isn't a project but has a file of ours by name is refused; a library is one `*.pcblib`. Files saved by releases keep loading: a renamed, removed or reinterpreted field bumps the kind's version (`FileKind::current_version`) with a migration in `model::io::MIGRATIONS` (on the JSON, before deserializing); a new field with a default needs neither. `view/tests/saved/VERSION/` holds each release's examples (`save_examples -- --release VERSION`); `saved_files.rs` loads them, saves again and fails if any old value (after migrating) is gone or changed |
| MCP | In the app (Streamable HTTP on 127.0.0.1 with a token in the URL, on by default) and headless over stdio. Every tool goes through editor-core commands |
| Simulation | ngspice 47, built from source and bundled: its shared library in the app (live traces), worker processes of our own for sweeps and isolation. Design in [simulation.md](simulation.md) |
| Routing | Push and shove after KiCad's PNS router (hulls, lines walked round a pusher's hull, a shove stack, spring-back by recomputing from the board at the last click). Design in [connectivity.md](connectivity.md), "Routing" |
| Platforms | macOS first. macOS-only chrome (native menu, title strip) is `cfg`'d; Windows has its own title strip with the egui menus in it (`win_title_bar.rs`); Linux keeps the egui menu bar and the system title bar. On Windows the release build is a GUI program (`windows_subsystem`, so Explorer opens no console); run from a terminal it attaches to that console when it was given no std handles (`desktop::attach_console`), and pipes passed in (`--mcp-stdio`) stay as they are. The terminal doesn't wait for a GUI program. Debug builds keep the console subsystem. Console children (ngspice workers, `cmd /C start`) are spawned with `CREATE_NO_WINDOW`, else each would open a window |
| Web | Experimental browser build of the app (wasm, WebGPU only). Desktop has priority: nothing may get worse there for the web. Design in [web.md](web.md) |
| CI | GitHub Actions. `ci.yml`: fmt and clippy (`-D warnings`) on Linux, on the latest stable Rust (update locally with `rustup update` when its new lints fire), `cargo test --workspace` on macOS, Linux and Windows (`--no-fail-fast`) for pushes to main and pull requests (on Linux with Mesa's software Vulkan for offscreen rendering). `.github/actions/ngspice` builds the bundled ngspice with `scripts/build-ngspice.sh` on every OS (Windows in MSYS2 UCRT64, its `lib/` put on `PATH` for the MinGW runtime DLLs), cached by the script, version and patches, so the simulation tests run everywhere (`REQUIRE_NGSPICE` turns their skip without ngspice, `sim::skip_without_ngspice`, into a failure); it comes after `rust-cache`, whose post step cleans `target/` after this cache is saved. `release.yml` (manual, or a `v*` tag, which also publishes a GitHub Release): the ad-hoc signed `.app` for Apple Silicon (`bundle-macos.sh`: ngspice in `Contents/Frameworks` and `PlugIns/ngspice`, each signed before the app), and a `pcb-designer/` folder for Linux (`lib/libngspice.so.0`, `lib/ngspice/*.cm`; the binary's debug info stripped: the release profile's line tables would make it 4× the size; symbols stay) and Windows x86_64 (`ngspice.dll` and MinGW's runtime DLLs beside the exe, `ngspice\*.cm`), each with ngspice's COPYING. Linux system packages are in `.github/actions/linux-deps`. Dependabot (`.github/dependabot.yml`) opens weekly update PRs: egui's family with wgpu, winit and muda in one, other minor/patch crates in one, majors alone, actions in one. Cargo counts 0.x → 0.y as minor, so a breaking 0.x bump can hold up the grouped PR: split it off then. Tests that need a GPU adapter skip without one |

## Later

Things decided to do later. Remove an entry when it's done; add what a change defers.

**Structure**
- Structure, from the architecture review (none of it changes what the app does,
  unless said):
  - One description of what is on each board layer. The painter (`view.rs`), Gerber
    (`gerber/layers.rs`), the copper for connectivity and DRC (`copper.rs`), DRC's text
    and width checks, the KiCad export and hit testing each walk the board themselves;
    pads, field texts and the font's numbers are shared now (`fab::pad_outline`,
    `Project::placed_field`, the `font` crate). One flattening in `editor-core` (per
    layer, primitives with their object and net) would end the rest of the drift and
    make a new board object kind a matter of one place; the painter is incremental per
    object and has to stay so (10k footprints), which is the hard part. Do it when the
    next board object kind is planned. On its own, and the one part users would see:
    copper texts and images are bounding boxes for DRC and connectivity while Gerber
    writes their outlines (`copper::text_box`, `drawing_copper`); the copper builder
    can take the glyph outlines from `font` now.
  - Text, Image, Draw and Measure once, by target, for the three placers ("Canvas
    tools"): the state machines (`Drawing`, `Measure`, `ImagePlacing`) are shared
    already; what repeats is turning their result into the editor's object and ghost.
    The item editor's Measure tool is still driven by the app (`library.rs`), outside
    `CanvasTool`. Small gain; do it with the next tool that all editors get.
  - One request path from the panels to the app: about 17 small enums (`Action`,
    `menu::Cmd`, `Deferred`, `Chosen`, `agent::Job`, `project_panel::Act`, `PartsAct`,
    `NetsAct`, `SimAct`, `PlotAct`, `GerberAct`, `messages::Show`, `ImportAction`, …),
    "run simulation" arriving by six of them. One enum pushed to a queue, drained once
    per frame. `Deferred` exists because `TreeBehavior` borrows the window's fields one
    by one while the tab tree is drawn; with the window's state in one struct it can
    borrow that and the project, and most of its variants can go.
  - The schematic's simulation value overlay (`SimUi::values_overlay`) is the app's
    only: laid out in `session` like the plot (`plot_layout`), headless screenshots
    could show simulation values too.
  - Settings replaced whole: `SetDesignRules`, `SetErcSettings`, `SetDrcSettings`,
    `SetStackup` send the blob (the simulation setup, exclusions and a net's class
    have granular commands). A `SetSeverity {check, rule, severity}` and net class
    add / edit / remove, once an agent and the GUI edit them at the same time.
  - Migrations are per file (`model::io::MIGRATIONS` runs on one file's JSON): a change
    across files can't be said (the pin-number migration lost current probes that
    way). A project-level step on the four JSON values after the per-file ones, when
    the next such change comes.
  - The KiCad import and export keep separate mapping tables (board layers, footprint
    layers, pin kinds, label shapes): paired `const [(ours, kicad)]` tables in
    `kicad/src/common.rs`. The round-trip tests catch most drift.
  - `gerber` has grown into "outputs": the schematic PDF (`pdf.rs`), the Gerber reader
    for the viewer, `zip.rs` (also the browser's project archives), BOM and position
    files. Rename or split when convenient; the layering is fine.

**Other**
- Recovery copies of modified external libraries (only the project is kept now), and a
  setting for the interval.
- Releases: a universal (x86_64 + arm64) macOS app (ngspice built twice, `lipo`), a
  Windows installer and a Linux AppImage. Trimming ngspice's unused device models
  (464k of its 730k lines) if its size ever matters.
- macOS signing and notarization: the Apple Developer Program (US$99 a year; an
  individual's legal name shows in the signature, an organisation needs a D-U-N-S
  number), a "Developer ID Application" certificate exported as `.p12`. In the release
  job: secrets for the `.p12` (base64), its password and an App Store Connect API key;
  import into a temporary keychain, `codesign --options runtime --timestamp` (hardened
  runtime) instead of the ad-hoc signature, `xcrun notarytool submit --wait`, `xcrun
  stapler staple`. The hardened runtime won't load another developer's libngspice
  (Homebrew's, KiCad's) without the `com.apple.security.cs.disable-library-validation`
  entitlement; the bundled one is signed with the app's identity, so it loads.
- Opening a project from the file manager: register `project.pcbproj` as a document type
  (`CFBundleDocumentTypes` in the macOS bundle and the open-file event, a Windows file
  association, a Linux `.desktop` MIME type). The command line already accepts it.
