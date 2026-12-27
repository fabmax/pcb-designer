# Model and files (`model`)

## Basics

- Lengths are `i64` nm (`Coord`); `Point`/`Size` serialize as `[x, y]`. `Angle` in
  degrees; multiples of 90° rotate exactly. `Transform`: mirror, then rotate, then
  translate.
- Every object has a UUID. `Store<T>` is insertion-ordered and saved as an array;
  re-inserting at the old index restores the order exactly (undo).
- Object JSON uses a `"type"` tag (`"kind"` clashed with labels' own `kind` field).
- Shared helpers: `natural_cmp` (numbers by value, then case-insensitive, then bytes;
  allocation-free, used for every name sort including netlists) and `Fnv1a` (stored
  hashes: `content_hash`, `design_hash`; `of_json` hashes while serializing).
  `kicad::kid` is `Id::derived` of a path of names: imported ids are stable, and
  changing how they are derived changes them.
- Rotation in the editors: R turns by 90° everywhere, Shift+R (`Action::Rotate45`,
  `KeyAction::Rotate45`) by 45° on the board and in the footprint editor only (the
  schematic and symbols stay at quarter turns: pins meet wires at right angles, and the
  KiCad schematic export rounds to them). Board and footprint angles (footprints, their
  fields, pads, images, the placing tools) use `fields::angle`: a degree field (any
  value, dragging is one undo group) with the multiples of 45° in a menu; elsewhere the
  quarter-turn `rotation_combo` stays. Gotcha: non-90° turns round positions to nm, so
  repeated turns can drift by a nanometre.

## Library

- Library: `Symbol` (pins with names unique in the symbol, `Library::issues` flags
  repeats; **no pin numbers**), `Footprint` (pads by name, "1"), `Part` = units (one
  symbol each; units may share one) + at least one variant (footprint + pad →
  `(unit, pin)` map; several pads may share a pin). A placed component draws, along each
  pin, the pads its variant connects to it (natural order, comma-joined) when the pin's
  `show_pad` is on; the symbol editor draws none (a symbol serves several footprints),
  and draws a hidden name in its usual place at half opacity. New, pasted and renamed pins get a free name
  (`Symbol::unique_pin_name`: GND → GND_2, A9 → A10). `map_by_name` connects a pad to the
  one pin of its name, reporting ambiguous and unmatched pads.
- Categories: `Part`, `Symbol` and `Footprint` each have a plain-text `category` (empty:
  none; not written then). There is no list of categories: `Library::categories` derives
  them (parts and symbols share one vocabulary, footprints have their own).
  `Transaction::normalized` trims them, so they match exactly. A part's category is part
  of its content, so "Update from library" takes it. KiCad imports leave all three
  empty. A part made from a symbol (`LibraryDoc::new_part`) takes the symbol's category; after
  that they're independent (several parts may share a symbol across categories).
- Element edits (`editor_core::elements`): `TransformElements {item, elements, transform}`
  and `DeleteElements` move, turn, mirror and delete pins, pads, graphics and texts
  (`model::Elem`) inside a `lib_symbol` / `lib_footprint`, with the rules in one place (a
  mirrored pad turns the other way, a polygon pad's outline mirrors). The library
  editors' drags and keys run them (`view::item::edit_command`); the same functions work
  on a copy (`item::apply`: a paste moved into place). Undo still records the whole
  symbol or footprint. Adding elements, pastes and property edits are `Update`s of the
  whole object (`update_item`): Later.
- Board parts: a `Part` without units (`Part::is_board_part`). Their components have no
  symbols and live on the board only: `PlaceBoardPart` creates component + footprint
  (footprint first, so sync doesn't stage another), deleting the footprint deletes the
  component, `PlacePart` refuses them (and `PlaceBoardPart` normal parts). Every variant
  needs a footprint. A placed part can't change kind (`check_kind_kept`, in `Update` and
  `UpdateParts`).
- `Project::libraries`: external library paths, absolute in memory, stored relative to
  the project folder with `/` (`io::stored_path`, `io::normalize` is lexical).

## Library formats

- Library format 2 (`io/migrations.rs`, `pins_without_numbers`): pins lost `number`
  (`show_number` became `show_pad`). Names: empty or `~` take the number, a repeat takes
  `NAME_NUMBER`; repeats on the same spot (KiCad's stacked pins) merge into the first,
  their pad connections and sim pins moving along (a current probe on a merged pin is
  lost: the schematic file isn't migrated with the library). An embedded part whose
  stored content hash still matched gets the hash of its migrated content (computed on
  the JSON, whose field order is the types'), so it stays "up to date": the library
  migrates the same way. `saved_files` checks this. A variant without footprint
  (`PartVariant::no_footprint`, "No footprint") has no connections; components using it
  are off the board (power flags, logos, KiCad's "exclude from board"). Off-board is a
  choice the part offers, never a free per-component switch.
- Library format 3 (`element_ids`): the graphics and texts of symbols and footprints
  have ids (`SymbolGraphic {id, shape}`, `SymbolText {id, text}`, `FootprintGraphic` and
  `FootprintText` with an `id`; all four lists are `Store`s), so the editors address
  them like pins and pads (`view::item::Elem::Graphic(Id)` / `Text(Id)`): a selection
  survives undo and edits by someone else, where an index pointed at another element.
  Content without ids of its own derives them from the owner and the place in the list
  (`library::element_id`): the migration, the importers and generators
  (`Symbol::push_shape` / `push_text`, `Footprint::push_graphic` / `push_text`,
  `with_elements`), so importing again gives the same ids and a project's migrated copy
  of a part has the ids its library has (the content hash covers them; `saved_files`
  checks both). Gotcha: `push_*` are for content built in order; an editor adds elements
  with ids of their own (`SymbolGraphic::new`), since a place in the list is taken again
  after a deletion. In JSON an element's id may be left out (a new one): MCP's
  `edit_library` also takes a symbol's bare shapes and texts. Old stored hashes follow
  as in format 2.
- Library format 4 (`declared_controls`): a simulation model says that it is a switch
  or a potentiometer (`SimModel::control`: `Option<SimControl>`), where a subcircuit
  with a `state` or `pos` parameter used to be taken for one (a vendor's model with
  such a parameter got a slider). The migration gives the control to what had it by
  that rule, so existing parts and copies in projects keep theirs; the built-in
  generator and the KiCad importer's potentiometer set it; a model made by hand
  chooses it in the part form ("On the schematic"). `SimModel::control()` still asks
  for a subcircuit that takes the control's parameter.

## Schematic

- Schematic: design-wide `Component`s (refdes, value, part, variant), units placed as
  `SymbolInstance`s; every graphic carries its sheet id. A unit of a part with several
  units shows its reference as `U1-A` (`Part::unit_reference`: the unit's name, its
  letter when unnamed); drawing only, `refdes` and netlists stay `U1`. Buses: `BusWire`, `BusEntry
  {pos, dir}` (wire end = `pos + dir.offset()`, a fixed 2.54 mm diagonal).
- Sheets (KiCad's model): one root sheet (no `parent`, named "Schematic") and sub-sheets
  with a `parent`, each drawn once on its parent as a sheet symbol (`pos` = bottom left
  corner, `size`). All in one `schematic.json`. Names are unique among siblings and
  have no `/`; `sheet_path` is `/Power/Regulator` (empty for the root, as in net names),
  `display_path` shows the root as `/`, `find_sheet` takes an id, a path or a unique
  name. `sheet_of(id)` is where an object is drawn (a sheet's symbol: its parent).
- Pages: every sheet has a `Page` (`PageSize`: ISO A5–A0, US Letter/Legal/Tabloid, ANSI
  C–E, `Custom {w, h}`, or `None` for no frame; plus `portrait`), its lower left corner
  at the origin, so content on the page has positive coordinates. The project's
  `TitleBlock` (title, date, revision, company and a multi-line comment, free text; the
  comment's line breaks are its lines in the frame, KiCad's comments 1–9 become lines) lives on
  the root sheet so that `update` and undo cover it; `Schematic::title_block()` reads
  it, `SetTitleBlock` writes it. `page_order` numbers pages: root first, then depth
  first with sub-sheets in `natural_cmp` name order (the Project panel's order).

## Board

- Board: `FootprintInstance` stores only the placement; the footprint comes from the
  component's variant, so variant swaps need no board edit but the texts'. Copper layers
  0 (top)…63, technical layers from 100.
- **Reference and value texts** (`FootprintField`, `board.fields`; `SymbolField`,
  `schematic.fields`): a placed footprint or symbol gets its own copy of each library
  text that is exactly `${REF}` / `${VALUE}` (`is_field_text`), in owner coordinates,
  so it moves, turns and flips with its owner but can be dragged and turned on its own
  (`transform_objects` moves a field alone in its owner's frame; mirroring one alone is
  refused). How a footprint's field is on the board (where, readable, on which layer,
  reading what; `None` when hidden) is `Project::placed_field` / `placed_fields`: the
  painter, Gerber and the design rule check ask it, and `model::fill_fields` fills the
  placeholders wherever else a text is shown. Fields are created and removed with the
  owner (`insert_fields` / `remove_fields`, `insert_symbol` / `remove_symbol`: placing,
  units, sync, board parts, paste); deleting one is refused, hide it instead. Copy takes
  a symbol's fields along; pasted symbols without fields get fresh ones. The drawing
  skips the templates for placed owners (the place ghosts draw them). Fields and
  footprint texts are drawn `Text::upright` (in Gerber too). Hit testing is the
  bounding box of the text's glyphs (`Painter::text`, not the font's line box: that covers
  small parts), which beats the owner's body, but not where the pointer is on a part and
  only within the tolerance of the text. Gotcha: a library edit of the templates
  doesn't reach owners already placed; only another footprint does (`reset_fields`, see
  [commands.md](commands.md), "Sync and parts"). Gotcha: `Text::transformed`
  never mirrors, so a symbol's fields change their alignment when it is mirrored
  (`Text::mirrored`: placing, `Mirror`, an `Update` that toggles `mirror`), else they'd
  cover its body. `SetSymbolTexts` takes places as seen on the sheet.

## Drawings and images

- Drawings: `Shape` (line, arc, circle, rect, polygon) in symbols, footprints, on the
  board (`BoardGraphic`, a layer) and on sheets (`SchGraphic`, a sheet; drawn on the
  Frame layer in the frame's colour, never connected). Every `Shape` has an optional
  `dash: Dash {dash, gap}` (ignored while filled: `Shape::dashes` is `None`); both
  lengths are as seen, a dash's round ends included, so `Dash::along` cuts centre lines
  `width` shorter than the dash (dots when the dash is no longer than the width) and
  `width` longer gaps, the last cut at the end, solid when the pattern is too fine
  (`MAX_PIECES`). The pattern runs on along a path of `Stroke`s (lines and arcs; a
  piece is split at a corner); closed outlines (rect, polygon, circle) stretch the
  period to a whole number of periods (solid when shorter than one). The renderer and
  Gerber draw `Shape::dashes`; hit testing and handles use the whole shape. No colours
  for drawings: they'd mean nothing on the board's layers. `Shape::Rect` has a `radius`
  (0 default, not written; `corner_radius` caps it at half the shorter edge where it's
  used, the stored value stays): its outline is `rounded_rect_strokes` (lines and arcs:
  drawing, dashes, Gerber outline), `rounded_rect_points` its ring (≤ 1 µm off: fills,
  Gerber region, board outline, hit testing); turned by other than quarter turns, or
  exported to KiCad (square rectangles only), it's a polygon (`rounded_as_polygon`).
- Images (`model::image`): an SVG is an `ImageFile` object (`Project::images`, kind
  `Image`: id, file name, the SVG's text) placed by `BoardImage` (a layer, any:
  silkscreen, copper without a net, …) and `SchImage` (a sheet; the frame's colour), each
  with a `Placement` (centre, size, rotation, mirror, invert; flattened into the object's
  JSON). The project folder keeps the files in `images/<name>`; `project.pcbproj` lists
  `{id, name}` of the images something shows (files are never deleted). A missing file
  loads as an empty SVG: a crossed box where it's placed, an `image` DRC finding on the
  board. As an `Object` (clipboard, MCP, undo, recovery) an `ImageFile` carries its text,
  so `list_objects` leaves files out unless asked. Deleting the last copy deletes the file
  object too (undo brings both); a file in use can't be deleted. Paste and `AddImage`
  share a file with the same SVG (`paste_image_file`), else add it under a free name
  (`image::unique_name`, case-insensitive). Copies carry their files in the clip, before
  them. A drag moves an image by its centre (`reference_point`). Board images reject Mirror like
  other board objects; `mirror` is a property
  (Properties, F while placing). Handles: the four corners scale about the opposite one,
  keeping proportions. Tools: `PcbTool::Image` / `SchTool::Image` with
  `view::image_tool::ImagePlacing`; the app asks for the file when the tool is picked
  (`Deferred::PickImage`, `Chosen::Image`; cancel or a bad file goes back to Select).
- Image conversion (`editor-core::art`): `usvg` (no text feature) resolves the SVG into
  paths; they're painted in document order into polygons with `i_overlay` (each path
  simplified with its own fill rule first): paint darker than 50 % luminance is ink
  (union), lighter paint is paper (difference), under 50 % opacity (paint × group)
  nothing; `invert` swaps ink and paper. Strokes: `tiny_skia_path` dash, then stroke,
  then fill. Gradients count as their stops' average, patterns as dark. Clip paths
  (resvg's semantics: the group's transform, then the clip's): paint inside, keep what's
  outside. Curves are flattened to 1e-4 of the document's larger side. Texts, bitmaps,
  masks and filters are warnings. The result (`Art`) is in SVG units, centred, y up;
  `Art::place` scales it to the placement (nm). `convert` caches by (content hash,
  invert). What lies outside the page (`tree.size()`) is cut off. Painter, Gerber
  (`NonConductor` on copper), KiCad board export (filled `gr_poly`s, holes joined by
  `editor_core::bridge`) and the PDF (through the scene) all draw `Art::place`.
  `Art::natural_size`: the SVG's size at 96 px per inch, else 20 mm across.
