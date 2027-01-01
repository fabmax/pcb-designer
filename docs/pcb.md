# PCB

The board follows the schematic: components placed in the schematic get their footprints
on the board (new ones in the staging area to the right of it, in rows about 100 mm
wide, spaced by their size), and their pads take the nets the schematic gives them. Board edits never change connectivity. Copper whose net no longer
fits the schematic is flagged, never deleted.

The layer menu (the layers button at the bottom left) shows and hides layers. Solder
mask, paste and the fabrication layers (part body outlines and other drawings for
assembly, not made on the board) start hidden.

The active copper layer picker at the top left (or **L** to cycle, **Page Up** for the top
and **Page Down** for the bottom layer) draws the active
copper layer and its side's technical layers (silkscreen, fabrication, courtyard, solder
mask and paste) on top. The three buttons next to it choose how the other layers show;
the project remembers the choice, and **⇧H** cycles through them:

- **All layers**: every layer at full strength.
- **Fade the other layers** (the default): the other copper layers and the other side
  are faded, so they stay visible without getting in the way.
- **Only the active layer**: the other copper layers and the other side are hidden and
  can't be clicked or selected. Switching the active layer swaps which side is shown.

Pad names and net names fade and hide with their pads.

## Tools

| Tool | Key |
| --- | --- |
| Select | S |
| Find and place a part ([Parts panel](libraries.md#the-parts-panel)) | A |
| Route | X |
| Via | V |
| Board outline | O |
| Zone | Z |
| Fill zones, clear fills | ⇧Z |
| Keepout | K |
| Text | T |
| Draw: line, rectangle, circle, arc, polygon | D, ⇧B, C, ⇧C, G |
| Image | – |
| Measure, clearance | M, E |

R rotates by 90°, Shift+R by 45°; F flips a footprint to the other side; L switches the
routing layer. Any other angle is typed into **Rotation** in the Properties panel (its
menu offers the multiples of 45°). All keys can be changed in **Settings → Keymap**.

The drawing tools (the Draw button in the tool bar) draw lines, rectangles, circles, arcs
and polygons on the Top Silkscreen, or on the layer chosen in the Properties panel. They
are clicked like in the schematic ([Drawings](schematic.md#drawings)); F puts the next
ones on the other side. Points snap to pad and via centres, track ends and the corners of
other drawings, else to the grid ([Snapping](editing.md#snapping)). Rectangles, circles and polygons can be **Filled**;
outlines are **Solid** or **Dashed**, with the **Dash** and **Gap** lengths in the
current unit (a dash's length includes its round ends, and the Gerber files have exactly
these dashes). Layer, fill, style and size can be changed afterwards in Properties, as can
a text's layer. To give the board an exact size, select its outline and type the **Size**
there ([Editing outlines](editing.md#editing-outlines)). Drawings and texts on copper have no net and connect nothing: zone fills,
tracks and the router keep the clearance from them as from copper of another net, and DRC
checks it (a text by its box).

Texts on bottom layers (Bottom Copper, Bottom Silkscreen, …), part labels included, are
shown mirrored: they read from below, the way they will be on the board and in the
Gerber files.

The Image tool (the picture button) places an SVG file, a logo say, on the Top Silkscreen
or the layer chosen in Properties, copper included (without a net; other copper keeps
its clearance from the image's whole box). It works like the
schematic's ([Images](schematic.md#images)): the image's dark parts are drawn, light ones
cut out of them, **Invert** swaps the two. F puts the next one on the other side,
mirrored so that it reads from there. The Gerber files and the KiCad export have exactly
the shapes shown. An image that can't be drawn (its file is missing, or nothing in it is
dark) shows as a crossed box, and DRC reports it.

## Board parts

Board parts (mounting holes, logos, fiducials) have no symbol. **Place on board** in the
Project panel (or A and the Parts panel) places them on the PCB, where R rotates and F
flips the side; Delete removes them there. Their pads have no net, so copper of a net
touching one is a short. See [Libraries](libraries.md#board-parts).

## Routing

The Route tool draws tracks leg by leg like wires (see
[Drawing wires and tracks](editing.md#drawing-wires-and-tracks)). **Backspace** (or
Delete) takes back the last leg, with its via and what it pushed aside, and you go on
from there; again for the leg before it, up to the track's start. **⌘+mouse wheel**
(Ctrl+wheel on Windows and Linux) changes its track width, also in the middle of a track:
the leg being drawn follows at once, and a note by the pointer shows the new width. The
steps are 0.05 mm below 0.5 mm, 0.1 mm up to 2 mm and 0.25 mm above, from the board's
minimum track width up to 10 mm. Dragging the Width field in the tool settings takes the
same steps; typing a width there takes any value. Under the field, **Use net class width**
(on by default) gives each track its net's class width instead, and the field shows the
width being laid; changing the width with the wheel turns it off. The **Tidy up** tool
(**⇧S**; or **Edit → Tidy up connection** on a selection) cleans up existing tracks on a
single click or across a dragged box (which you review and confirm with Enter, leaving out
runs you don't want). It keeps orthogonal SMD pad exits, parallel bus spacing and
clearances intact; options in Properties chamfer 90° corners (on by default) and remove
dangling stubs and redundant loops (off by default). **Edit → Round track corners** rounds
the corners between the selected tracks with the Route tool's corner radius.

### Net classes

Net classes (Board setup → Net classes) give nets their own clearance, track width and via
size; values left at *default* are the board's (the Default class). A class lists its nets
by name or by pattern (`GND, +*V`, `/USB_D?`); a name beats a pattern, else the first class
matching wins. The Nets panel shows each net's class, and its context menu puts a net into
one. New tracks and vias take their net's class sizes (the Route tool's tracks while its
**Use net class width** is on), and copper keeps the larger clearance of the two classes in routing checks, zone
fills and DRC. KiCad imports keep their net classes.

### Modes: walk around, shove, highlight

The Route tool has three modes (Tool settings, or **Shift+M** to cycle):

- **Walk around** (the default): the leg goes round obstacles on the shorter side; nothing
  moves.
- **Shove**: tracks and vias of other nets that the new leg comes too close
  to move aside, live while the pointer moves, just far enough for the clearance of the
  two nets. What they hit is pushed in turn. Pushed tracks keep their ends on their pads
  and vias and get tidy 45° corners where they were pushed; their other bends stay. Moving the pointer back lets them spring back; only
  the click commits, and one click (the leg and everything it pushed) is one undo step.
  What can't move (pads, keepouts, the board edge, arcs, locked tracks and vias) the leg
  goes round. When pushing gets stuck, the leg hugs what it was pushing and pushes the
  rest.
- **Highlight collisions**: a leg that breaks the design rules is drawn in the warning
  colour with a marker where it clashes, the status bar says why, and the click is refused.

In Shove and Walk around modes, a leg that can't get to the pointer because it is too close
to something the leg goes round runs beside that, at the clearance, to the closest place
with room: to lay a track tightly along another one in Walk around mode, move the pointer
along that one. Elsewhere (the board edge, tracks that can't be pushed further) the leg
stops at the furthest point that works. The marker shows where it ends, the status bar
says what's in the way, and a click adds the leg up to there. In
every mode, a double click adds a refused leg or via as drawn anyway, and **Allow violations** in the tool settings always does in Highlight
mode; DRC then flags it. To go straight through what's in the way, switch to Highlight
mode (Shift+M).

The rules checked while routing and placing vias: clearance to other nets' pads, tracks
and vias, to non-plated holes (mounting holes, pegs), keepouts and the board edge (outline
and cutouts). The board edge has a distance of its own, **Edge clearance** in Board setup
(0.5 mm by default). DRC checks all of these too.

### Drag with shove

In Shove mode, dragging tracks and vias (only those, no footprints) with the Select tool
pushes other nets' tracks and vias out of the way the same way, and they spring back as the
drag retreats; a drag that can't push further stops at the obstacle. In the other modes, a
dragged track segment stops at the clearance to what's in its way (Alt or Ctrl drags it
across).

### Locked tracks and vias

A track or via with **Locked** set in Properties (KiCad imports keep theirs) is never
pushed: the router treats it like a pad. You can still move it by hand.

### Vias and layer changes

**V** or **L** while routing switches the layer with a via, **Page Up** and **Page Down** go
straight to the top and bottom layer with one. **Via at** in the tool settings (or
**Shift+A** to cycle, also with the via already on the leg) says where. The leg shows the
via there, and the click places both; L again picks the next layer, or none, and Esc
removes the via:

- **At the pointer** (the default): the leg being drawn gets a via at its end that follows
  the pointer (shoving in Shove mode), and the track goes on on the new layer.
- **At the corner**: where the two parts of the leg being drawn meet. The part after it runs
  on the new layer, where the pointer also snaps to copper. A leg without a corner gets the via at the pointer.
- **At the start** of the leg being drawn: all of the leg runs on the new layer. Where a via
  or through-hole pad joins the layers already, no via is added.

A click with the pointer still on the leg's start places just the via there, and the track
goes on from it on the new layer.

On boards with inner layers, vias can be blind or buried: From/To layers in the Via tool
and in a via's properties, and **Via span** (through, or just the two layers) for the vias
L adds.

## Zones and keepouts

The Zone tool (**Z**) draws a copper zone corner by corner (click the first or last corner
again to close it). Choose its net in the tool settings: it's GND unless you pick another (or
the first net on a board without GND). Zones fill around other nets and non-plated holes with the clearance, stay the edge clearance
away from the board edge, and refill on every change. They leave out copper thinner than the zone's **Min. width** (the design rules'
**Min. track width** unless you set another, 0 for no limit), so no sliver seems to connect
two areas; thermal spokes you set thinner stay. In
Properties, choose how pads of the zone's net connect (thermal reliefs, reliefs for
through-hole pads only, solid, or not at all), override the clearance, minimum width and thermal sizes,
and choose which unconnected islands are removed (always, never, or below an area). An
empty net makes isolated copper. Zones can have holes that only that zone leaves empty.
A zone stays on its net when the net is renamed in the schematic (a label gets another
name): it remembers one of the net's pads. Zones drawn with an earlier version get that
the next time their net is set; until then a rename leaves them without a net, which
the design rule check reports.

Zones refill after every edit as long as that is quick. When filling the board's zones
takes longer than 50 ms, an edit clears the fills instead, and they wait for **Fill zones**:
in the board's header, in a zone's Properties, or **Shift+Z** (again to clear them). Editing
a zone itself fills it once, to show the result. With **Fill** set to **Manual** in its
Properties, a zone always waits, whatever it takes: useful while routing. Until zones are
filled, the routing status counts the pads and vias of their net inside them as
connected. The design rule check and the Gerber and KiCad exports always work with all
zones filled.

The Keepout tool (**K**) draws an area, on all copper layers or one, that zone fills leave
out. DRC reports tracks, vias, pads and, if enabled, footprint courtyards inside it.
Properties set what it keeps out and its layers.

The Cutout tool (tool bar, no default key) cuts a polygon out of a zone or keepout: start
inside it on the active layer and click the corners. Inside, the cutout becomes a hole
(merged with holes it overlaps); across the edge, it trims the outline. A cut that would
split the area in two is refused.

Zone, keepout and outline corners are edited on the canvas: see
[Editing outlines](editing.md#editing-outlines).

## Board setup

The Board setup panel (⌘6) holds the design rules and DRC severities, net classes, solder
mask expansion and paste margin, the minimum silkscreen width and text height, the stack-up (thickness, copper in µm or oz, surface
finish, mask and silkscreen colours) and the layout of the assembly files (see
[Manufacturing files](manufacturing.md)).

## Checking and output

- **Run DRC** checks the design rules: see [Design checks](checks.md).
- **File → Export Gerber files** (⇧⌘E): see [Manufacturing files](manufacturing.md).
