# Connectivity, copper, DRC and routing (`editor-core`)

How the schematic becomes nets, the board becomes islands of copper, what ERC and DRC
check, and the router with the Route tool that drives it (`view::pcb_tools`).

## Schematic nets

- **Connectivity** (`connectivity`): union-find over pins, wire ends, labels, junctions,
  entry wire ends (`Node::Entry`) and sheet pins. Coinciding points connect; an end
  inside a wire is a T connection; crossings need a junction. Same-named labels join:
  local and hierarchical ones on their sheet, global and power ones on all sheets
  (`LabelKind::is_global`). There are no hidden pins: pins connect only by wire. Junction
  dots and unconnected-pin rings are drawn automatically; power ports and flags count like
  pins for the dots (they have a stem), other labels don't. They also have a view layer of
  their own (Power symbols), under the wires so that the dots cover the stems.
- **Net names** as in KiCad: power, then global, then local, then hierarchical as `{sheet
  path}/{name}` (`/A`, `/Power/A`; `Schematic::sheet_path`), fewest `/` first, else
  `Net-(R1-1)`. Gotcha: local nets are `/NAME`; tests that only need a named net use
  global labels.
- **Power ports** are labels, not symbols. Their `style` (`PowerStyle`, KiCad's power
  glyphs) is drawing only; `None` means the one the name suggests (`PowerStyle::for_name`:
  EARTH → ground, *GND* → ground bar, CHASSIS, PE, else an arrow), so changing `for_name`
  restyles saved ports left on Auto (KiCad imports store theirs). `is_ground` (ground bar,
  ground, signal ground) tells the simulation which ports are no supply.
- **Sheet pins** are derived, never stored: one per hierarchical label name of the
  sub-sheet (`Schematic::hier_ports`, first label's shape), laid out by `Sheet::layout`
  (inputs left, the rest right, by name, 2.54 mm from the top; the drawn rectangle grows
  downwards past the stored `size` to fit). A sheet symbol's size is whole pin pitches
  (`Sheet::snap_size`, applied by `Transaction::insert` / `replace`, so every edit path
  keeps it): with the corner on the grid, every pin is on it. Properties' Height keeps
  the top edge (and so the pins) in place. On the parent they connect like component
  pins (`Net::sheet_pins`) and join the sub-sheet's labels of their name. The view
  redraws a sheet's symbol when a hierarchical label on it changes (`apply_objects`);
  pins are drawn as the label glyph with `LabelShape::reversed`.
- **Buses** only group signals: bus wires and entries never join nets, and a wire or pin
  touching a bus is a problem. Bus names follow KiCad (`D[0..7]`, `{SDA SCL}`,
  `I2C{SDA SCL}` → `I2C.SDA`), vectors capped at 1024. A label whose name parses is a
  bus label and skipped for nets. Gotcha: members are *label* names (`D0`), not net
  names (`/D0`); find a member's net with `Connectivity::member_net`.
- **No-connect flags** (`NoConnect`, an X at a pin end) are documentation too. A pin
  under one, or of kind `NotConnected`, is left out of `unconnected` (in `flagged`
  instead); every other open pin is a problem ("Unconnected pin R1-2"), as are flags off
  a pin or on a connected point. Flags on a symbol's pins move with it (`Move`, `Rotate`,
  `Mirror` via `transform_connected`) and are deleted with it. Gotcha: tests that expect
  no problems must wire or flag every pin, or filter "Unconnected pin".
- **Power flags** (`PowerFlag`, KiCad's PWR_FLAG): a pennant at a point that powers its
  net and otherwise behaves like a no-connect flag (moves and deletes with the symbol
  whose pin it sits on, `flags_on_pins`). One touching no wire or pin is a warning.
- **ERC** (`erc.rs`, run at the end of `Connectivity::build`, its findings join
  `problems`, each a `Problem {rule, severity, message, objects, pos, key, excluded}`):
  - Per wired net (lone pins are left to "Unconnected pin"), every pair of pin kinds
    present is looked up in the pin matrix (`ErcSettings::pin_pair`, a symmetric 9×9 over
    `PIN_KINDS` with KiCad's defaults in `DEFAULT_MATRIX`), one finding per conflicting
    pair per net. Power ports and flags are not in the matrix.
  - Inputs need a driver (any other kind but power input and not connected, a power
    port or a power flag); power inputs need a power output pin, a power port or a power
    flag.
  - Components sharing a reference (`R?` and empty ones aside).
  - Units of placed multi-unit parts without a symbol: `UnplacedPowerUnit` (an error,
    when the unit's symbol has power in/out pins), else `UnplacedUnit` (a warning); keyed
    by `unit:{component}/{unit}`. `erc::unplaced` lists one component's missing units
    (the context menu's **Place remaining units**).
  - Sheets: unwired sheet pins, hierarchical labels on the root sheet, bus-named pins.
    "Several names" is reported per sheet only (a net may be named differently on each
    side of a sheet pin).
  - Messages name pins as `U1-14 (VCC)`.

## Findings

- **Review** (`model::checks`): every problem has an `ErcRule` and every DRC violation a
  `ViolationKind`, each with a default `Severity` (Error, Warning, Ignore). Their
  identity is a key `finding_key(rule code, parts)`: an FNV hash of the sorted object
  ids, pins as `pin:{symbol}/{pin name}` (`pin_part`; not the pads, which change with
  the variant; exclusions saved until 0.9 hold pin numbers and no longer match), nets for
  shorts (`short_key`), so it survives moves and edits.
- **Settings** live in the project: `Schematic::erc` (severities, matrix, exclusions)
  and `Board::drc` (severities, exclusions), both storing only changes from the defaults,
  changed through `SetErcSettings` / `SetDrcSettings` (part of `Setup` in the change set;
  an ERC change makes connectivity stale, a DRC change re-runs an existing report).
  `apply_settings` (both sides) sets severities, flags excluded findings (kept, listed
  last), drops ignored ones and sorts errors first. The unconnected-pin rings, the live
  board shorts in Messages and the canvas markers follow it too. The markers are layers
  of their own ("ERC markers", "DRC markers"): hidden in the layer menu, they're gone
  from the hover tip too (`View::markers_visible`); `View::drawing` leaves them out of
  prints. An exclusion keeps the message it was made for, so one that matches nothing
  any more is shown as unused and can be removed.
- **Hover tip** (`view::findings::at`, shown by the app's `findings_tip` after the
  tooltip delay, Select tool idle only): the messages of what is drawn under the
  pointer: markers (only while their layer is shown) and unconnected-pin rings by
  distance, findings listing the hovered object, and the hovered track's or via's flag
  (shorts following the short rule's severity and exclusions, like Messages). The
  short's nets come from a scan of the island's pads (hovered item only, so no index).

## Board copper

- **Islands** (`copper`): pads (through-hole on all layers), tracks, vias and zone fill
  pieces form islands (grid broad phase). Nets come from pads; an island with two nets
  is a short; copper touching no pad is unconnected. Ratsnest: MST per net over pads,
  vias and track ends (Delaunay for large nets).
- **Pads without a pin** (pads no pin maps to, and all pads of board parts) get a net of
  their own per pad name, `unconnected-(H1-Pad1)` as in KiCad, so copper of another net
  touching them is a short and pads with the same name (a mounting hole's via ring)
  don't short each other. Zones keep clearance from them like from any other net.
  Gotcha: overlapping footprints short through such pads too.
- **Shapes** (`copper::Geo`): a capsule (tracks, vias, round and oval pads), a polygon
  (other pads), a path of capsules (arc tracks), a region with holes (zone fills), and
  `Rounded {points, r}`: a polygon grown by `r` all around. A round-rect pad is the
  rectangle between its corner centres grown by its corner radius (`pad_geo`, the radius
  as `fab::pad_outline` has it), so connectivity, clearances and zone fills see the pad
  that is drawn and exported. Distances are those to the polygon's edges less `r`
  (`edges_and_radius`), touching is the polygon touching or an edge within `r`, and a
  zone inflates the inner polygon by `r` + clearance (`zones::inflate`).
  - A new `Geo` kind needs an arm in `bounds`, `touches`, `edges_and_radius`,
    `contains`, `RegionIndex::touches`, `geo_in_hole`, `zones::inflate`,
    `router::Hull::around`, `view::measure::geo_outlines` and the net highlight in
    `view.rs` (the compiler names them); matches ending in `_ =>` (`route_check`, the
    flagged-copper halo) take it as "any other shape".
  - Gotcha: `zones::segments` (points per circle of a clearance arc) is a multiple of
    four, so that the arcs of two capsules meeting at a right angle share their points;
    otherwise their union has twice the corners with slivers between (the fill of the
    10k board went from 0.9 to 1.8 s that way).
- **Arc tracks** are a `Track` with `mid` (a point on the arc, KiCad's start/mid/end);
  `a`/`b` stay the ends, so anchors, ratsnest and routing don't know about arcs.
  `Track::arc()` gives the exact `Shape::Arc` (drawing, Gerber G02/G03 with exact ends),
  `Track::path(err)` chords. Copper uses `Geo::Path` (capsules along chords at most
  `ARC_ERROR` = 1 µm off, widened by that), split into capsules by `Geo::capsules` for
  all tests. Moving an end goes through `Track::set_ends`, which keeps the bulge (mid in
  chord coordinates, scaled). `fillet::fillet` rounds a corner with a tangent arc
  (largest radius the shorter leg allows, or a given one); `RoundCorners` rounds corners
  between selected straight tracks where exactly two meet and no pad or via is.
- **Vias** have a span `from`..`to` (copper layers, top one first; `AddVia { span }`,
  `None` through). `Via::is_through` / `kind` (Through, Blind, Buried); `via_layers` is
  every copper layer between. Vias stay tented.
- **Copper drawings** (`CopperItem::Drawing`, `copper::drawing_copper`): board drawings,
  texts and images on copper layers are copper items without a net that never join an
  island (skipped in the union-find), so zone fills, DRC clearance, `route_check`,
  walkaround and shove (blocked like a pad) keep the Default clearance from them with
  no code of their own. Shapes as Gerber draws them (width 0: 0.1 mm strokes; dashed
  outlines whole); texts (`copper::text_box`, from the `font` crate's metrics) and images
  by their box. Gotchas: `at`, `item_at` and `nearest_anchor` leave drawings out
  (nothing routes from or snaps to them; `drawing_at` finds them for the Measure tool's
  `Feature::Drawing`); filters that mean "a pad, track or via" use
  `CopperItem::connects`, not `!Zone`. DRC skips drawing pairs and keepouts, but checks
  their board-edge clearance.
- **Board area** (`zones::board_area`, used by fills and DRC): rectangles, polygons and
  circles on the outline layer, plus lines and arcs chained end to end (1 µm tolerance)
  into loops, as KiCad draws outlines. Loops are oriented by nesting depth, so inner
  ones are cutouts. Strokes that close no loop give only their bounding box, and only
  when there is nothing else.
- **Zones** (`zones`, i_overlay on nm): outline minus `holes`, clipped to the board
  outline minus edge clearance and minus `no_pour` keepouts. They keep clearance to
  other nets and to non-plated holes (`npth_holes`, as copper without a net); connect to their own pads per `ZoneConnection` (thermal, thermal for
  through-hole only, solid, none; thermal gap and spoke overridable per zone); flood
  their own tracks and vias and netless vias (stitching); keep clearance to netless
  tracks (flooding them gave them the zone's net); fill in priority order and drop
  islands per `IslandRemoval`. A zone with net `""` is isolated copper: clearance to
  everything, all islands kept, no `ZoneNet`. Fills are derived, never saved.
  Copper thinner than `Zone::fill_min_width` (the zone's `min_width`, else the board's
  `min_track_width`; at most the thermal spokes' width, or pads would come off) is taken out
  before islands are judged (`zones/min_width.rs`): a morphological opening, only around the thin spots (facing edges, found with a
  grid; after a cut, again around it only), as doing the whole fill took 34 s on the 10k stress board instead of ~0.5 s more.
  Sections whose discs only overlap across a pinch are parted by the minimum width.
  Gotcha: i_overlay takes minutes on inputs with thousands of almost coincident edges, so
  no overlay there gets two shapes with nearly the same edges (what stays reaches 0.5 µm
  outside the fill, the places looked at are grid tiles).
  Connectivity runs twice: copper without zones → fill → rebuild with fills.
  `RegionIndex` grids fill edges (without it, touch tests on 80k vertices took 0.7 s).
- **When zones are filled** (`DocCore`): after every edit, unless the fills of the zones that
  aren't `Zone::manual_fill` took longer than `fill_limit` in all (the app: 50 ms; no limit
  elsewhere, so tests and the headless host don't depend on the computer's speed). Then
  copper is built without them (`BoardConnectivity::build_filling`), `unfilled` names them,
  and `fill_zones` fills everything until the next edit. An edited zone is filled once
  after the drag (`fill_once`). Of a zone's last two times the shorter counts.
  - An unfilled zone joins its net's copper and netless vias inside its outline
    (`inside`), without copper of its own: else each edit would bring up a ratsnest line per
    pad and flag every stitching via. It still keeps lower zones out.
  - `DocCore::filled` has the board with all zones filled, for DRC, Gerber and MCP's
    routing state: anything that must be right uses it, not `copper()`.
  - The DRC's recheck after edits pauses while zones wait (their findings would seem fixed).
- **New zones' net** (`PcbSettings::zone_net`): the chosen one while the board has it, else
  GND, `/GND`, the first net. The choice isn't saved, and the copper under the first
  corner doesn't matter. Read when the zone closes, so it can change while drawing.
- **A zone's net** is bound by *name* (`Zone.net`, sheet-qualified for local labels:
  `/MID`), unlike everything else, whose nets come from pads; and it remembers a pad of
  that net (`Zone::anchor`, a `PadRef`). The net a zone is on is
  `BoardConnectivity::zone_net`: the one called `net` while there is one, else the
  anchor pad's, so a zone follows a net renamed in the schematic (the name wins while it
  exists: a pad rewired to another net doesn't take the zone along). Fills, the
  clearance report, DRC and what is shown go by `zone_net`; the stored name is the old
  one until the zone is edited next. The anchor is set by the document, not the command
  (`DocCore::with_zone_anchors`; a command doesn't know the nets): on `Insert` /
  `Update` of a zone whose net was just set or still exists; a name no net has clears
  it. Zones without an anchor (saved before it, or put in through a bare `Editor`) end
  up on no net after a rename, which DRC reports as `ZoneNet` (as it does when the
  anchor pad is gone too). Readers without the copper at hand (the KiCad export) use the
  stored name.
- **Keepouts** (`Keepout`, KiCad rule areas) are separate from zone holes on purpose: a
  hole is part of one zone's shape (other zones may fill it, it moves with the zone), a
  keepout is a rule for all zones on its layers (`layers` empty = all copper layers).
  `no_pour` is enforced by the fill; tracks, vias, pads and footprints (front courtyard
  bounding box, on the footprint's side) by DRC; tracks and vias also while routing.
- **Net classes** (`DesignRules::net_classes`, edited with `SetDesignRules` like the
  other rules): a class has optional clearance, track width, via diameter and drill
  (`None`: the board's, the "Default" class) and `nets`, exact names or `*` `?`
  patterns (`glob_match`). `class_of`: a class listing the exact name wins, else the
  first matching pattern. `assign_net` moves a net by exact name (the Nets panel's
  menu). By name, not by net id: nets are named in the schematic, and a renamed net
  falls out of its class unless a pattern catches it.
  - `BoardConnectivity::clearances` resolves the clearance per net index once per check
    (`Clearances::between` is the larger of two nets'); DRC, `route_check`, the Measure
    tool's `clearance::rule` and zone fills use it (a zone's own clearance, else its
    net's class's, against the other copper's class). Copper to the board edge keeps
    `DesignRules::edge_clearance` whatever its class (0.5 mm by default, also for boards
    saved without it); a zone keeps its own clearance there if that is larger.
  - Commands don't know nets, so `DocCore::execute_grouped` fills in `AddTrack.width` /
    `AddVia` sizes from the class of the copper at the track's ends / the via (only when
    classes exist); the Route tool sizes its tracks and vias by the routed net, the Via
    tool by the net under the cursor. Track widths aren't checked against the class
    (only the minimum).
- **Mask and paste** (`fab`) are derived from pads, never stored: every pad opens the
  mask on its side (holes on both sides) grown by `DesignRules::mask_expansion`; SMD
  pads get paste grown by `paste_margin` (negative shrinks, as in KiCad). Per pad,
  `mask` / `paste` turn that off (test points), and `back` puts an SMD pad on the
  footprint's other side (card edge fingers); footprint graphics and texts have `back`
  too (`board_layer(side)`). Always go through `fab::pad_*_layers` / `Pad::side`, never
  `for_footprint(…, inst.side)` for pads. Explicit footprint mask and paste graphics add
  to that. Back courtyards are ignored by DRC.
- **Pad shapes and drills:** `fab::pad_outline` is the one placed pad shape (rotation
  includes mirroring; grown rectangles keep sharp corners, polygons offset with round
  joins) for the board view and the Gerber export. Drills are a `Size`: round when
  square, else an oval slot along the longer side, turning with the pad. `fab::pad_hole`
  is the one placed hole (`Hole { a, b, diameter }`, `a == b` for round) for the view,
  Excellon (slots as `G85` routes, read back as strokes) and DRC (minimum drill = the
  narrow side). Drill offsets are ignored on import.
- **Slow rebuilds wait:** when connectivity (or redrawing library users) took over 4 ms
  (`DocCore::slow`), it is deferred during a drag and caught up afterwards.

## DRC

- **Checks** (`drc::run`, pure, most severe first): shorts, clearance (pads within one
  footprint and fills skipped; also to non-plated holes, `BoardConnectivity::npth_holes`,
  skipping the hole's own footprint's pads), keepouts, board edge, courtyard overlaps (bounding
  boxes), track width and drill minimums, line widths and text heights
  (`lines_and_texts`: board drawings, images and texts, footprint fields; not the
  library's footprint graphics, whose 0.12 mm silkscreen would flood it), via spans
  (`ViaSpan`: a layer off the board, `from == to`, or `from` below `to`), zone net,
  unconnected copper, leftovers (`drc::dangling`; `ViaDangling`: other copper on fewer than two of the via's
  layers; `TrackDangling`: the round end of a track touches nothing but the track it continues, one finding per track; judged on filled zones, so while fills wait a recheck keeps an old finding), unrouted.
- **After board edits** (copper rebuilt, not while `busy` or a route is previewed),
  `DocCore::recheck_drc` runs it again and keeps only what the last report had
  (`drc::remaining`): fixed findings and their markers go, new ones wait for Run DRC
  (the report keeps its revision, so it still says outdated). Matched by key, except
  unrouted connections: their key is the copper at the ratsnest line's ends, which
  re-pairs when other copper of the net changes, so they match by net (`Violation::net`)
  up to the old count. ~14 ms on the routed 10k stress board, once per edit.
- **Thin parts** (`thin::thin_parts`, for images and filled polygons): an opening with
  i_overlay's outline offset: shrink by 0.98 × half the minimum (parts exactly at the
  minimum survive), grow back by half, subtract. Gotcha: sharp corners lose area too
  (90°: 0.05 w², 45°: 0.3 w²), so pieces under 0.5 w² are ignored; spikes sharper than
  about 40° count as thin. Glyph strokes of texts aren't checked, only their cap height.

## Routing

- **Decisions:** Walk around is the default mode (nothing laid already moves unasked), for the
  Route tool and MCP `route`.
  Tracks and vias have a `locked` flag (Properties, KiCad import; not serialized when
  false); locked ones are never pushed. Drag with shove follows the Route tool's mode (no
  separate switch). Shoving executes the pushes as real edits in a provisional undo
  group, retracted every pointer move (the drag replay path), not ghosts: the view,
  ratsnest and markers stay exact and spring-back is free. Gotcha: every step bumps
  `doc.revision`, so caches keyed by it must use the revision at the leg start
  (`DocCore::route_revision`).
- **Checks while routing** (`route_check::check`, through `DocCore::route_clash`):
  `Probe`s (a track leg, a via) against other nets' pads, tracks and vias (zone fills
  make room themselves), non-plated holes (`npth_holes`: no copper, so not in `items`;
  the router's hulls include them), keepouts forbidding tracks or vias, and the board outline
  (clearance to the edge, inside). Copper at the leg's start is never a clash, nor at its
  end when the net isn't known yet (a route from free space takes the net it ends on).
  `Clash.at` is the point of the probe nearest the problem (the marker). Copper near a
  probe comes from `BoardConnectivity::query`, an R-tree of item bounds built lazily on
  the first query after a rebuild (~2 ms for 20k items; `at` and `nearest_anchor` use it
  too); the Route and Via tools only check again when their inputs or the route revision
  change (`RouteKey`).
- **Refused clicks:** a clash refuses the click unless `PcbPlacer::allows_violations`:
  the "Allow violations" setting, or `force` (set by a caller for one click),
  or the second click
  of a double click where the first was refused (`again`, set by the app from two
  presses within egui's double click delay and distance; the placer only forces when
  `refused` is that same point, so a double click elsewhere never adds a second via on
  top of the first). A forced leg is the one shown (Shove and Walk around don't switch
  to a straight leg).
- **Router** (`router`): `RouteMode` (Highlight, Shove, Walkaround; a `PcbSettings`
  field, Shift+M cycles it); `route` dispatches. Obstacles and their clearances are
  exactly `route_check`'s (same islands at the ends, net classes; `check_with` leaves out
  copper a filter says).
  - `hull::Hull`: a convex counterclockwise polygon, the obstacle's points grown by an
    octagon of clearance + half width + `SLACK` (10 nm), so edges run at 45° multiples
    round round and axis-aligned copper (rotated pads give other angles); a path chord
    per hull for arcs; keepouts are their outline's convex hull.
  - `walk::walk` replaces the path's first crossing of a hull by its outline from the
    entry to the *last* exit, always turning one way, up to 64 times; ending inside a
    hull stops where it goes in, starting in one gives just the start. Gotcha:
    overlapping hulls put path corners exactly on or inside another hull's outline: the
    entry is searched back to the last corner not inside (`inside`: more than 0.5 nm),
    and an exit or entry at a corner on the outline takes the nearest edge
    (`nearest_edge`).
  - **A target inside hulls** (`goal::nearest_free`, `walk_beside`): the leg gets one more
    point, a place on the hulls' joint outline locally closest to the target, so the walk
    slides along the outline to it (still `reached: false`). Of the places at most 1 mm
    (`SIDES`) further off than the closest one, the way there decides (`DETOUR_COST`):
    else a pointer just past the middle of a long track would send the leg round its end.
    Never one further off than where the plain walk stops, which is the fallback.
  - `walkaround` gathers hulls from `query` (5 mm round the leg, more if a walk leaves
    that), walks both ways, smooths each walk, checks it exactly with `route_check` and
    cuts it to the longest clean start (binary search to 1 µm: the board edge and
    approximations), and takes the one that reaches, else the shorter. ~0.2 ms per walk
    on the 10k stress board.
- **Smoothing** (`router::smooth`): walked paths carry the hull outlines' corners
  (steps round every obstacle, walls along a hull's sides). `smooth(path, clear)`
  replaces runs of up to 8 corners by the shortest octilinear connection (one segment;
  straight + diagonal either way round) when it saves 1 µm or a corner and `clear` passes
  for the new segments, never turning sharper than 90° where it joins; then cuts 90°
  corners at 45° (whole shorter side, ½, ¼); up to 4 passes. Ends stay. A plain dog-leg
  stays as it is (the other way round is no shorter), so the posture holds. Used on the
  head's walks (both modes) and on pushed lines. Gotcha: a walk that left the leg as it
  was isn't smoothed, so the Route tool's corner style holds (90° corners would be
  chamfered) unless the leg had to go round something. Cost: ~+1.5 ms on a 40-line
  cascade.
- **Shove** (`router::shove`): the head first walks round what can't move (`lay(…,
  fixed_only)`: pads, locked vias and tracks, arcs, keepouts; checks skip movable
  copper), then `shove::shove` pushes.
  - `line::Line`: the chain of straight tracks of one width on one layer between joints
    (pads or vias containing the end, ends with ≠ 1 other track end exactly there, arcs,
    a width change), with its tracks in order; fixed if a track is locked or it's an
    arc. Lines keep their end points.
  - The engine is a stack of pushers (the head, pushed lines). A pusher's *nearest* hit
    (exact `Geo::distance` below clearance − `TOLERANCE` 5 nm, as walked lines sit at the
    hull) is walked round the pusher's segment hulls both ways; the shorter one clear of
    fixed copper, the head, keepouts and the edge wins, and it's pushed with the pusher
    on top of the stack (its own pushes settle first, then the pusher is checked again).
    Once settled, each pushed line is smoothed (checked by `Engine::clear`), but only
    where it was pushed: corners still there with the line running the same way on both
    sides (`smooth::untouched`) are held, with the lines from and to them
    (`smooth_between`). The price: a bend next to a push stays even where a shorter way
    has become free (Tidy up is for that).
  - Unlocked vias are pushed by translation away from the pusher's nearest segment (up
    to 8 steps, then checked like a line), and drag the tracks ending within their
    radius on every layer: those lines get the new end and are walked round the pusher,
    then pushed in turn.
  - Pushing a fixed line, a pad, a locked via or one of the pusher's own pushers
    (`pushes_back`: no ping-pong) fails.
  - Limits: 1000 pops and `SHOVE_TIME` (40 ms) for the whole call; on failure a binary
    search (20 µm) finds the longest head that pushes clear.
  - The result is `Shoved { lines, vias }`, `commands()` turning it into `SetTrackPaths`
    (lays a chain along a new path: ids kept in order, extra segments copy the first
    track, left-overs deleted) + via `Update`s.
  - `shove_via`: a new via (L while routing in Shove mode) is a head of just a via; it's
    first checked against fixed copper, keepouts and the edge, then pushes; the tool
    adds it and the pushes in one undo group. `shove_shapes` is the engine with any head
    copper (shapes on layer masks, a net, the islands it belongs to).
  - Costs (release): a push ~0.1 ms; a cascade through 40 lines at minimum pitch
    ~7.5 ms (~4 pops per line; `deep_cascade_timing`, an ignored test).
- **Hug and push:** a failed shove returns `shove::Stuck { clash, hug }`, `hug` being the
  copper of what the head pushed directly at the root of the stuck cascade
  (`Engine::root` walks `pushed_by` up from the failing pusher; the head's own hit if the
  head was pushing). The head is then laid again round the fixed copper *and* everything
  hugged so far (`lay(…, hug)`), smoothed, and shoved; up to `HUGS` (4) rounds while
  each adds new copper to hug, within the same 40 ms. Only a hug walk that reaches is
  taken; otherwise the leg stops short on the first walk (binary search). Gotcha: a
  line's ends never move, so a dangling track whose end lies in the head's hull can't be
  pushed and gets hugged.
- **Straightening** (`straighten`, `view::straighten_tool`; **Tidy up** in the UI, MCP
  `tidy_up`: settings and keymap keep the `straighten` names): tidies existing chains, as
  a plan (`plan_tracks_with` / `plan_wires_with` → paths for `SetTrackPaths` /
  `SetWirePaths`, ids to `Delete`) that `DocCore::straighten_except` runs in one
  `execute_then` (one undo step, one `segment_tidy`). `StraightenOptions`: `remove_stubs`,
  `remove_loops` (both off by default: deleting is opt-in; tests use `ALL`),
  `chamfer_corners`.
  - Board: per unlocked straight `line::Line`, shortest first, two passes over a
    selection so concentric buses see each other's new bevels (`PlacedChain`, not the
    stale `copper`). Snaps off-centre pad ends, unwinds knots (`router::walkaround_skip`
    as fallback), shortens staircases, aligns to 45°/90°, chamfers corners (midway to the
    first obstacle, or matching a parallel 45° neighbour's spacing), keeping SMD pad
    exits straight and avoiding acute angles at T-junctions. Every candidate passes
    `route_check::check_with` plus a comfort margin to pads, vias and holes it didn't
    already crowd. Stubs: a T-junction at one end and nothing at the other (a same-net
    zone counts as something); loops: another same-layer path ≤ 1.05× as long within 8
    hops (width ignored, on purpose: the preview shows it).
  - Schematic: orthogonal only, chains stop at anything attached (pins, labels,
    junctions, tees, …); candidates are refused if they touch other wires or anchors, and
    scored on bodies crossed, axial pin exits, corners, the 1.27 mm grid and length.
  - Tool: hover previews (`StraightenPreview`, cached by revision, options, targets); a
    click applies. A box goes to `State::Review`: changes are grouped by shared ends
    (union-find, so a stub's removal and its run go together), a click toggles a group,
    Enter applies the rest (`confirm`). Over `MAX_PREVIEW_SEEDS` (128) segments there's
    no preview: `State::Large`, the app asks (`take_large` → `Deferred::StraightenMany`)
    and then `confirm`s or `cancel`s. Also `Action::Straighten` on a selection and MCP
    `tidy_up`.
- **The Route tool with the router:** in Shove and Walk around (`route::Route::routed`,
  Shift forces Highlight) the router's path is the ghost and what a click adds (straight
  segments; the leg's own, arcs included, if unchanged); stopping short shows a marker
  and a click adds up to there and goes on. Shove's pushes are a *route preview* in
  `DocCore` (`set_route_preview` / `clear_route_preview` / `commit_route` /
  `drop_route_preview`): an undo group retracted before each step, with the board
  connectivity from before the edits kept (`route_copper`, `route_revision` for cache
  keys), so snapping and routing never see the pushes; the click runs the leg in the same
  group (one undo step). Gotchas: any other command, undo, redo or save drops (retracts)
  the preview first; anything else changing the document (revision) makes it stale; the
  app drops it every frame the tool doesn't want one (`wants_route_preview`) and counts
  routing as busy (connectivity deferred on large boards). MCP `route {layer, points,
  width, mode}` does the same in one step and returns the path, `reached`, `blocked` and
  the pushed chains.
- **Drag with shove:** `ViewSet::drag_shove` (per window: the app sets it each frame from
  that window's Route tool mode, Shove only) makes a board drag of tracks and vias only
  (`ProjectTarget::edit`, `Move` in an undo group) run `DocCore::drag_shoving`: the
  `Move`, then `router::shove_moved` with the tracks and vias the move changed (its
  ChangeSet, so the band's neighbours push too) as the head, against the connectivity
  from before the drag (`drag_base`, cloned once per drag group: each step is a replay
  from the start, so it stays valid and pushes spring back), the pushes in the same
  group. A failed shove retracts the step and errs; `Interaction::drag_to` then replays
  the last offset that worked and keeps the message (the drag stops at the obstacle).
- **Drag to the clearance** (`track_band::clear_offset`, through `DocCore::clear_offset`):
  dragging a single straight track, not in Shove mode and without Alt or Ctrl. Where the
  track or the ones following it would break a rule at the offset asked for, it goes back
  towards the start to the first place where none does: tries every 0.1 mm (counted from
  the start, so the result doesn't depend on the pointer), then bisects to the nanometre.
  So it stops before parallel neighbours, but hops over a via. Each try is the real move
  (`plan` once, `apply` in a transaction rolled back) checked with `route_check` against
  the board from before the drag (`drag_base`). Something too close at the start already
  only must not get closer. Gotcha: the dragged track gets no nanometre of rounding there,
  or each drag would creep below the clearance. About 9 ms a step at worst on the 10k
  stress board (`edit_bench`).
- **Loose track ends** (`loose_end.rs`; wires: `design/views.md`): `of_track` finds the end of a straight track at the
  pointer that touches no pad, via or track of its island (a zone doesn't count: unlike in
  DRC, an end in a pour can be dragged); on short tracks only the outer third, so the middle
  still drags across. The drag (`Target::stretch`) is an `Update` of the track, or its
  `Delete` at the other end (`LooseEnd::limit`), replayed from the start like every drag.
  Clearance (`clear_offset` with the end) and Shove (`drag_shoving`) work as for a whole
  track. `track_stops`: the other end, and copper of the net on the track's line.
- **Route tool and zones:** a leg ending, or a track starting, inside a zone isn't on
  copper: the tool asks `BoardConnectivity::item_at` (`at` without zones) whether the
  track ends there, which net it takes and whether to show the target. The Zone tool
  starting on a zone does take its net (`at`).
- **Snapping** (`snap_to_copper`): pad and via centres and track ends within the
  tolerance, else the centre of a pad or via under the pointer, else the middle line of
  a straight track under (or within the tolerance of) the pointer, at the grid point
  projected onto it (geometry from the router's connectivity, so a route preview's
  pushes don't move it), else the grid point. Gotcha: tracks between header pins are
  off the grid, so the grid point alone never lands on them.
- **Backspace while routing** (`Route::step_back`) takes back the armed via, else the last
  click's leg, else the start. A leg is one undo step (`Step::undo`, the serial
  `commit_route` returns): it is undone, then laid again up to the corner asked for
  (`Leg::shorter`, `lay_again`; Shove asks the router again, for fewer pushes). A leg the
  router led round that corner goes as a whole: its way round has many tiny sections.
  The rule for all drawing tools is in [views.md](views.md), `step_back`.
- **L while routing** (`next_layer`; Page Up / Page Down name the layer: `go_to_layer`), three ways (`PcbSettings::via_at`, "Via at", Shift+A
  cycles it; saved as the flag `via_at_cursor` up to 0.13):
  - Pointer (default): L arms a via at the leg's end (`via_to`: the layer it goes to;
    L again cycles it, back to the leg's layer disarms; Esc disarms before ending the
    track). The leg stays on its layer; the via is part of the check: Shove gives the
    router's head a via (`router::shove_leg`, it pushes and stops short with the end),
    and `router::check_via` checks what can't be pushed (everything in the other modes;
    Highlight adds a via probe to the leg's). The click commits leg + `AddVia` with the
    preview's pushes in one undo step (`DocCore::commit_route` takes commands) and
    switches the layer; ending on copper drops the via. Ghost: `PcbGhost::Via` at the
    leg's end.
  - Corner: armed the same way, but the via goes to the corner of the leg as asked
    (`Route::turn`, of the unrounded path) and the part after it to the other layer; no
    corner: as Pointer. `router::route_through_via` lays the two parts one after the
    other: the first with the via at its end, then the second with the first as
    `shove::Before`, so one shove pushes for both layers and the first's `Routed` has all
    pushes. A first part that stops short has no second one. Gotcha: snapping and the check
    whether the leg ends on copper are on the other layer then.
  - Leg start: armed the same way, the via at the leg's start and all of the leg on the
    other layer (`Route::start_layer`; `Laid::first` is empty). `router::route_from_via`
    gives the shove the via as a `shove::Before` of one point. No via where one or a
    through-hole pad joins the layers already (`joined`). Gotcha: snapping is on the other
    layer, so the leg's start (maybe an SMD pad) is a snap point of its own.
  - In every position, with the pointer on the leg's start the via is there, and a click
    places just that and goes on. L never changes the board itself, so Shift+A, L and Esc
    work on the ghost at any time until the click.
- **Width wheel:** Cmd+wheel (Ctrl elsewhere) steps the width
  (`PcbPlacer::step_width`, `width_step`: 0.05 / 0.1 / 0.25 mm below 0.5 / 2 / 10 mm,
  from the rules' minimum) from the width it lays now (the net class's if unset),
  setting `PcbSettings::width`.
  - Steps: a mouse wheel (`MouseWheelSource::Wheel`, only set on macOS) steps once per
    event, at most every 40 ms in one direction (`notch_counts`): macOS sends one event
    per notch but accelerates its delta, and some drivers send a burst per notch.
    Elsewhere line deltas are notches already, and a trackpad's points add up (50 a
    step).
  - The canvas collects the steps only with `Canvas::command_wheel` on, and then zooms
    only by pinches (`Event::Zoom`), not by egui's `zoom_delta`: that counts Cmd+wheel as
    zoom, smoothed over the following frames, so skipping it just in the wheel's frame
    still zoomed.
  - `Canvas::flash` shows the width by the pointer for 1.2 s, on one line (a tooltip
    keeps its last width, so a longer text wrapped). The ghost follows because the clash
    key holds the width.
  - `PcbSettings::width == None` is the panel's Use net class width checkbox (the
    field, disabled then, shows `PcbPlacer::track_width`); setting a width (wheel,
    field) turns it off. The tool settings' Width field drags in the same steps
    (`units::drag_steps` over `width_position`, whole numbers being the steps:
    `max_decimals(0)` rounds drags but not typed values).

## Later

Things decided to do later. Remove an entry when it's done; add what a change defers.

- Net labels on arc tracks, vias and zones; pad labels follow the footprint editor's
  pads only as static numbers.
- Fabrication outputs: fab/courtyard Gerbers, Protel file extensions, JLCPCB's rotation
  offsets (their library turns some packages differently: a per-part offset in the
  position file), more assembly services, dielectric layers and impedance in the
  stack-up, assembly variants (several fitted/not-fitted sets per board; "do not
  populate" is one flag today), IPC-D-356 netlist, silkscreen clipped at mask openings;
  in the viewer: the mask area from the outline's
  contour (bounding box today), true clear polarity, G74 arcs, LM, thermal primitives,
  slots in drill files.
- Clipboard: carrying a paste between the schematic and the board.
- Cutouts that split a zone into two pieces (refused today; would need a second zone).
- Routing: diff pairs (routing and shoving them as pairs), length tuning (meanders);
  shoving arc tracks, and the Route tool's arc corner styles while shoving or walking
  round (the router lays straight segments); a leg running along the board edge or a stuck
  shove to the place closest to the pointer (both stop short on the leg); an index of pushed lines (each check scans
  them all) if cascades get deeper; dangling track ends moving with a push (a line's
  ends are fixed, so a free end inside the head's hull makes it unpushable); MCP `move`
  shoving like a drag (a `shove` flag running `router::shove_moved`); shoving
  footprints' copper (moving parts out of the way) and KiCad's "smart pads" (choosing a
  pad's exit direction).
- Net classes: diff pairs and their gap, class colours on the board and ratsnest,
  per-class minimums checked by DRC (track width below the class's), a separate edge
  clearance, schematic directive labels (net class flags) and KiCad's own class rules
  (`.kicad_dru`).
- Routing checks: clearance to zone fills of other nets, checking the vias L adds
  against the next layer's copper only once the layer changes; blind and buried vias
  drawn differently from through vias; per-span via sizes; micro vias.
- Round track corners: corners at pads and vias, between arcs, and live radius editing
  of an existing arc.
- Track drags: a 45° fix-up where a joining track is added (two segments instead of one
  at any angle), also when the dragged track itself shrinks to nothing between its
  neighbours; tees of other tracks onto a moved track's inside don't follow.
- Loose ends: dragging on past the track's other end into the section before it, and arcs.
- Drag to the clearance for arcs, vias, footprints and several tracks at once.
- A move that detaches (KiCad's M versus G): drags always keep connections today.
- Copper graphics inside footprints (from KiCad custom pads) counting as connections.
- Incremental or background zone refill (only zones near the change).
- Zones: hatched fill, a per-pad zone connection override; zones and
  keepouts inside footprints.
- Arc outlines in zone fills (circles are 16–64-segment polygons today).
- Exact courtyard polygons in DRC (bounding boxes today).
- A board drawing frame / fabrication drawing.
- From KiCad board import (skipped and counted today): dimensions, groups, images, text
  boxes, tables, alignment targets, graphics and texts on documentation and user layers
  (user layers in general), net ties, tuning patterns (their tracks are kept).
- Autoplacement and autorouting.
- Reintroduce optional kicad style single line vector font (instead of ttf)
