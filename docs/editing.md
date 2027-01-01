# Editing

What works the same way in the schematic, on the board and, where it applies, in the
part editors.

## Navigating

Drag with the middle or right button (or scroll with two fingers on a trackpad) to pan;
the wheel or a pinch zooms around the pointer, and V or a middle double-click fits the
view. When the pointer reaches the edge of the view during a pan drag, it reappears at
the opposite edge, so one drag can pan any distance. (On Wayland, which doesn't let
apps move the pointer, the pan stops at the edge instead.)

## Snapping

Tools and drags snap to what's near the pointer (pins, wire ends, pads, track ends,
corners, depending on the editor), else to the grid. Held keys change that while you
place, draw, route, measure or drag:

| Hold | Snaps to |
| --- | --- |
| nothing | objects near the pointer, else the grid |
| Shift | objects, else the fine grid |
| Alt (Option) | the grid only (also when **Snap to grid** is off) |
| Shift+Alt | the fine grid only |
| Ctrl (Control) | nothing: the point is exactly where the pointer is |

The grid menu (bottom left of each editor) sets both grid sizes: the grid you usually
work on, and a finer one for tight spots. The bottom right shows the grid in effect. On
Windows and Linux, Ctrl is also the key for shortcuts and Ctrl+click toggles the
selection; while a tool is active or something is dragged it's only about snapping.

## Drawing wires and tracks

The Wire, Bus and Route tools draw one leg per click. Each leg bends once: the first part
follows the way the pointer leaves the start point (horizontal or vertical, or straight or
diagonal at 45°); move back to the start to choose again, or press **/** to flip it. The
tool settings fix it if you prefer.

Corner styles (tool settings, or Shift+Space to cycle): 90°, 45° and free angle for wires
and buses; 45°, 90°, arc 45° and arc 90° for tracks (the arc styles round the corner as
widely as the legs allow).

**Backspace** (or Delete) takes back what you drew last, and you go on from there: first
the part after the leg's corner, then the part before it, then the leg before that, up to
the start. A leg that Route led round something else than its corner goes at once. The
drawing tools work the same: Backspace takes back the last corner of a zone, keepout,
cutout or polygon, and the last line of a line chain. If something else was edited since
(by an agent, say), undo that first.

Routing has more to it (design rules, vias, push and shove): see
[PCB](pcb.md#routing).

Schematic wires and buses, and tracks on the board, tidy themselves after every edit:

- A wire ending on another wire's middle, or a junction, pin, power port or power
  flag on a wire, splits that wire there, so each piece ends where something connects.
  Net labels leave the wire whole. On the board, a track ending
  on another track's centre line (on the same layer), or a via on it, splits that track.
- Wires in a straight line that meet end to end, with nothing else at the joint (no other
  wire, pin, label, power flag or junction), become one wire. Tracks do too when they have the same
  width and lock and no pad or via is at the joint; arcs stay as they are.
- A wire drawn on top of another one merges with it into a single wire, and so does a
  track of the same width on top of another; a wider or narrower one stays.

## Selecting and dragging

Click selects, Shift+click adds to the selection and Cmd+click (Ctrl elsewhere) toggles.
Dragging from empty space draws a box that selects what lies entirely inside it; hold
Alt (Option) while dragging to select everything the box touches. With Shift or Cmd the
box adds to the selection. What the box will select shows as selected while you drag.
A box never selects a part's reference or value text, so you can box several parts and
change their properties together. The texts still move with their symbol or footprint;
click one to select just the text.

Where objects lie on top of each other (a via on a track, tracks crossing on different
layers, a wire over a symbol), a click selects the topmost. Click the same spot again to
select the next one, and so on round all of them; the status bar says how many there
are. A drag from there then moves the one you picked. Or hold the button still for half a
second: a list of everything under the pointer opens. Hovering an entry highlights it, and
a click selects it.

The schematic and the board share one selection. Selecting parts on one side selects
their footprints or symbols on the other (replacing what was selected there); a wire,
label or junction selects its net's tracks and vias, and a track or via its net's wires,
labels and junctions. The selected nets are highlighted on the board, pads included.
Clearing the selection on either side clears it on both.

With several parts selected, the **Arrange** buttons in Properties line them up: in a row
or a column (through the middle one of them), or evenly spaced across or down (between the
two outermost, which stay). They go by the parts' positions, not their sizes, so parts that
are above each other end up on the same spot in a row. Wires and tracks stay attached, and
symbols are spaced in steps of the 1.27 mm grid. If wires end up on each other and join two
nets, the status bar says so: undo, or move the wires apart.

With several objects selected, Properties shows **Shared properties**: the ones all of
them have. Box some resistors and give them all another value or footprint, hide their
value texts, or change the width and layer of several tracks. A change sets it on all of
them (one undo step); *mixed* means their values differ. Different parts (a resistor and
a capacitor) offer the footprints that have the same name in all of them. With other
objects such as wires selected too, what the parts share is under **Parts** and changes
only the parts. Left out are positions (one position would stack the objects on top of
each other), references and sheet names, which are unique.
Simulation settings are shared by parts with the same kind of model.

The symbol and footprint editors do the same for the selected pins, pads, drawings and
texts: everything but names, positions and a drawing's points is shared. The width and
height of pads are set one by one, so pads of different lengths can get the same width.

Zones, keepouts and filled board drawings are areas: drag one by its outline to move it.
Inside an area a click selects it, but a drag draws a selection box, so you can box
select on top of a zone. A zone is only there where its copper is: a click where the fill
leaves the board bare (or inside a zone that isn't filled) doesn't select it, one on its
outline always does.

To move an area together with other objects, click its outline with Shift, or start with
its outline: a drag from inside it then moves them all. An area clicked inside doesn't
join other objects: it is deselected when you add something with Shift or Cmd, and a
Shift-click inside it adds nothing. A box with Alt takes an area only when it
crosses its outline (or encloses it), not when it lies entirely inside it.

Dragging keeps things connected, in the schematic and on the board:

- Wires attached to a moved symbol follow it, and horizontal and vertical wires stay so.
  A wire end that sat on something that stays put (a pin, a label, a branch) stays there,
  with a short wire joining it.
- A single horizontal or vertical wire segment only moves across itself, and its
  neighbours stretch.
- On the board, tracks follow a moved footprint or via, and a dragged track segment moves
  across itself; track ends slide along the next track to keep 45° and 90° corners.
  A neighbour that gets too short disappears, and comes back when the drag needs it again.
  The drag snaps to where it is gone once it would be shorter than half a grid step (hold
  Alt for the grid only, Ctrl for no snapping).
- A loose end of a wire, bus or track (nothing attached to it) can be dragged along its
  line, which makes it longer or shorter: a handle shows at the end when the pointer is on
  it. It snaps to the grid and to what it can connect to on its way (pins, wires and labels;
  on the board copper of its net). Drawn back to its other end, the segment disappears; a
  label on a wire stops it, so the label stays attached.
- A dragged track segment or end doesn't go across other nets' tracks, pads and vias: where there's
  no room at the pointer, it stays at the clearance before them. Past something it can get
  round (a via), it goes on where there's room again. Hold Alt or Ctrl to drag it across
  anyway. In the Route tool's Shove mode, tracks in the way are pushed aside instead
  ([Drag with shove](pcb.md#drag-with-shove)).
- Wires a drag leaves end to end in a straight line become one, and a wire dropped onto
  another one's middle splits it.
- Esc cancels a drag.

Double-click a wire to select its whole run up to branches and pins, or a track up to
pads, vias and branches. Triple-click to select everything connected to it: through
branches and tees (and, for wires, junctions), still stopping at pins, bus entries and
sheet pins, or at pads and vias for tracks. With ⇧ or ⌘ either is added to the
selection.

To tidy up existing wires, buses or tracks, pick the **Tidy up** tool (**⇧S**, or the
wand button in the tool bar):

- Hovering previews the change live: proposed paths show in accent blue and any stubs or
  loops that will be removed show in dashed red with an `×` (already-clean runs stay
  quiet). Click once to apply it.
- Drag a box over several runs (hold Alt to include runs touching the box). Letting go
  doesn't change anything yet: the proposal stays on screen and a hint at the bottom says
  how many runs are taken. Click a run to leave it out (it turns grey and dashed) or to
  take it back in; changes that touch each other (a stub and the run it hangs on) go
  together. **Enter** applies the rest in one undo step. **Esc** cancels the review,
  as does pressing on empty canvas (which starts a new click or box). Esc again returns to
  Select. A box over runs that are already clean changes nothing. A box over very many
  runs (more than 128 segments) is too much to preview: a dialog asks whether to tidy
  them all up anyway; undo brings everything back.
- Its tool settings in **Properties** control what else it does. **Remove stubs** deletes
  dead-end branch stubs (stubs reaching into a same-net copper zone are kept), **Remove
  loops** deletes redundant parallel bypass paths; both are off by default, so nothing is
  deleted unless you ask. **Chamfer 90° corners** (on by default) cuts the board's square
  corners at 45°.
- Knots and unnecessary bends are unwound, off-angle segments are aligned (to 90° on the
  1.27 mm grid with axial pin exits in the schematic, and 45°/90° on the board),
  off-centre pad or via entries snap to the pad centre, rectangular SMD pads keep a
  straight exit past the pad edge, and square board corners are chamfered to 45° while
  matching parallel bus spacing and keeping clearances intact. Everything connected stays
  attached and no design rule is broken.
- **Edit → Tidy up connection** (also in the right-click menu when wires or tracks are
  selected) applies the same options to the current selection—selecting a whole parallel
  bus tidies its tracks together from the inside out.

Right-click the canvas for a menu with the common actions.

## Copy and paste

⌘C / ⌘X / ⌘V (Ctrl on Windows and Linux) copy, cut and paste the selection; ⌘D duplicates
it without touching the clipboard. A paste follows the pointer (R rotates, X mirrors)
until you click; Esc cancels it.

Text selected in a panel (drag over it, e.g. in a chat) goes first: ⌘C copies that text until
you click somewhere else.

- **Schematic:** symbols, wires, buses, labels, texts, sheet symbols; across sheets, and
  into other projects and app instances, since clips carry their parts. A copied sheet
  symbol copies its whole sheet with its sub-sheets, as an independent copy named amp2,
  amp3, …; their components get new references.
- **Board:** tracks, vias, zones, keepouts, graphics, texts, and board parts such as
  mounting holes; they keep their layers. Footprints of schematic parts aren't copied on
  the board: copy their symbols in the schematic.
- **Symbol and footprint editors:** pins, pads, graphics, texts; pins and pads get the
  next free numbers.

Pasted components get the next free reference unless theirs is free (after a cut). Clips
are JSON text on the system clipboard (clips of older versions are refused).

## Texts

The Text tool (**T**) places a free text: click where it goes and
type. Its size, alignment and rotation (R) are in the tool settings; on the board also its
layer (Top Silkscreen by default; F switches the side) and weight (Bold by default, as thin
silkscreen doesn't fabricate well). Texts on copper have no net.

Double-click a text to edit it in place: free texts, labels, sheet names and reference and
value texts. Arrows, Home/End, ⌥ (Ctrl) for words, ⌘ for lines, ⇧ to select, ⌘A, the
clipboard, and clicks, drags and double-clicks on the text work as in a text field.
Shift+Enter starts a new line in a free text, Enter finishes as one undo step, Esc
cancels, and clicking elsewhere or switching tools finishes too (with the Text tool, the
click after that places the next text). An emptied free text is
deleted; labels and references can't be empty, and a reference already used is refused.
Properties edits free texts in a multi-line field. Footprint texts stay upright, in the
Gerber files too.

Texts are set in [JetBrains Mono](https://www.jetbrains.com/lp/mono/) (Regular and Bold).
The text size is the height of capitals; KiCad imports keep their sizes but not their
exact widths (KiCad's own font differs). In the Gerber files texts are filled regions.

### Reference and value texts

Reference and value texts belong to each symbol in the schematic and each footprint on the
board. Click one to select it; then drag it away, or R turns it. Dragging a text that isn't
selected moves its symbol or footprint, so a small part can be grabbed by its label. A text
moves (and on the board flips) with its owner, which is highlighted with a line to the text while it is selected. They
stay upright whatever the owner's rotation. Properties sets the size, offset and rotation
(and on the board the layer), hides it, and **Reset to library position** puts it back
(the owner's Properties have a visibility checkbox per text). Giving a part another
footprint puts its texts on the board where that footprint has them (hidden ones stay
hidden); other library changes don't move placed texts.

## Editing outlines

Select one zone, keepout or board drawing (or a drawing in a part editor) to edit its
corners on the canvas:

- Drag a corner, drag an edge's midpoint to add a corner, and Delete (or double-click) a
  corner under the pointer to remove it.
- Corners snap to pads, track ends and other corners, then to where the edges next to
  them run at 0°, 45° or 90°, then to the grid ([Snapping](#snapping): Alt the grid
  only, Ctrl freely).
- A rectangle (like the board outline) resizes by its corners and edges; right-click →
  **Convert to polygon** makes its corners editable one by one.
- A circle has a radius handle; an arc has its two ends (they slide round the circle) and
  a midpoint that changes the radius keeping the ends in place.

For exact numbers, type them into Properties: a rectangle (the board outline too) has a
**Size** (width and height between the middles of its lines; the lower left corner stays),
circles and arcs a **Radius**, and arcs a **Start angle** (counterclockwise from the right)
and an **Arc angle** (how far they go round). These can be set on several drawings at once.
Lines and rectangles also show their **Start** and **End**, circles and arcs their
**Center**.

## Measuring

The layout editors (PCB, the part editor's footprint, the Gerber tab) have a Measure tool
(ruler button, **M**): click a start point, the ruler follows the pointer with its length,
ΔX, ΔY and angle in the current unit, a second click pins it, the next click starts a new
one. Ends snap to pad and via centres, track ends and corners (in the Gerber tab: flash
centres and line ends), from anywhere inside a pad, via or flash to its centre, else to
the grid; Alt takes the grid only and Ctrl a free point ([Snapping](#snapping)). ⌘C (Ctrl+C) copies the reading as text. Esc clears
the measurement, a second Esc returns to Select.

On the board, **E** (or Tool settings) switches the Measure tool to clearances: click two
objects (copper on the active layer, a drill hole or the board edge) and it shows the gap
between their edges, with the clearance the design rules ask for; a gap below it is drawn
in the warning colour.

## Undo

Every edit is one undo step (⌘Z, ⇧⌘Z), whether you made it or an
[agent](agents.md) did. Edits of the Project Library share the project's undo history;
edits of other libraries are undone in the library's tab.
