# Letting an agent use the app (MCP)

The app can run an [MCP](https://modelcontextprotocol.io) server so AI agents can inspect
and edit the open project while you watch, or work on a project without a window.

To chat with an agent inside the app, see [Chat with an agent](chat.md): it is connected to
this server by itself. This page is about agents that run elsewhere.

Agent edits go through the same commands as the GUI, so they can be undone with ⌘Z, and
the **Agent activity** panel lists what the agent did: each call with its arguments and
result.

## In the app

The server starts with the app, unless your settings are from a version before 0.13, where
it was off by default.

1. Turn it on or off with the **Access** switch in the Agent activity panel's header or **Tools →
   Agent access (MCP server)**, or start the app with `--mcp` (port 7340) or
   `--mcp-port PORT`. While it runs, the header shows the URL it listens on, and the
   panel's button has a green dot.
2. Connect your agent to `http://127.0.0.1:7340/mcp?token=…`. **Tools → Copy Claude Code
   command** copies the `claude mcp add` command with your token; **Copy JSON config**
   gives an `mcpServers` entry for other clients, **Copy URL** just the URL.

The server only listens on 127.0.0.1 and rejects requests from web pages (browser
`Origin`) and foreign `Host` names. Requests also need the token, a random one made at the
first start. It keeps out programs that merely find the open port and other users of the
computer, but not programs running as you: they can read it in the app's settings file.
**Settings → Agents** sets the port, the token (after a change, update your agents; an
empty one turns the check off) and whether the server starts on launch. When another instance of the app already uses the
port, the server takes the next free one; Settings → Agents shows which.

### Several open projects

One server serves all projects open in the app. A call goes to the project of the
window you used last, unless it names one: every tool takes a `project` argument, the
project's name or its folder (its full path, or just the folder's name).
`get_project` lists the open projects under `open_projects` when there are several. The
Agent activity panel lists the calls of all projects.

## Headless

Agents can also use the editor without a window: `pcb-designer --mcp-stdio [PROJECT_DIR]`
serves MCP on stdin/stdout. A folder that doesn't exist yet becomes a new project, saved
there by `save_project`; `--demo` or `--example NAME` starts from an
[example project](user-interface.md#example-projects). For Claude Code:

```sh
claude mcp add pcb-designer -- /path/to/pcb-designer --mcp-stdio ~/boards/my-board
```

(**Tools → Copy Claude Code command (headless)** fills in the paths.) Screenshots are
rendered offscreen; `simulate` runs ngspice like the app (the one that comes with it, or the
Settings path and choice).

## Tools

### Project and editing

| Tool | What it does |
| --- | --- |
| `get_project` | Overview: sheets with their paths, libraries, unsaved changes, undo state |
| `list_objects`, `get_objects`, `get_component` | Read the design |
| `get_netlist` | Nets, buses and their members, schematic and ERC problems (`nets` for some nets only, `problems_only`, `positions` for the pins' pads and positions) |
| `get_routing` | The board's routing state |
| `execute` | Any editor command as one undo step (e.g. `add_text` on a sheet or a board layer, `add_image` with an SVG's text, `add_sheet`, `update`, `delete`, `move_to_sheet`, `duplicate`, `add_cutout`, `transform_elements` / `delete_elements` (pins, pads and drawings inside a library symbol or footprint), `add_analysis`, `set_probes`, `set_sim_circuit`, `assign_net_class`, `set_project_name`). Answers the placed components and how many objects changed; `verbose` adds all ids and the created objects |
| `route` | A track laid by the router (shove, walk around or highlight); returns what it pushed |
| `tidy_up` | Tidies up existing board tracks or schematic wires/buses (by `ids`, or `view`/`sheet` with optional `rect`/`crossing`, and `remove_stubs`, `remove_loops`, `chamfer_corners` options) |
| `undo`, `redo` | As in the app |
| `get_selection`, `set_selection` | The app's selection |
| `screenshot` | A schematic sheet or the board (whole, a `rect` or around some `parts`), the last Gerber export (`board`: as the finished board), a simulation's plot (`spectrum` for a transient's) or the whole window |
| `save_project` | Saves the project |

Wherever a sheet is asked for (`sheet`, `parent`), an id, a name or a path like
`/Power/Regulator` works. `move_to_sheet` moves objects (or re-parents a sheet) and
`duplicate` copies objects in one step; with `count` it makes an array, and `increment`
numbers the copied labels on (`ROW1_G`, `ROW2_G`, …). `set_symbol_texts` places a symbol's
reference and value as they are on the sheet (`symbol` takes a reference like `Q1`).

Where `execute` takes a place on the schematic (`pos`, `points`), a pin works as well:
`"U3.QA"` by its name, `"U3.15"` by its pad, or `{"pin": "U3.QA", "offset": [5080000, 0]}`
for a point next to it. Without a `sheet` the command goes to the pin's sheet. A name that
fits several pins (an op amp's two `OUT`s) is an error that lists them. A label on a pin runs
away from the symbol unless it gets a `rotation`.

### Checks and output

| Tool | What it does |
| --- | --- |
| `run_drc` | Runs the design rule check |
| `exclude_findings` | Excludes or includes ERC/DRC findings by key, with a comment |
| `set_check_settings` | Severities and the pin conflict matrix |
| `measure_clearance` | The gap between two objects and the clearance the rules ask for |
| `export_gerber` | Gerber, drill and assembly files (`assembly` picks the BOM and position layout) |
| `export_schematic_pdf` | The schematic as PDF |

### Simulation

| Tool | What it does |
| --- | --- |
| `simulate` | Runs an analysis and answers its values: an operating point's voltages, currents and powers, or per signal of a sweep (`OUT`, `V(OUT,IN)`, `R1.1`, `P(R1)`) up to 200 points, the values at given x and the measurements of the Measure table, with a periodic transient signal's `distortion` (THD, THD+N, harmonics). `values` tries part values, source settings, switch states and wiper positions (`SW1.state`, `RV1.pos`) for that run only. The run shows in the app |
| `get_spice_netlist` | The netlist an analysis would run, with node and device names and problems |

### Parts and libraries

| Tool | What it does |
| --- | --- |
| `list_library_parts` | Parts of all open libraries; with a `query` the matching ones with their pins and variants |
| `import_parts`, `update_parts` | Copy parts into the Project Library, update them from their library; answer the parts' ids, pin names and variants |
| `search_kicad`, `import_kicad`, `download_kicad_libraries` | KiCad's libraries ([KiCad](kicad.md)) |
| `search_lcsc`, `import_lcsc` | LCSC parts, online, unless turned off in Settings ([LCSC parts](libraries.md#lcsc-parts)) |
| `import_kicad_project` | Opens a KiCad project as a new project |
| `export_kicad_project` | Writes the project as a KiCad 9 project into a folder |

### Library tools

Library tools let an agent make parts nobody has, e.g. from a datasheet:

| Tool | What it does |
| --- | --- |
| `list_libraries` | The project's libraries, the Project Library first (kind `project`) |
| `create_library`, `open_library`, `remove_library` | Add libraries to the project (they open in a tab) or remove them |
| `get_library_items` | Symbols, footprints and parts of a library |
| `edit_library` | Adds or changes symbols, footprints and parts (ids optional, references by name, pads mapped to the pins of their name) |
| `render_library_item` | A PNG of a symbol or footprint |
| `save_library` | Saves a library file |

`import_parts` puts their parts into the project. Library edits are undone in the library's
tab; edits to the Project Library go through `execute` like any project change.

## From the command line

For development, `cargo run -p mcp --example mcp_call -- URL TOOL '{"json":"args"}'` calls
a tool of a running app (`TOOL = list` lists them).
