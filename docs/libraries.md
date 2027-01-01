# Libraries and parts

A **part** is what you place: a symbol (one or more units) and its footprint variants,
plus fields such as an MPN and an optional [simulation model](simulation.md#models-of-your-parts).
Parts live in libraries; the design uses copies of them in its Project Library.

## The Project panel

The Project panel (⌘1) shows a tree, IntelliJ style:

- **The project,** under its name (right-click → **Rename…**; a new project takes the
  name of the folder it's first saved in): the Schematic with its [sheets](schematic.md#sheets) and the PCB
  (double-click to show them; their tabs can be closed like any other, and the tree opens
  them again), the [simulations](simulation.md#simulations-in-the-project-panel), the
  **Project Library**, and the [outputs](manufacturing.md#outputs-in-the-project-panel).
- **Built-in Library:** generic parts that ship with the app (below).
- **External Libraries:** the project's library files (`.pcblib`).

Libraries expand to Parts, Symbols and Footprints. A click (or the arrow keys) shows an
item in the preview tab (in italics), which the next item replaces; double-click (or
Enter) opens it in a tab of its own, as does editing it or double-clicking the preview's
tab. Past the most library tabs (Settings → Libraries, 10 by default) the tabs used
longest ago close; nothing is lost, edits stay in the library until it's saved.
Drag a part from the tree onto the schematic (a board part onto the board) to place it
where you drop it. Right-click for more: place a part, copy it to the Project Library (where it can be
changed for this design only), create, duplicate, rename or delete items, and save, reveal
or remove libraries.

- **Warnings:** what needs attention shows its state in amber (a part whose library
  changed, an outdated or failed simulation, outdated outputs, a modified or missing
  library). Everything above it carries an amber dot on its icon, so you see it with the
  tree collapsed.
- **Keys:** ↑/↓ move, ←/→ collapse and expand, P places the selected part, Delete deletes
  an item, a sheet or a simulation.
- **Search:** type, or click the search button, to filter the tree. ↑/↓ step through the
  matches and Esc ends the search.
- **+ button:** New sheet…, Add simulation, New library… (asks for its file right away), Add library…,
  Import parts… (the library entries are also on right-click of External Libraries
  and in the File menu).

## The Project Library

The Project Library holds the project's own copies of the parts the design uses. It is
editable like any library, in its own tab: edits are project changes, so they share the
project's undo history and update the schematic and board right away. Each part shows its
state:

- **library changed**: Update takes the new version.
- **modified**: edited here.
- **both changed**: Update asks first, because it drops the local edit.
- **library not loaded**, **removed from library**, or **local** (made here).


Parts nothing uses are dimmed, and **Remove unused parts** (right-click the Project
Library) deletes them with the symbols and footprints only they needed. A part, unit or
variant in use can't be removed, and neither can a symbol or footprint a used part needs.

## The Built-in Library

A standard library of generic parts: resistors, capacitors (also polarised), inductors,
ferrite beads, fuses, diodes (Schottky, Zener, TVS), LEDs, NPN/PNP transistors, N/P
MOSFETs, crystals, test points, a push button, slide switches (on/off and changeover), a
trimmer potentiometer, connectors `Conn_01x01`…`Conn_01x40` and
`Conn_02x01`…`Conn_02x20` (pin headers and sockets; single rows also JST PH/XH/SH and
screw terminals), a few ICs (op amps, regulators, 74HC logic: the 74HC00, 02, 04, 08, 14,
32 and 86 gates, the 74HC74 flip-flop and the 74HC595 shift register), board parts (mounting holes M2
to M4, a fiducial) and simulation sources. Each part offers its common packages, SMD and
through-hole, as footprint variants; set the value per component. Every part has a
simulation model.

It is read-only: its symbols, footprints and parts open to look at, copy from and measure.
To change one, place it and edit the copy in the Project Library, or make an editable
library of your own with **Save a copy as…**.

## External libraries

The project lists its library files in `project.pcbproj`, relative to the project folder, and
they load with the project. A file that can't be read shows as missing, with Locate… and
Remove. Adding a copy of a library that is already there is refused, because a copied file
keeps the library's id. KiCad's libraries can be imported too: see
[KiCad](kicad.md#kicad-libraries).

## Categories

Parts, symbols and footprints can have a category: plain text such as "Passives" or "SMD",
set in the part form or in a symbol's or footprint's Properties (with nothing selected).
The ▼ menu next to the field lists the categories already in use. Each library's Parts,
Symbols and Footprints show a folder per category, followed by the items without one.
Right-click a folder → **Rename category…** to rename it on all of its items in one step
(an empty name removes the category). The tree search also finds the items of a category
by its name. The Built-in Library's parts are sorted into categories, and its footprints
into "SMD", "Through hole" and "Mechanical". KiCad imports have no category.

## The Parts panel

The Parts panel (⌘0) lists the parts of the Project Library, the loaded libraries and the
Built-in Library, grouped by library and category: schematic parts while the schematic is
the active editor, board parts while the board is. Categories start closed; click a
library or category row to open or close it.

- **Search** matches every word in the name, category, description and properties (an
  MPN, say), and shows every category with matches open.
- Click a part to preview its symbol or footprint; double-click it (or Enter) to place it,
  copying it into the Project Library first. Or drag it onto the schematic (board parts
  onto the board): it is placed where you drop it. Either way the Place tool stays on
  for more copies (Esc ends it); a drag let go anywhere else places nothing.
- **A** on the schematic or the board opens the panel with the search field focused:
  type, ↓, Enter, then click on the canvas. Esc clears the search, a second Esc goes back
  to the canvas.
- Its context menu also opens a part in its library or copies it to the Project Library.
- Under the search field, **Import libraries** opens the import window. While you search,
  two links count what the [KiCad libraries](kicad.md#kicad-libraries) and
  [LCSC](#lcsc-parts) have ("KiCad: 2 matches", "LCSC: 53 matches"); clicking one opens
  the import window on that source with the same search.

## Kinds of parts

- **Footprint variants:** a part offers one or more footprints; switch them in Properties
  for a symbol in the schematic or a footprint on the board (the board lists only
  variants with a footprint).
- **Parts without a footprint** (power flags, logos): in the part form, a variant's
  footprint can be "None (not on board)". Components using such a variant stay in the
  schematic and its netlist but have no footprint on the board. A part can offer it next
  to real footprints; switching a component to a variant with a footprint places it in
  the staging area beside the board.
- **Board parts** are described next.

### Board parts

Board parts (mounting holes, logos, fiducials) have no symbol: a part without units. They
show a mounting-hole icon in the tree, and **Place on board** (or P) places them on the
PCB. Their pads have no net. Copy, paste and ⌘D work on them on the board, and Properties
edits their reference and value (as for every footprint). The Built-in Library has
mounting holes (M2 to M4) and a fiducial. Remove a part's last unit in the part form to
make one.

## LCSC parts

**File → Import parts…**, then **LCSC** (the import window opens on the KiCad libraries),
searches LCSC's catalogue online, the parts JLCPCB assembles, with symbols and footprints
from EasyEDA's library. Desktop only. **Settings → Libraries → Include LCSC parts** turns
it off: LCSC then isn't offered (import window, Parts panel, agents) and nothing is sent
to EasyEDA.

- The window's search field, at the top, serves both sources: switch between **KiCad
  libraries** and **LCSC** to check a part in both without typing it again. Both are laid
  out alike: a line about the source with **Library settings…**, the results with their
  count below, what you add under **To import**, and **Import N items**.
- Type words ("ne555", "0603 10k") or an LCSC number ("C25804"); the search runs when you
  stop typing. Results show the part number, package, manufacturer, LCSC number and
  JLCPCB's class: Basic parts stay loaded on JLCPCB's assembly machines, Extended ones
  are loaded for each order, for a setup fee per part. **Previous** and **Next** (under
  the results, beside the count) page through them.
- Click a result to preview its symbol and footprint (it is downloaded for that, with
  conversion warnings above the previews). **Add** (or Enter, or a double click) puts it
  on the list to import.
- **Import** downloads what isn't yet and adds each as a part, with its symbol and
  footprint, to the chosen library. The part is named by its manufacturer part number
  and gets the properties `LCSC` (read by the JLCPCB BOM), `Manufacturer`, `MPN`,
  `Datasheet` and `JLCPCB part class`. Importing a part again updates it.
- Pins are named by EasyEDA's pin names; their numbers connect them to the pads, as in
  the KiCad import.

Downloaded parts are kept in the `lcsc` folder of the library cache folder
(**Settings → Libraries → Library cache folder**), by default
`~/Library/Application Support/pcb-designer/library-cache/lcsc/` on macOS. EasyEDA's library asks
to be named as the source with its copyright notice kept; imported items carry both
(below).

## Where parts come from

Parts, symbols and footprints imported from another library ([KiCad's](kicad.md#kicad-libraries),
[LCSC](#lcsc-parts))
keep where they came from: the source, their name there, links and the source's licence
or copyright notice. It shows in a **Source** section of the part form and of a symbol's
or footprint's Properties (the notice under **Licence**), and in the Parts panel's preview.
It stays with copies and can't be edited, as the sources ask; parts you make have none.

## Part editors

Symbols and footprints open in their own editor tabs; parts in a form (units, pins to pads
per footprint variant, fields, category, simulation model).

The symbol and footprint editors draw lines (**D**), rectangles (**⇧B**), circles (**C**),
arcs (**⇧C**: click the centre, the start, then the end follows the pointer; **/** goes
round the other way) and polygons (**G**: click the corners, close on the first or last
one), plus pins or pads (**P**) and texts (**T**). R rotates by 90°; in the footprint
editor Shift+R rotates by 45°, and a pad's **Rotation** takes any angle (symbols stay at
quarter turns). Outlines are solid or dashed (set the
dash and gap lengths in the Properties panel; filled shapes are solid), and rectangles
can have rounded corners (**Corner radius**). Drawing snaps to the grid and to pins,
pads and corners ([Snapping](editing.md#snapping): Alt the grid only, Shift the fine
grid, Ctrl nowhere). A selected drawing has the same handles as
board drawings ([Editing outlines](editing.md#editing-outlines)).

**Create array…** (⇧⌘D, right-click or Edit menu) copies the one selected pad or pin: in a
line, two rows (SOIC, DIP; numbered counterclockwise), a grid (BGA; rows A, B, … without I,
O, Q, S, X, Z) or four sides (QFP, QFN; the end pads turned by 90°). The selected pad is
the first and numbers go on from its own. The settings are in the Properties panel and
the copies show on the canvas while you set them up; Enter (or Create) makes them, Esc
cancels. Names that are taken already are listed: pads keep them, pins get the next free
name (a symbol's pin names are unique). Pins make lines only.

**Pins and pads.** A symbol's pins have names only, unique within the symbol (EN, GND,
or 1 and 2 on a resistor). The numbers come from the footprint: in the part form, each
footprint variant connects its pads to the pins (one pin may have several pads, such as
GND), and a placed component shows, along each pin, the pads its variant connects to it.
So a part with several packages shows the right pad numbers for the one chosen. The
symbol editor shows no pad numbers, since a symbol can serve several footprints. A pin's
Properties have **Show pin name** and **Show pad name** (both on for a new pin), e.g. to
hide the names on a logic gate. **Map by name** in the part form connects each pad to the
pin of its name; a pad stays unconnected when no pin or several pins (A on each gate of a
74HC00) have its name, and the form lists those pads.

The footprint editor shows each pad's solder mask opening and paste on the Solder mask and
Paste layers. In a pad's Properties, the **Solder mask** and **Solder paste** checkboxes turn
the openings off, and **Mask margin** and **Paste margin** override the board's rule for
this pad (they show the rule until you type; **Rule** goes back to it). In the Project
Library the project's rules apply, elsewhere the defaults; board rules apply when the part is placed.

Agents can make parts too, e.g. from a datasheet: see [Agents](agents.md#library-tools).
