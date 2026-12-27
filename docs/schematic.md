# Schematic

The schematic editor draws the circuit. Every change shows up on the board right away:
sync runs one way, schematic → board (see [PCB](pcb.md)).

## Tools

| Tool | Key |
| --- | --- |
| Select | S |
| Find and place a part ([Parts panel](libraries.md#the-parts-panel)) | P |
| Wire | W |
| Bus, bus entry | B, E |
| Power port | ⌘P |
| Labels and flags: label, no-connect flag, power flag | L, Q, ⇧P |
| Junction | J |
| Text | T |
| Draw: line, rectangle, circle, arc, polygon | D, ⇧B, C, A, G |
| Image ([Images](#images)) | – |
| Probe ([Simulation](simulation.md)) | O |

R rotates and X mirrors what's selected or being placed; Esc cancels. All keys can be
changed in **Settings → Keymap**.

### Drawings

The drawing tools (the Draw button in the tool bar, see [Tool bars](user-interface.md#tool-bars))
draw lines, rectangles, circles, arcs and polygons on the sheet in the frame's colour, to
group parts of a circuit or point something out. They connect nothing.

- **Line:** click the points one after the other; click the last one again or press Esc
  to finish.
- **Rectangle:** click two opposite corners. A **Corner radius** above 0 rounds its
  corners (at most half the shorter edge: more makes the short sides round). **Circle:** the centre, then a point on it.
- **Arc:** the centre, the start, then the end follows the pointer; **/** goes round the
  other way.
- **Polygon:** click the corners; click the first or last again to close it.

In the Properties panel, set the width, whether rectangles, circles and polygons are
**Filled**, and the line style of the outline: **Solid** or **Dashed**, with the length
of each **Dash** and the **Gap** between dashes in the current unit (mm, mil or in). A
dash's length includes its round ends; round a closed shape the gaps stretch a little so
that the pattern meets itself evenly. Filled shapes are solid. A selected drawing shows
the same settings in Properties, with its size, radius or angles, and its corners can be
dragged ([Editing outlines](editing.md#editing-outlines)).

### Images

The Image tool (the picture button at the foot of the tool bar) places an SVG file, a
logo say, on the sheet. It asks for the file first, then follows the pointer: click where
its centre goes (R rotates, X mirrors), again for more copies, Esc to finish. It's drawn
in one colour, the frame's: its dark parts (darker than mid grey), with light parts cut
out of them. Properties sets its position, width and height (they keep the image's
proportions), rotation, **Mirrored** and **Invert** (draws the light parts instead); drag
a corner to resize it.

The SVG is read as shapes: fills, strokes (dashed too), clip paths, gradients (by their
average colour); transparent paint (more than half) leaves no mark, and what lies outside
the SVG's page is cut off. Texts (convert them to paths in your drawing program first),
embedded bitmaps, masks and filters are left out: Properties says so. The project keeps
the file in its `images/` folder; copies share it, and a copy pasted into another project
takes it along.

## Sheets

Sheets are hierarchical: the Schematic node in the
[Project panel](libraries.md#the-project-panel) is the root sheet, with its sub-sheets
nested below it.

- **New sheet…** (+ button, or **New sub-sheet…** on a sheet) asks for a name; then the
  new sheet's symbol follows the cursor on its parent sheet until you click.
- Double-click a sheet symbol (or the sheet in the tree) to open the sheet in its own tab.
- Rename or delete sheets with right-click; deleting takes everything on the sheet and
  its sub-sheets along (after asking). In the tree you can drag a sub-sheet onto another
  sheet.
- Reference designators are unique across all sheets.
- Hierarchical labels on a sheet become pins of its symbol on the parent sheet (inputs on
  the left, the others on the right, in name order; the symbol grows to fit them); wire
  them there like component pins. Messages lists sheet pins left unwired.

### Pages and title block

Each sheet is drawn on a page with a frame: a zone grid and a title block. With nothing
selected, Properties shows the sheet's page (A5–A0, US and ANSI sizes, custom, or None for
no frame; landscape or portrait) and the project's title block (title, date, revision,
company and a comment), which every sheet's frame shows with its page number. The comment
field wraps in the panel; only its line breaks start new lines in the frame.

## Connections

- **Wires and buses:** the Wire and Bus tools draw one leg per click; see
  [Drawing wires and tracks](editing.md#drawing-wires-and-tracks).
- **Snapping:** wires only connect where their ends meet exactly, so the tools that
  connect (wire, bus, bus entry, label, power port and flag, junction, no-connect) snap
  to what's near the pointer, within a few screen pixels at any zoom: pin ends, wire
  ends, labels, junctions and sheet pins, else onto a wire under the pointer (buses for
  the bus tools), else to the grid. That makes pins off the grid easy to wire. Alt snaps
  to the grid only, Shift to the fine grid ([Snapping](editing.md#snapping)).
- **Labels:** local labels connect on their sheet only (nets are named `/Sheet/NAME`),
  global and power labels everywhere.
- **Power ports** (Power tool, ⌘P) show the usual power symbols: pick the glyph
  (bar, arrow, circle, ground bar, ground, signal ground, chassis, protective earth) in
  Properties (while the tool is active or the port selected), or leave it on Auto, which goes by the name: GND,
  AGND, … get a ground bar, EARTH the ground bars, CHASSIS and PE theirs, and supplies
  (+5V, VCC) an arrow. Ports and power flags are on the **Power symbols** layer of the
  layer menu, apart from the net labels.
- **Pins** connect only through wires; there are no hidden pins. Messages lists pins left
  unconnected; mark the ones open on purpose with a **no-connect flag** (tool bar, Q): an
  X on the pin end, which moves and is deleted with its symbol.
- **Power flags** (⇧P) say a net is powered; see [Design checks](checks.md).

## Moving objects to another sheet

**Move to sheet…** (Edit menu or the right-click menu; no default key, bind one in the
settings) moves the selected objects to another sheet you pick from a list. They keep
their identity (references, footprints and routing stay), take their reference and value
texts and no-connect flags along, and follow the pointer on the new sheet until you click
(Esc undoes the move). Wires you didn't select stay, so the status bar tells how many nets
were renamed by the move. A moved sheet symbol takes its sheet along as a sub-sheet of the
target.

## Components

- Place parts from the [Parts panel](libraries.md#the-parts-panel) (**P**).
- **Parts with several units** (a 74HC00's four gates and its power unit) are placed a
  unit per click. Stopped early, right-click a placed unit → **Place remaining units** to
  place the others, one per click; the tool returns to select after the last. Units not
  on the schematic are [checked](checks.md): one with power pins is an error, a spare
  gate a warning.
- **Footprint variants** can be switched in a symbol's Properties (and a footprint's on the
  board).
- **Parts without a footprint** (power flags, logos): components whose variant has the
  footprint "None (not on board)" stay in the schematic and its netlist but have no
  footprint on the board.
- **Do not populate** (Properties) keeps a component off the BOM and position files; the
  schematic crosses it out and both editors draw it faded.
- **Reference and value texts:** see [Editing](editing.md#reference-and-value-texts).

## Output

**File → Export schematic PDF**: see [Manufacturing files](manufacturing.md#schematic-pdf).
