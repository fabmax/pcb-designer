# User interface and settings

## Tabs

The schematic sheets, the board, library items, the Gerber viewer and the simulation plot
open in tabs, which can be split side by side by dragging them. A project is a folder of
any name holding a `project.pcbproj` and the design's JSON files (`library.json`,
`schematic.json`, `board.json`), plus the SVG files of its images in `images/`. **File → Open** (⌘O) opens one, ⌘S saves it; Save As
asks for a new folder (or an existing project's).

Closing the window or quitting with unsaved changes asks first. When several things are
unsaved (the project and libraries), one dialog lists them with a checkbox each: **Save
All**, **Save Selected** (the ticked ones; the others' changes are dropped), **Don't
Save** or **Cancel**. What has no file yet asks where to save it, one after the other,
and the built-in library saves a copy; cancelling one of those keeps the window open.

## Title bar and menus

The menus are in the system menu bar on macOS. On Windows they sit in the window's title
bar, next to the app icon, with the project's name in the middle (a dot marks unsaved
changes) and the window buttons on the right: drag the empty part of the bar to move the
window, double-click it to maximize, right-click it for the window menu, and hover the
maximize button for Windows 11's snap layouts. On Linux the menus are in a bar below the
system's title bar.

## Several windows

**View → Move tab to new window** (also in a tab's right-click menu) gives the tab you
work on a window of its own, for a second monitor: the board next to the schematic, a
plot next to its circuit. It is the same project: an edit in one window shows in the
others at once, undo is shared, and selecting a part in one window selects it in the
others (its footprint for a symbol, and the other way round). Each window has its own
tabs, panels, tools and zoom, and the project remembers its windows: they open again
with it, where they were. Closing such a window closes its tabs; opening them again
from the Project panel shows them in the window you do it in. Opening another project,
saving and exporting are carried out by the project's main window (its first),
whichever window the command comes from, but their questions and messages show in the
window you're in; the main window closes the others when it closes or opens another
project. Not in the browser.

You can also drag a tab out of its window. Dropped onto another window of the project,
it joins the tab group under the pointer (that window outlines the group while you
hover it). Dropped anywhere else, it opens in a new window there. While you're outside,
the tab says where it goes ("→ Window 2", "→ new window"). A drag that only goes a
little past the window's edge stays in the window.

The other windows are numbered in their title ("Demo — Window 2"). A tab's right-click
menu has **Move to window** with the project's other windows ("Main window" for the
first): that's how a second tab gets into a window without the Project panel. A
window's only tab can't go to a new window, and the main window keeps its last tab;
another window closes with its last tab, whether you close the tab or move it away.

A new window starts with few panels: Properties (for the tool settings), plus Parts for
a schematic or the PCB, or the Simulation panel for a simulation's output. **View →
Panels** brings the others back.

### Several projects

A project's windows aside, a window holds one project, and the app can have several
projects open. **File → New window** (Cmd+Shift+N, Ctrl+Shift+N elsewhere) opens
another window with a new project; on macOS the Dock icon's menu has **New Window**
too. **Open project…**, **Open recent** and **Open example** ask whether to open the
project in this window or a new one, unless the window shows a new project nothing was
done to yet (it is simply replaced). A project that is open already comes to the front
instead of opening twice. New windows open a little below and right of the window
you're in, or where the project's window was last time.

Closing a project's main window closes the project (asking about unsaved changes
first); the app keeps running while any project is open. **Quit** closes them all, each
asking in its window, and a Cancel stops it. The next start opens the projects that
were open at Quit again, each in its window; after the last window was closed instead,
only its project. Settings, the libraries' downloads and the agent server are shared:
a setting changed in one window applies in all of them, and agents reach every open
project through one server (see [Agents](agents.md#several-open-projects)). Settings
changed in another running instance of the app are saved without undoing what this one
saved, and apply at its next start. In the browser a project always opens in place of the open
one.

## Tool bars

Each editor has its tools in a bar at the top left of the canvas; hovering a button shows
the tool's name, key and what it does. A button with a small arrow in its corner holds
several tools: the drawing tools of the schematic and board (line, rectangle, circle,
arc, polygon), and the schematic's labels and flags (label, no-connect flag, power flag).
It shows the one you used last (the first at first), and a click selects it.
Hovering it opens all of them in a column beside it: pick one there (their names and keys
show as you hover them).

## Status bar

The bar at the bottom of the window shows how many objects are selected in the editor
you're working in, followed by messages (saved, exported, errors). On the right it says
what the current tool does with clicks and keys, or, in orange, why the copper at the
pointer can't go there. With several editors side by side, it shows the one under the
pointer, else the one you used last.

**Units: mm** at the far right sets the unit of lengths for the whole app: click it and
pick mm, mil or in. Each editor's grid is rounded to a size that's round in the new unit
(0.5 mm becomes 25 mil).

## Grid and pointer position

The bottom right corner of each editor shows the grid in effect (the fine grid while
Shift is held; "no snap" when snapping is off or Ctrl is held), and the pointer's position while it's over the editor. While you drag something or use
any tool but Select, it shows, brighter, where that lands instead, as snapped: a dragged
part's origin, the corner or edge handle of a drawing, or the point the tool's next click
takes (a part being placed, a wire's or track's next point, a via). The grid menu (the grid
button at the bottom left) sets the grid size, the fine grid, snapping and whether the
grid is drawn. They are remembered with the project, separately for schematics, the board,
symbols, footprints and the Gerber viewer. See [Snapping](editing.md#snapping) for the keys.

## Example projects

**File → Open example** opens one as a new, unsaved project (`--example NAME` on the
[command line](command-line.md)):

- **LED demo** (`led`): a few parts on two sheets, a routed board, a demo
  library of its own and a simulation test bench.
- **Audio amplifier** (`amp`, also `--demo`; the browser version opens it the first time): a discrete class-AB amplifier for an 8 Ω speaker from
  12 V: a common-emitter driver, a diode-biased complementary output pair (SOT-223) and
  emitter resistors. Its two-layer board is routed with a ground pour on the bottom, and
  it simulates its bias point, a 1 kHz sine into the speaker and its frequency response
  (about 12 dB from 35 Hz to 70 kHz).

## Crosshair

**View → Crosshair** (Shift+X) draws thin dashed lines across the editor through the
pointer, with a small gap around it: horizontal, vertical and, fainter, at 45°. They help line things up across the view.
The setting is remembered.

## Panels

Tool windows sit in narrow icon bars on the window edges, IntelliJ style. Click an icon (or
press its shortcut) to show its panel; click it again to hide it. Each bar has an upper and
a lower group (the left bar's foot holds the bottom panels); a group shows one panel at a
time, and when both groups of a side show one they stack, with a draggable split. Drag an
icon to reorder it or move it to another group. **View → Panels** takes a panel's icon
out of its bar, or puts it back (its shortcut shows it too). **View → Reset panel
layout** puts them all back: Project on the left, Properties over Parts on the right.

| Bar | Panel | Shortcut |
| --- | --- | --- |
| left | Project: the project tree and its libraries ([Libraries](libraries.md#the-project-panel)) | ⌘1 |
| left | Chat: sessions with AI agents that work on the project (not in the browser version; [Chat](chat.md)) | ⌘J |
| left | Git: the changes, the commit message, commit and push (not in the browser version; [Git](git.md)) | ⌘5 |
| left, bottom panel | Messages: schematic problems, board problems with the DRC, library issues, the last simulation's problems, one tab each ([Design checks](checks.md)) | ⌘3 |
| right | Properties: the selection, or the active tool's settings | ⌘4 |
| right | Board setup (with DRC severities) | ⌘6 |
| right | Overview (project or library statistics) | ⌘7 |
| right | Schematic setup: ERC severities and the pin conflict matrix | ⌘8 |
| right, lower | Nets: every net with its pins, sheets and routing state; click selects it, double-click zooms to it | ⌘9 |
| right, lower | Parts: the parts of all libraries the active editor places ([Libraries](libraries.md#the-parts-panel)) | ⌘0 |
| right, lower | Simulation: analyses, Run/Stop, results ([Simulation](simulation.md)) | ⌘2 |
| left, bottom panel | Agent activity: the agent's calls this session, their arguments and results ([Agents](agents.md)) | – |
| left, lower | Files (the browser version only, shown at first): the files the app keeps in the browser ([The browser version](web.md#files)) | – |

Properties and Overview follow the editor tab you used last. While a tool other than
Select is active, Properties shows its settings (widths, corner styles, label kind, …);
back on Select, it shows the selection again. Messages has a
tab for the schematic, the board, the libraries and the simulation in its title bar; each
tab's badge shows a check when all is fine, else the number of problems (red with errors,
amber with only warnings). While Messages is hidden, its icon counts new problems in the
same colours (a dot means only problems you have already seen). Which panels are open,
and their sizes, are saved with the project ([Workspace](#workspace)).

## Settings

**Edit → Settings…** (⌘,) lists the categories on the left; type in the search field (⌘F)
to find a setting by name or keyword, or a shortcut by action or key. Changes apply at
once; each page has a **Reset to defaults**.

- **Appearance:** theme (dark or light), UI scale (80–200 %), length units (mm, mil or
  inch). **Schematic**, **PCB** and **Simulation** give an editor a theme of its own
  (**App** follows the theme above), e.g. a dark PCB in a light app. The schematic's
  covers symbols and their previews, the PCB's footprints, their previews and the Gerber
  files; panels, menus, the part editor and the tool bars floating over a canvas keep the
  app's.
- **Layer colours:** the board layers' colours, separately for each theme (with alpha);
  **Colours of** picks the theme whose colours you edit.
- **Keymap:** click `+` next to an action and press the new shortcut, × removes one.
- **Tools:** the drawing tools' style choices (corner styles, widths, sizes, layers, array
  layouts) and the grid settings are remembered with each project; rotation, the next name and the routing layer
  are not. Reset forgets the open project's.
- **Agents:** the agents of the [Chat panel](chat.md#agents) and their commands; start or
  stop the MCP server, its port and token, starting it on launch, and the commands and
  config to connect a client.
- **Libraries:** the most library tabs open at once (1–50, 10 by default), KiCad's
  libraries (download, updates, more folders), the library cache folder, and whether LCSC
  parts are offered.
- **Simulation:** run simulations in the app or in a separate process; another ngspice
  library (empty: the one that comes with the app); shows what's in use with its version.

These and the recent projects are saved in `settings.json` in the configuration folder (macOS:
`~/Library/Application Support/pcb-designer`). `PCB_DESIGNER_CONFIG=DIR` uses another
folder; `--keymap FILE.json` loads key bindings and `--mcp-port PORT` the port for one
session.

## Recovery

Unsaved changes are copied to `recovery/` in the configuration folder 5 minutes after the
first change not in the copy (the project itself is only written when you save). The copy
is removed when you save, discard the changes or quit. After a crash the next start offers
to restore it, with the changes still unsaved; **Later** asks again at the next start or
when the project is opened.

## Workspace

Each saved project remembers its workspace: open tabs and splits, the zoom and position of
each sheet, the board and each library tab, hidden layers, the routing layer and which
nodes of the Project panel are expanded, the panels (which are open, their sizes and
places), the window's size and position (used when a window starts with the project) and
the tool settings (track width, routing mode, text size, the library editors' and array
layouts…) and grid settings. A new project, or one that has none of these yet, starts with the defaults (a
new window sits just off the window it was opened from). It's kept
in the project folder in `.pcb-designer/`, which ignores itself for git.

## Help

**Help → Documentation** opens this documentation in the web browser. **About PCB
Designer** (in the **PCB Designer** menu on macOS) shows the version and links to the
documentation, the source code and the releases. On the desktop, **Check for updates**
there looks for a newer release on GitHub; the browser version is always the latest.
