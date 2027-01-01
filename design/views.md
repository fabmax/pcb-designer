# Views and editing (`view`)

What draws the model, how the pointer edits it, and the tools. The board's checks and the
router behind the Route tool are in [connectivity.md](connectivity.md).

## Drawing

- **Views:** `View` draws one schematic sheet or the board into a `Scene`
  incrementally; overlays (selection, hover, highlights, DRC markers) are separate
  items. A view is identified by `ViewId` (`Sheet(id)` or `Board`); `draw_object` skips
  objects of other sheets, so every path (apply, highlights, probes, previews) filters by
  sheet for free. An R*-tree does hit testing (thin beats body, small body beats large)
  and box selection. `ItemView` does the same for a single symbol or footprint.
- **A new object kind:** the matches that every kind passes through list all kinds (no
  `_ =>`), so the compiler names them: `View::draw_object`, `hits`, `Area::of`,
  `outline_segments` (`view.rs`), `handles::handles`, `describe`, and `multi.rs`'s
  `text_of` / `shape_of` (its property tables, `(Prop, Object)` pairs, stay
  open-ended).
- **`ViewSet`:** a window's views, one per sheet plus the board. `sync` adds or drops
  sheet views when sheets come and go (commands, undo); `view(core, id)` of a missing
  sheet returns an empty view. `LibraryDoc` wraps a `DocCore` whose project holds only a
  library (it has no views: `ItemView`s draw its items); the Project Library's
  `LibraryDoc` wraps the project's core itself (one undo history).
- **Library edits** redraw only their users (`View::users_of`): symbols depend on symbol,
  part and the component's footprint (pad names); footprints on footprint and part.
  Edits that don't change drawing (name, prefix…) redraw nothing.
- **Layer focus** (`LayerFocus`: All, Faded (default), Only; `ViewSet::set_layer_focus`,
  `PcbSettings::layer_focus`, saved per project in `Workspace::layer_focus`): with Faded,
  inactive copper layers (with their track net names) and the opposite side's technical
  layers (both sides when an inner layer is active) fade to `INACTIVE_COPPER_OPACITY`;
  with Only they get `opacity = 0`; All is the plain layer order at full strength.
  `LayerDesc::visible` stays the user's (Layers menu). The draw order is a stable sort of
  the scene's layers by rank (faded technical, faded copper and pad text, active copper
  with vias and holes, the active side's technical layers, the rest), so a new layer
  still draws, last. `View::rebuild` re-applies it. Hidden objects (Only) are left out of
  hit testing, box selection and net highlighting (`View::is_inactive_layer`; footprints
  on the hidden side unless they have through-hole pads); faded ones rank after active
  ones of the same hit bucket.
- **Pad text** goes to a layer per copper side (`PadText`: through-hole, top SMD, bottom
  SMD), for both the pad numbers and the zoomed-in pad net names, so it fades and hides
  with its pad. The side layers are `shown_with` the through-hole one, the menu's "Pad
  names". Pad numbers: 45% of the pad's smaller side, at most 70% of the footprint's
  `${REF}` text (1 mm without one: `pad_number_limit`), so exposed pads don't get
  numbers larger than the part's label. The footprint editor isn't capped (pads redraw
  one by one there; a cap from the reference text would go stale).
- **Net labels** (`net_labels.rs`, `View::update_net_labels`, called by the app every
  frame with the viewport): one overlay item drawn only for the area around the viewport
  (half a viewport more each side), from the view's R-tree, so a large board stays cheap.
  It's redrawn when the viewport leaves that area, the zoom crosses a 15% step, the board
  or its copper changes (`apply_objects`, `redraw_users`, `set_copper` and `rebuild` drop
  it) or a copper layer's or "Pad names"' visibility changes.
  - From 25 px/mm, straight tracks get their net along them (upright, 0.6 of the width,
    at least 8 px; at the middle and at fixed places either side, so labels don't swim
    as the view pans; not where the text would touch a pad on the layer). Each copper
    layer has its own label layer right above it, so higher copper covers a lower
    track's name.
  - From 50 px/mm the labels draw the pad numbers too (the static "Pad names" layer has
    `max_zoom`), with the net below the number on pads that have one, along the longer
    side, both shrunk to fit the pad.
  - The label layers aren't user layers (not in menus, prints or saved visibility).
    Highlights leave the pad numbers out (a copy would sit beside the labels').
- **The drawing frame** (`frame.rs`): paper edge, border with zone grid (zones divide the
  border evenly, about 50 mm each) and the title block (110 × 32 mm, close to KiCad's
  default so text KiCad users put in its comment area lands there here too). One scene
  item on the "Frame" layer, not in the R-tree (not selectable); redrawn on any sheet
  change, since it shows the title block, sheet names and the page count. Fit to view
  includes it (scene bounds).
- **Labels** are drawn KiCad style: local with a dot, global as an outline around the
  name, hierarchical as a small arrow before it; `LabelShape::points` says which ends
  are pointed. Label text goes through `Text::upright` (turned 180° with swapped
  alignment instead of upside down or reading downwards).
- **Highlights** leave out the fill layer and cover bodies with a translucent rectangle
  instead. A selected (or dragged) field draws its owner in the hover colour and a
  tether line from the owner's origin to the text (`View::draw_overlay`).
- **Selected tracks and vias** aren't drawn in the accent colour (blue, which reads as
  the bottom layer) but in their own, opaque and mixed strongly toward
  `selected_copper` (`style::selected_copper`; white in the dark theme, black in the light
  one, like `net_highlight`, which tints less: that's how a section stands out of its
  net). No rim: it made tracks look wider, and hard to align by eye.
- **Themes:** `style::Palette` (`DARK`, `LIGHT`), baked into scene instances. There is
  no palette "in effect": what draws is given a `style::Style` (a theme's palette with
  the layer colours changed for that theme) and nothing in `view` can read colours
  without one.
  - A `View` keeps its style (`View::styled`, `restyle`; `View::new` is the dark
    default), a `Painter` carries it (`p.style.pal()`, `board_layer_color`), an
    `ItemView` and a `GerberView` keep theirs.
  - The settings are a value too: `style::Styles` (the app's theme, the editors with
    their own, the layer colours), with `Styles::of(editor)` for a style and
    `forced(theme)` for a print. `ViewSet::restyle(core, &styles)` redraws the views whose
    style that changes, with their overlays (the sheets draw in the schematic editor's,
    the board in the PCB editor's; a light board in a dark app gets the light theme's
    layer colours); `ItemView::set_styles` is followed at the next `sync` (a symbol the
    schematic's, a footprint the PCB's; its drawn key is revision and style).
  - Colours of things that aren't drawn by a view are chosen where a style is at hand: a
    text placed by a tool gets its colour in `ViewSet::begin_new_text`, an item's in
    `ItemTextEdit::begin(…, style)`, net labels from the view.
  - The app keeps the settings in one place, `app/src/theme.rs` (`set_styles` from
    `styles_of(&settings)`; `style(editor)`, `styles()`), and names the editor wherever
    it needs a canvas colour; each window hands them to its `ViewSet` every frame (a
    comparison when nothing changed), item tabs to their `ItemView`. Only the chrome is
    ambient there, as egui's own style is: `theme::in_editor` draws widgets in an
    editor's theme (the simulation tab sets `theme::visuals()` on its `Ui` inside it;
    popups use the context's, the app's), and `chrome_style()` is that theme's style for
    canvas colours used in widgets (a plot's grid, a tree icon). `mcp::Host::styles`
    gives renders the shell's settings (the headless host's `styles` field).

## Selecting and dragging

- **`Interaction`:** click / Shift / Cmd select, box select, drag with snap of the
  grabbed reference point (one undo step; R rotates while dragging), `snap` toggle.
  Locked footprints don't move. A press becomes a drag when the *hand* moves the pointer
  4 points on screen (`PointerInput::screen`), not when the view shifts under it (a
  panel changing width); the drag then follows the hand's motion.
- **Box select:** inside, or touching with Alt; modifiers count at the release. What it
  would select is highlighted live, searched again only when the box changes.
  `View::select_rect` leaves out reference and value fields, so a box over parts gives a
  selection of parts to edit together (commands take the fields along anyway). A touching box takes areas and board drawings only
  where it meets their line (`outline_segments`), or when it encloses them.
- **Areas** (`view::Area`: zones, keepouts and filled board drawings) are hit on their
  outline like lines, inside (the polygon, minus holes) after everything else, and
  `Target::grips` says a drag from inside doesn't move them: the press then selects only
  on release, and a drag boxes unless the area is selected with other objects. Zones
  inside only where their fill is (`ZoneFill::contains`, in `ProjectTarget::hits`, which
  has the copper; `View::hits` takes the whole outline). An area selected by a click
  inside (`Interaction::inside`) goes when something joins the selection, and a Shift
  click inside adds none: on a poured board a click meant for nothing hits the zone, which
  would then move along with the parts unnoticed. Unfilled
  board drawings (the board outline) are hit on their line only (`view::stroke_dist`,
  shared with the part editors).
- **Reference and value texts** are dragged only once selected: `Target::drag_handle`
  gives their part for a drag on an unselected one (it replaces the selection, joins it
  with Shift, or moves the selection it is in). So a press on one selects only on release,
  like on an area.
- **Overlapping objects:** `Target::hits` lists everything under the pointer in hit
  order (`View::hits`, `ItemView::hits`; `hit` is its first, ties keep the R-tree's
  order; `Interaction::under` keeps it). A plain click within the tolerance of the last
  click that picked something (`last_click`) selects the next object under it (round and
  round), and there the pointer counts as on the picked object (hover, drag,
  right-click), not the topmost. Gotcha: a double or triple click's second press cycles
  too, so `clicked_on(n)` gives what the first press of the run hit (`presses`, the last
  three); double-click actions read it, not `hover`. A press held still for 0.5 s over
  two or more objects (`LONG_PRESS`, app) ends the press (`take_press`) and opens
  `PickMenu` (`app.rs`), named by `view::describe::name`; hovering an entry highlights
  it, `Interaction::pick` selects it and makes its point the last click. The status bar
  says "N objects here" over a stack (`hint::stacked`).
- **A drag replays itself:** each step retracts the previous one (`Target::retract` →
  `Editor::retract`: pops the open group without a redo entry) and runs the whole
  rotation (about the start anchor) and offset from the start. So what stays attached
  is decided by the geometry at drag start (passing over wires never picks them up),
  doglegs never pile up, and a drag equals one MCP `Move`. Carried pastes still move by
  steps (their group holds the paste). Esc retracts too. A step counts as refused only
  when an edit failed (`replay` returns false), not when nothing ran: back at the start
  there is nothing to replay. Gotcha: a step costs an undo plus a full move (~2 ms for a
  symbol with wires on a 10k sheet).
- **`keep_connected`:** the GUI sets it for every move, rotate, mirror and flip except
  carries; the commands default to false (MCP gets exact moves unless it asks).
- **Segments and chains:** `Target::drag_axis`: a single straight segment
  (horizontal/vertical wire, any straight track; 45° as a unit diagonal for whole grid
  steps) moves only across itself. `Target::drag_stops` (tracks; `track_band::drag_stops`,
  once at the drag's start) are offsets where a neighbouring section is gone:
  `drag_offset` takes one when the section would be shorter than half a grid step, at the
  pointer or at the grid position, unless the pointer is closer to the start. `Target::clear_offset` then takes it
  back to where there's room (`design/connectivity.md`, "Drag to the clearance");
  `Drag::asked` is the offset before that, so a still pointer costs nothing and pressing
  Alt counts as a change. A drag from a loose wire or track end (`Target::loose_end`, looked up
  while hovering; `Interaction::loose_end` tells the app to show the handle and cursor)
  moves only that end: the same drag with the axis turned across the track (`Drag::end`,
  `Target::end_stops`, `Target::stretch`), not when other objects are selected along with
  it. Wires (`loose_end::of_wire`): horizontal, vertical and 45° ones, with nothing at the
  end; labels don't cut wires (nor entries buses), so the end goes back to the first one at
  most (`LooseEnd::back`). An end with a label isn't loose: dragging the label stretches the
  wire. `Target::chain` + `Interaction::double_click`: wire
  and track chains (`query::wire_chain` / `track_chain`); `Target::connected` +
  `triple_click`: the same carried on through branches, tees and (wires) junctions,
  still stopping at pins, bus entries, sheet pins, pads and vias (`connected_wires` /
  `connected_tracks`; arcs join at their ends only). Both share
  `query::segments_through`. A double click can arrive while the second press is still
  pending (script input): it uses the press up. The third click of a triple click first
  selects the single hit, then `triple_click` runs.
- **Snapping keys** (`SnapKeys`, set by the app every frame from the modifiers via
  `canvas::snap_keys`, on `Interaction::keys`, `PcbPlacer::keys`, `GerberPane::keys`):
  Shift the fine grid (`Interaction::fine`, per editor in the grid menu, shared by the
  sheets and remembered like the grid: `design/app.md`, "Remembered grids"), Alt the grid only (no object
  snapping; the grid even with snapping off), Ctrl nowhere (wins). `Interaction::snap` /
  `step` / `snaps` apply them, so every grid point (tools, drags, carried pastes,
  handles) follows; object snapping checks `SnapKeys::objects` (sch connection snap,
  `measure::snap` / `BoardSnap::snap` take `objects`, Route's copper snap, library
  drawing points, handles). Ctrl is `modifiers.ctrl`: on Windows and Linux it's also
  `command` (Ctrl+click toggles selection there, Ctrl+wheel steps the route width), so
  Ctrl means "free" only while placing or dragging.
- **Cross-probing** is a shared selection. `cross_probe` (pure): selection → the other
  side's objects (symbols ↔ footprints by component, schematic net objects ↔ the net's
  tracks and vias; indexed, no per-object scans) and the nets; `synced_selection` says
  what each view takes (the board everything, a sheet its own part of a board
  selection, other sheets nothing when a sheet's selection changed: one schematic
  selection at a time). `WindowCtx::sync_selection` (per frame) compares every pane's
  selection with `WindowState::synced` and pushes from the changed one (the active
  first), making panes for sheets not shown yet; switching views pushes nothing. Code
  that sets both sides itself (`select_net` on the board) records `synced` so nothing is
  pushed back. Net highlights come from the board's and the last sheet's selections
  together (an unrouted net still lights its pads); the routed net wins. Gotcha:
  double-clicking a sheet symbol selects it first, which is a new schematic selection
  and clears the other sheets'.
- **Clipboard** (`clipboard`): copy (anchor = snapped reference point of the first
  copyable object) and paste into a view, checking the clip's domain. A paste is
  carried: `Interaction::carry` is a drag without a button in the paste's undo group
  (moves, R, X join it; a click drops; Esc undoes the paste). Carried edits are wrapped
  in `Edit::Carry` so schematic wires the paste passes over aren't rubber-banded.
  `clipboard::paste` returns only what landed in the view (not copied sub-sheet
  contents, nor footprints sync stages for pasted components), so only that is carried.

## Tools

- **Canvas tools** (`view::canvas_tool`): the three placers (`SchPlacer`, `PcbPlacer`,
  the item `Placer`) implement `CanvasTool`: `pointer(target, Option<Pointer>)` (raw and
  grid point, nm per screen point, snap keys: each steers and snaps its own way, the
  schematic to connections, the board to copper and points, items to their points) and
  `press(target, again) -> Clicked` (a text to type). The target is what the tool works
  on (`SchTarget` with the view set for snapping, `PcbTarget`, `ItemTarget`; the first
  two say whether a text was being typed). The app drives all three with
  `canvas::drive_tool` (pointer, double-click detection, press); what is particular
  stays around it (the probe tool, the Route tool's width wheel, the preview). The
  placers' own `hover` / `click` / `snap` remain, for their tests.
- **Library tools** (`tools::Placer`): pin/pad, line, rect, circle, arc, polygon, text.
  Names auto-increment. Arc: centre, start, then the end follows the pointer with
  `sweep` accumulated from angle deltas so it can pass 180°; `/` (`flip_arc`) takes the
  other way round. Polygon: closes on a click on its first or last corner, ≥ 3 corners.
  The drawing tools snap to `Content::snap_points`.
- **Drawing** (`drawing::Drawing`): the clicking of line chains, rectangles, circles,
  arcs and polygons, with a `Draw` kind and a `Style` (width, `LineStyle`, fill), shared
  by the library `Placer` (`Tool::draw`), `SchTool::Draw(Draw)` and `PcbTool::Draw(Draw)`.
  `/` flips the arc being drawn (the app calls `flip_arc` and `toggle_posture`, each a
  no-op for the other tool).
- **Backspace while drawing** (`step_back.rs`, each placer's `step_back`; the app's
  `Action::Delete` asks the tool first): a click that changed the document remembers its
  undo step's serial, and `take_back` undoes exactly that one. It refuses when another
  edit came after it (an agent's), and does nothing when ⌘Z took it back already (then
  only the start moves). A wire, bus or track leg with a corner is laid again up to it.
- **Schematic tools** (`sch_tools`): wire, bus, bus entry, label, power, junction, no
  connect, drawings (`SchGraphic`s added with `Command::Insert`, snapping to the grid),
  sheet (places a new sheet's symbol with one `AddSheet`), place.
  - `SchPlacer::sheet` is the sheet they work on (hovering a sheet's canvas while placing
    moves it there), `set_sheet` ends a wire begun elsewhere.
  - The connecting tools snap like routing does, `SchPlacer::snap` →
    `snap_to_connection`: the nearest pin end, wire end, label, junction, bus entry end
    or sheet pin within 8 screen points, else the grid point projected onto a wire under
    the pointer, else the grid; the bus tools take buses instead of wires; candidates
    from the sheet view's R-tree.
  - Bus naming prompts: `SchPlacer::take_prompt` returns a `SchPrompt` for unnamed buses
    and entry signals.
  - Multi-unit parts place a unit per click (`Placing { component, unit }`;
    `advance_unit` takes the next unplaced unit after this one, wrapping, then a new
    component). `SchPlacer::place_remaining` starts at a component's first unplaced unit
    with `Placing::remaining`, which returns to select after the last instead.
- **Board tools** (`pcb_tools`): `PcbPlacer` holds the active tool as one value (`State`:
  Route, Via, Outline, Area for zones / keepouts / cutouts, Measure, Text, Draw, Place,
  Image), each with its state and code in a module (`route.rs`, `area.rs`,
  `measuring.rs`, `placing.rs`); `set_tool` replaces it, so nothing of one tool outlives
  it (Place and Image keep what they place when set again). What the tools share stays
  on the placer and is lent to them as `Ctx` (the settings, the posture, where a click
  was refused, `force`): `hover`, `click`, `escape` and `ghosts` dispatch to the tool.
  The board snap cache for Measure and Draw is the placer's. Tool-specific state reaches
  the app through accessors (`measure()`, `gap()`, `placing()`, `image_mut()` …).
  - Route: copper snapping and the checks of [connectivity.md](connectivity.md); a clash
    turns the ghost to the flagged colour with a marker. L changes layer + via (through,
    or the two layers with `via_pair`). Via: span `via_span`.
  - Drawings are `BoardGraphic`s on `line_layer` (top silk; F other side), snapping like
    Measure (`BoardSnap`). Text: layer, F → `LayerId::other_side`.
  - Texts on bottom layers (`LayerId::is_bottom`) are drawn mirrored about their anchor
    (`Painter::board_text`), part labels and footprint texts too, as Gerber and the
    copper boxes have them. The hit box, the placing ghost and in-place editing
    (`TextEdit::mirror`, applied in its `world` / `local`) mirror with it.
  - The Text tools hide their ghost while an edit is open.
- **Corners** (`bend`): corner styles (`Corners`: wires 90°/45°/free, tracks 45°/90°/arc
  45°/arc 90°), the two-leg `path`, `segments` (arc styles round the corner with
  `fillet(…, None)`: `AddTrack.mids`), and `Posture`: the first leg follows the way the
  raw cursor leaves where it was at the leg's click, decided once it's `DECIDE` (40)
  screen points away (45°: diagonal when more than 22.5° off the axis), held until it's
  back within those 40 points (which clears it). Points are logical, so the distance is
  the same on HiDPI screens. The app feeds the raw cursor and the zoom to the placers'
  `steer` every frame, also before a leg (the click's position is the origin); the
  snapped cursor said little (one grid step zoomed in, pixel jitter zoomed out). `/`
  flips it until the next leg (or swaps a fixed `Bend`). Placers call `Posture::start`
  on every leg click, so a flip before the first click is lost.
- **Measure** (`measure`): the tool's state (`Measure`: click, live end, click pins, next
  click starts anew, Esc clears) and snapping (`snap`: nearest object point within the
  pixel tolerance, else the grid point; without `SnapKeys::objects` the grid point).
  - Object points: `board_points` (pad and via centres, track ends, board graphic
    vertices), `footprint_points`, `GerberView::snap_points` (flash centres, stroke ends,
    via the R-tree). Snapping inside a pad, via or Gerber flash goes to its centre
    (explicit points within the tolerance win). On the board, `BoardSnap` keeps the
    points and pad/via outlines in R-trees, rebuilt when the document revision changes.
    The Gerber tab snaps to its grid by default too (nothing there moves, so its
    readout's "no snap" would only be noise).
  - One measurement per editor, kept in `PcbPlacer` / `Placer` / `GerberPane`, cleared
    by `set_tool`; not saved, no commands. ⌘C copies `Reading::text` when the focused
    editor's Measure tool shows one (`WindowCtx::measure_reading`), before object copy.
    The app draws it (`canvas::draw_measure`).
  - Clearance mode (`settings.clearance`, E): `measure::Clearance` picks two
    `editor_core::clearance::Feature`s (copper on the active layer, pad and via holes,
    the board edge) and `clearance::gap` gives the distance, nearest points
    (`Geo::nearest`) and the rule (copper of different nets on a common layer, or copper
    to the edge).
- **Handles** (`handles`): corner handles of one selected zone, keepout, board or sheet
  drawing or image, and of one selected graphic in the part editors (`shape_*` functions
  on a `Shape`; the object functions delegate board drawings to them).
  - Polygons (holes too): corners move, midpoints insert, Delete / double click removes
    (≥ 3 stay). Rectangles keep their shape (corner: opposite corner fixed, edge: moves);
    "Convert to polygon" in the context menu. Lines: both ends. Circles: a radius handle.
    Arcs: both ends (centre and radius fixed, the sweep changes) and a midpoint (radius
    changes, the ends stay put).
  - The drag is one state machine, `view::grips::Grips<T>` (`T: Gripped`: an `Object` on
    the board and sheets, a `Shape` in the library editors): the shell gives it the
    pointer (`GripInput`, from `canvas::grip_input`) and a snap function, and carries out
    the `GripEdit` it gets back (`Step` in the drag's undo group, always made from the
    object as it was; `End` closes the group; `Replace` for a corner double-clicked away;
    `Refused`); `canvas::show_grips` draws the handles and sets the cursor. The callers
    differ only in target, snap points and how they apply: `corner_handles` (the board
    snaps like Measure, a `BoardSnap` built when the drag starts; sheets to the grid) and
    `ItemEditor::graphic_handles` (`update_item`).
  - `handles::snap_handle`: object points, else `align` (0°/45°/90° from the neighbours
    within the tolerance, a crossing of two first, along the line from the grid point),
    else the grid. Tests: `view/tests/all/grips.rs`.
- **Arrays** (`array`): "Create array…" (⌘⇧D, context and Edit menu) on one selected pad
  or pin. `slots` lays out Linear, Dual row (the second row 90° counterclockwise of the
  first's direction, running back: numbers go round counterclockwise), Grid (selected
  pad top left, columns →, rows ↓ lettered without I, O, Q, S, X, Z; continues from a
  name like "C3", else starts at A1 and renames the selected pad) and Quad (counts and
  spans for sides and ends; end pads turned 90°; an exposed pad isn't part of it). Names
  go on with `increment_name`; pins: Linear only. `apply` is one `update_item` (one undo
  step); the selected element stays first and keeps its id. Clashing names are allowed,
  the dialog lists them (`clashes`). In the app it's a mode, not a tool: `ItemTab::array`
  (item, element) shows the form (`array_form.rs`, one for pads and one for pins,
  remembered like the tool settings) in the Properties panel, which the app opens and
  afterwards gives back to the panel it replaced (`WindowState::array_dock`). The copies
  are the canvas preview; Enter (unless a field had focus this or the last frame)
  creates, Esc, another tool, another item or a selection change cancel.
- **In-place text editing** (`text_edit`): `TextEdit` (text, caret and anchor as char
  indices, `TextTarget` says what a commit changes) is GUI-independent; `geometry` maps
  the font layout (`font::caret_positions`, `line_origins`, y-up local coordinates
  rotated about the anchor) to world quads for the frame, selection and caret, and
  `index_at` back.
  - A `ViewSet` holds the one edit of its views (`text_edit`, `begin_text_edit`,
    `commit_text_edit(core)`) and draws it where the text is; a library editor's tab
    holds its own (`text_edit::ItemTextEdit` in `ItemTab`, drawn by its
    `ItemView::set_text_edit`). Both commit by running `TextEdit::commit`'s command on
    the core; the app's `WindowCtx::editing` finds the one being typed into (`Editing`).
  - The original isn't drawn meanwhile (`View::hide_text_of`, `ItemView::hide_text_of`:
    `Painter::hide_text` leaves out the object's first hit text), since the edit's frame
    only covers the new text, which may be shorter. The edit's shape comes from what the
    painter recorded (`Painter::texts`, via `View::object_text`), so every kind of text
    edits where it is drawn.
  - `commit` returns one command (free text: update, or delete if emptied; label, sheet:
    rename; reference, value: `SetComponent`; new texts: insert unless empty; library
    texts: update, removed if emptied); unchanged commits nothing. Double-click starts
    an edit; text tools start one with a `New*` target.
  - Gotcha: everything that can change the document (actions, tool switches, library
    item switches) commits first (`WindowCtx::commit_text_edit`), and the app feeds keys
    to the edit before shortcuts, consuming plain keys and ⌘Z/Y/C/X/V (no undo inside an
    edit).

## Properties of the selection

`view::props`; the panel (the app's `properties.rs`) only draws it. Each kind of object
lists its properties once, in `Rows`: label, value, `Editor` (how it's edited) and a
setter. `form` gives the rows of one object, or those all selected objects have: `Row`s
are the same property when section, label and check box text match, and `Row::merge`
compares the values (`None`: mixed) and keeps the choices all of them have. `set` finds
the row in each object again and collects one `Update` (a component of two selected
symbols once), so an edit is one undo step.

- **A new property is shared by default.** One that makes no sense for several objects
  calls `.single()`: positions (they would stack the objects), references and sheet names
  (unique), read-only rows. The test `every_property_is_shared_and_set_on_all` lists these
  exceptions and sets everything else on two objects of each kind; a new kind of object
  goes into its `everything()`.
- What a symbol or footprint has from its component (value, footprint variant, do not
  populate) are rows like the others. Footprint variants are matched by name, so
  different parts share them; on the board "no footprint" variants are left out (they
  would delete the footprint). Layers are matched by id.
- A setter that is more than a field pushes a `Command` (`Edits::commands`: `FlipSide`,
  `SetComponent` for the reference) or uses `Edits::title_block`.
- Drawings have the same rows everywhere (`Rows::shape`, with `geometry`): schematic,
  board (the outline too), symbols and footprints. A rectangle's Size moves its upper and
  right edges, whichever way it was drawn. An arc's angles read counterclockwise; one drawn
  the other way round is turned (same arc) when an angle is set.
- Simulation settings (`props::sim`) are shared by parts that have the same ones: volts
  and amperes, or a switch's Open and COM to A, aren't the same. A setter refuses a value
  (piecewise linear points) through `Edits::error`.
- With parts and other objects selected, the parts' shared rows follow as
  `Row::of_parts` (the panel's Parts section), and `set` leaves the others alone.
- Reference and value texts whose owner is selected too don't count (else a part and its
  text would share nothing). Limits that depend on the object are kept by its setter (a
  via's 0.05 mm ring), the shared minimum is the largest.
- The panel keeps the rows until the selection or the document changes (10k footprints
  take 15 ms), and a huge selection's while it's dragged.

- **Library elements** (`props::elem`: `form` and `set` with the `Item` and its `Elem`s)
  are rows of the same kind; the setters change the symbol or footprint in the library's
  document. Only names, positions and a drawing's points are single. `elem_props.rs` has the
  same test for them (`library()` holds two of each kind of element).
  - Width and height are one row (`Value::Size`), mixed and set each by itself.
  - Pad shapes and types are choices without their parameters: a new rounded rectangle gets
    ratio 0.25 (one that is rounded already keeps its own), a new hole a drill that leaves a
    ring (`pad_kinds`). The mask and paste margins (`Editor::Rule`) are there while the
    opening is on; `Back side` and paste only for SMD.
  - The tool settings and array forms (`library.rs`) have rows of their own, with the names
    from the tables here (`PIN_KINDS`, `LAYERS`, `PAD_SHAPES`).

- **Arrange** (`arrange.rs`, the panel's buttons for several parts): rows and columns take
  the coordinate of the middle part (the median: one that exists, so it is on the grid; a
  mean needn't be), spacing keeps the outermost. Symbols are spaced in 1.27 mm steps, so
  gaps can differ by one. A `Move` per part, `keep_connected`, as one step; gotcha: they
  run one after another, so each goes into room already left (else a pin lands on another
  one's wire and joins its net). Labels stay behind, so wires to them can still end up on
  each other: `run` compares the nets and warns when two became one. Off with a locked
  footprint.

## Other

- `project_libs::sync` loads listed library files (failures become `MissingLibrary`),
  keeps unsaved or file-less ones, refuses duplicate library ids (`check_new`);
  `after_save` relinks or adds a saved library; `copy_for` copies with a new id.
- `tree`: toolkit-independent tree model (`Node`, `TreeState`, keyboard, search that
  restores the expansion afterwards).
- **Example projects** (`demo::Example`: File → Open example, `--example NAME`). `led`
  (`demo_project`, plus a demo library the app writes to the temp folder) is built in
  code. `amp` (a discrete class-AB amplifier) is **stored**: a project folder
  `crates/view/demo/amp/` (the four files, no `.pcb-designer/`), embedded with
  `include_str!` (`Example::stored`) and parsed by `model::io::project_from_files`. It
  opens as a new, unsaved project, so it must use no external library files.
  - `demo::tests` checks every stored example loads, validates, its net classes name
    existing nets (a renamed label leaves stale names), and that saving it writes its
    files unchanged (current format; `.gitattributes` keeps them LF, since Windows
    checkouts would otherwise get CRLF and embed it). After a format change, `cargo run
    -p view --example save_examples` re-saves them.
  - To change one: open it, edit, Save As anywhere, and copy the four files over (not
    the `.pcb-designer` folder). `mcp/tests/all/examples.rs` keeps the amplifier ERC and
    DRC clean and, with ngspice, checks its bias (OUT ≈ 6.6 V), gain (≈ 12 dB at 1 kHz)
    and distortion. Look at the board with `render_board --example amp`.

## Later

Things decided to do later. Remove an entry when it's done; add what a change defers.

**Schematic**
- KiCad import gaps (counted in the import report today): schematic graphics, images,
  text boxes, tables and rule areas; text variables (`${TITLE}` etc. in texts stay as
  written; the frame shows the title block); bus aliases; directive labels (net class
  flags); stored sheet pin positions (laid out by name); reused sheets are duplicated
  (no reuse here); bus entries of unusual sizes.
- Drawing frames: custom KiCad drawing sheets (`.kicad_wks`; the default frame is used),
  an "update the date on save" option, text variables in schematic texts, printing.
- Schematic PDF: selectable and searchable text (an embedded TrueType font instead of
  outlines), sheet symbols linking to their page, a black-and-white option, the board
  as PDF (assembly drawings).
- After sheets: hierarchical bus pins (bus-named hierarchical labels are drawn as pins
  but don't connect), ERC of pin directions across sheet pins.
- KiCad's "unfold bus".
- Drawings: dotted and dash-dot lines. Importing KiCad's dashed lines and sheet graphics
  (their dash lengths follow the width).
- ERC/DRC review: importing KiCad's exclusions (their keys are KiCad's own; reported as
  skipped); the flagged-copper line in Messages ignores DRC severities (only shorts
  follow them).
- Inner-layer footprint graphics.
- Reference and value texts: re-sync fields when the library templates change; fields
  of other texts than `${REF}` / `${VALUE}`; a Text tool placed field of a symbol
  (KiCad's extra fields).
- Texts: undo inside an in-place edit; the library editors' Text tool typing in place
  (it takes the text from its settings today); text DRC (silkscreen over pads, minimum
  stroke and size).
- Fonts: choosing the font in the settings (loading a TTF at runtime); italic (KiCad's
  `(italic yes)` is ignored); shaping, kerning and right-to-left scripts; a fallback
  font for glyphs JetBrains Mono lacks (CJK; `.notdef` boxes today); level of detail
  for texts on huge boards (a box when a few pixels high) if the GPU time matters.
- Schematic colours customisable like the board layer colours.
- Custom power symbols: power ports drawn from a symbol of their own (a part flagged
  power, no footprint), for glyphs beyond `PowerStyle`; maps to KiCad custom power
  symbols on import and export.

**Board**
- A "view from bottom" toggle: the whole board view flipped (mirrored, bottom layers on
  top), so bottom texts, which are drawn mirrored like the board has them, read normally.

**Images**
- DRC of text stroke widths (glyphs thinner than the silkscreen minimum at small,
  regular-weight sizes; `editor-core` has the `font` crate now).
- Minimum widths for footprint graphics, as a library check.
- Copper images and texts as obstacles by their exact ink instead of their box.
- KiCad export of schematic images (the board's are exported); KiCad import of images.
- Colour on the schematic; mask openings from an image; images in footprints and
  symbols; PNG and other bitmaps (traced); replacing an image's file in Properties; keys
  for the Image tools; dropping an SVG file onto a canvas.
