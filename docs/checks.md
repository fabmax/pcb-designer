# Design checks (ERC and DRC)

The schematic is checked as you edit (ERC); the board's design rules when you press
**Run DRC**. Findings are listed in the Messages panel (⌘3), errors before warnings, with a
tab each for the schematic, the board, the libraries and the simulation. Errors and
warnings are marked on the canvas, on the **ERC markers** layer of the schematic and the
**DRC markers** layer of the board: hide them in the layer menu to turn the markers off
(prints leave them out). Findings are grouped by rule ("Unconnected pin (4)",
"Unrouted (20)"); click a group's title to collapse it. Click a message to show its objects.

After an edit, DRC findings you've fixed (a connection routed, a track moved clear)
disappear on their own, with their markers. New problems wait for the next **Run DRC**,
so work in progress doesn't collect markers; until then the report says "board changed
since".

- **Severities:** each rule is an error, a warning or ignored: ERC rules and the pin
  conflict matrix (which pin kinds may share a net) in the Schematic setup panel (⌘8),
  DRC rules in Board setup (⌘6). Click a matrix cell to cycle it.
- **Ignoring findings:** tick a finding's checkbox in the **Ignore** column to exclude
  it: it stays in its group, dimmed, and no longer counts or shows on the canvas. A
  group's checkbox ignores (or includes again) all of its findings. Ignored findings are
  saved with the project and follow the objects when they move. Ones that match nothing
  any more are counted below the list; **Forget them** clears those.
- **Power flags** (⇧P): a power input fed from a connector or another passive pin needs a
  power source. Put a power flag on its net (on a wire or a pin) to say the net is
  powered.
- **Unconnected pins:** mark pins left open on purpose with a no-connect flag (Q).
- **Unplaced units:** a unit of a part with several units that isn't on the schematic. An
  error when it has power pins (the chip would get no power), else a warning. Right-click
  a placed unit → **Place remaining units**.

DRC also checks drawings, images and texts on copper and silkscreen (warnings by
default):

- **Line width:** lines, outlines and the narrowest part of filled shapes and images must
  be at least the minimum silkscreen width (Board setup, 0.15 mm by default) on
  silkscreen, and the minimum track width on copper. Lines of width 0 are 0.1 mm wide.
  Sharp points of images are measured too: a very pointed tip is reported as thin.
- **Text height:** texts and footprint reference and value texts on copper and
  silkscreen must be at least the minimum text height (0.8 mm by default). Small texts
  print better in bold.

DRC also finds what is left over after rerouting (warnings by default). Delete it, or
exclude the finding if it's there on purpose (a test point):

- **Dangling via:** a via connected on one layer only.
- **Loose track end:** a track with an end that touches nothing; the marker is at that end.

Tracks, vias, pads and zone fills count as connections. Copper that touches no pad at all is
reported as **Unconnected copper** instead.

While routing, the design rules are checked as you draw: see
[PCB → Routing](pcb.md#routing). DRC also flags copper whose net no longer matches the
schematic, and images that can't be drawn (their SVG is missing or broken, or nothing in it
is dark): they'd be missing from the Gerber files. The Gerber export refills zones and runs DRC first; violations are reported but
don't stop the export.
