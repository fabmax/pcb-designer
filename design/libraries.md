# Libraries, KiCad and LCSC parts

Part sources: KiCad's libraries and projects (`kicad`), the built-in library
(`model::builtin`) and LCSC parts (`easyeda`), plus the import window they share.

## KiCad libraries (`kicad`)

- **Import** of `.kicad_sym`, `.kicad_symdir` (KiCad 10) and `.pretty` (KiCad 6–10).
  Deterministic ids (FNV of library, name, element), so re-imports update in place.
  - Symbols: units from sub-symbols, `extends` merged, power symbols skipped (they are
    power labels here), symbols with hidden `power_in` pins refused (KiCad joins those
    implicitly to the global net of the pin name; none in KiCad's current libraries),
    other hidden pins shown with a warning.
  - Pins keep KiCad's numbers beside the symbol (`KiSymbol::numbers`, for pad mapping
    and `Sim.Pins`). Unnamed (`~`) pins take their number as name, stacked pins (same
    name and spot) merge into one with several numbers, other repeated names become
    `NAME_NUMBER`.
  - Footprints are y-flipped; `B.*` items and `B.Cu`-only pads become `back` ones. A
    pad's mask and paste come from its layer list, its `solder_mask_margin` /
    `solder_paste_margin` become `mask_margin` / `paste_margin` (a footprint-level value
    fills pads without their own; a paste ratio is warned about and dropped).
  - A symbol requested without footprints gets a "No footprint" variant (with a
    warning); one whose footprints all fail to load makes no part.
- **Pad openings:** `Pad::mask_margin` / `paste_margin` (`None`: the board's
  `mask_expansion` / `paste_margin` rule) on top of the `mask` / `paste` flags;
  `fab::mask_margin` / `paste_margin` resolve them for Gerber and the board view. The
  footprint editor draws them on its Solder mask and Paste layers with the document's
  rules (the project's in the Project Library, defaults elsewhere); Properties edits
  them for all selected pads (the field shows the rule until typed, "Rule" goes back to it).
- **The catalog** indexes names only (~0.1 s) and parses lazily. Footprint suggestion:
  the default footprint, else the best `ki_fp_filters` match. `Catalog::ranked_footprints`
  orders up to 300 filter matches by `Fit` (exact, extra pads, missing pins), then
  filter, pad count difference, everyday packages; it reads their pads (cached, ~30 ms
  for 180 footprints). A pick lists them with check boxes (one variant each), hiding
  those missing pins unless asked or none fits; long names truncate so nothing widens
  the window.
- **Download** (`kicad::download`): official GitLab release archives of
  `SUPPORTED_MAJOR` (10), unpacked into `<cache>/kicad/<version>` via a temp folder and
  rename. `<cache>`: `Settings::library_cache`, default `<config>/library-cache`, with
  `lcsc/` for LCSC parts. `settings::migrate_library_cache` moves the old
  `<config>/kicad` and `<config>/easyeda` there at startup (once: only if the target is
  missing). The older `kicad_dir` setting, if set, still wins for KiCad until a cache
  folder is chosen. Gotcha: cancel has its own error; `io::ErrorKind::Interrupted` would
  be retried forever by `std`'s and `tar`'s read loops.
- **Verified** against the full KiCad 9 and 10 libraries (`kicad/tests/all/corpus.rs`,
  enabled by `KICAD_SYMBOL_DIR`/`KICAD_FOOTPRINT_DIR`). 3.6% of parts have a pin without
  a pad, from KiCad's own data.

## The import window

- **Layout:** both sources (`kicad_import::Origin`) draw through
  `kicad_import::source_layout` (areas Summary, Results, Selection, Bottom): a summary
  row of fixed height with **Library settings…** (`ImportAction::Settings` opens
  Settings → Libraries), results 60 % / selection 40 % in exactly the height left above
  the import row (lists scroll inside), and a fixed `status_row` under each table (count
  left, Symbols/Footprints or pages right). Nothing estimates heights, so expanding
  anything never grows the window. Rows that change (spinners, warnings, the LCSC count
  and pages) have fixed rectangles too: the window is centred, so content that outgrew it
  would grow it on both sides and visibly move it.
- **Results** of both sources are tables (LCSC: part, package, manufacturer, number,
  JLCPCB class): `nav_list::column_width` fits a column to the page's widest entry
  (capped), `nav_list::cell` truncates within it, a header row above is indented by the
  row buttons' width.
- **Lists** (`nav_list.rs`, cursor moves in `view::list_nav`): rows select on a click
  anywhere, double click / Enter activates (add a result, toggle a footprint; Space
  too), ↑↓ Home End PgUp PgDn move, Esc returns to the search field, whose ↑↓ and Enter
  drive the results. One selection (`Selected`) across the lists is what the previews
  show (captioned with the names); without one they show the active pick. Adding keeps
  the row selected, so ↓ Enter ↓ Enter adds several. An added item (or an already picked
  symbol added again, which becomes active) is scrolled into view (`Reveal`, the next
  time the list is drawn). A list's focus is a widget under its rows with a focus lock
  filter, as in the Project tree.
- **Previews** (`kicad::preview::PreviewCache`): the first unit of a symbol or a
  footprint, converted as an import would (power and refused symbols too), cached by
  name with errors (LRU, 32 items). The window shows them from a scratch `LibraryDoc`,
  rebuilt when the target changes; it follows the last clicked search result or lone
  footprint, else the active pick. A clicked symbol result shows its first suggested
  footprint. The cache is dropped on rescan and when the window closes.
- **Settings:** downloads, updates, Rescan and added folders live in Settings →
  Libraries (`KicadImport::settings_ui`; `SettingsWindow::ui` gets the `KicadImport`).
  Added folders are saved (`Settings::kicad_folders`, also read by the headless server);
  `--kicad` folders are added for the run only. The import result (summary, failures,
  notes) opens in the same report dialog as a project import (`ImportReport`).

## KiCad projects

- **Import** (`kicad::import_project`, `sch.rs` + `pcb.rs` → `project.rs`): a
  `.kicad_pro` with its `.kicad_sch` (KiCad 6+, `MIN_VERSION` 20211014; a legacy `.sch`
  fails with a message) and `.kicad_pcb` becomes a new, unsaved `Project`, checked with
  `validate`, plus a `Report` (warnings, notes, skipped features with counts). Entry
  points: File → "Import KiCad project…" (report window), a `.kicad_pro` argument,
  `pcb-designer import-kicad PRO OUT`, MCP `import_kicad_project` (the app asks about
  unsaved changes first; the agent gets an error if the user keeps the project).
  - Parts: one per symbol `lib_id` from the schematic's `lib_symbols`, all local to the
    project; one variant per distinct board footprint (content key: pads, sorted
    graphics, non-field texts with rotation mod 180). Footprints edited on the board
    become `Name (2)`. Symbols not on the board get a "No footprint" variant; footprints
    without symbol become board parts (duplicate or `REF**` references renumbered).
  - Schematic: KiCad files are y-down (`common::point(.., true)`), libraries y-up.
    `(mirror y)` → (−angle, mirrored), `(mirror x)` → (180 − angle, mirrored). Single
    `power_in` symbols become power labels (style from `power_style`), `PWR_FLAG` (a
    single `power_out` pin) becomes a power flag. `.kicad_pro` `erc.rule_severities`,
    `erc.pin_map` (KiCad's 12 pin kinds folded onto our 9) and the board's
    `rule_severities` map onto `ErcSettings` / `DrcSettings` where a rule matches.
  - Sheets: every sheet instance becomes a sheet (reused files get ids derived from the
    instance path); sheet pins are laid out by name here, so wires ending on KiCad's pin
    positions are stretched to ours. Refdes from the symbol's `instances`, else the root
    `symbol_instances` (KiCad 6), else the Reference property. Each file's `paper`
    becomes its sheets' page and `to_pages` lifts the content by `common::page_lift`
    (the page height rounded down to the 1.27 mm grid: KiCad pages hang down from the
    origin and its grid starts at their top left). The root file's `title_block` is the
    project's. `common::plain` undoes KiCad's `{slash}`-style escapes. Symbol Reference
    and Value properties (absolute positions) become `SymbolField`s in symbol
    coordinates (`Transform::inverse_point` / `inverse_angle`), hidden as KiCad hides
    them.
  - Board: `aux_axis_origin` (KiCad's drill/place origin) becomes our origin. Pad and
    text angles in `.kicad_pcb` are absolute (minus the footprint's orientation). Back
    footprints are stored mirrored: un-mirrored (negate y and angles, swap F./B. layers
    and chamfer corners), then placed with rotation + 180 on the bottom. Reference/Value
    become `${REF}`/`${VALUE}` templates plus per-instance fields. Zone nets are
    resolved through the pads of the KiCad net (KiCad names like `Net-(R3-Pad1)` differ
    from ours), else kept with a warning. Rules from the Default net class and board
    setup; the other classes with their nets (KiCad 6: `nets` in the class; 7+:
    `netclass_assignments` by name, a string or in 9 a list, and `netclass_patterns`).
    KiCad net names are kept, so they match ours only where the import keeps the name
    (labelled nets).
- **Simulation import** (`kicad::sim`): KiCad's `Sim.*` fields become the part's
  `SimModel` and the component's `ComponentSim`, following KiCad's own rules
  (`eeschema/sim`).
  - Which fields: only the instance's, plus `Sim.*` the library symbol has and the
    instance lacks (never the library's `Spice_*`); KiCad 5 `Spice_*` fields are migrated
    first. R/C/L/V/I with two pins and no fields are inferred from the reference and
    value; a V/I with type DC takes its level from the value; a value that isn't a number
    makes an R/C/L behavioral (`r='expr'`).
  - Pins: `Sim.Pins` maps symbol pin numbers to KiCad's model pin names (`+ -`, `A K`,
    `C B E`, `D G S`, subcircuit ports, or positions for numbered ones); without it, pins
    in sorted number order. Parts of one symbol whose models differ are split (`Q_NPN
    (Q2N2222)`, ids from `lib_id#2`).
  - Library models (`Sim.Library` + `Sim.Name`, `${KICAD*_SYMBOL_DIR}` and `${KIPRJMOD}`
    expanded, `.include`s inlined) are embedded: a `.model` card, or the `.subckt` with
    the cards and subcircuits its lines name (`LibItems`, a token match).
  - Kinds without an equivalent become SPICE lines as KiCad writes them (AM, SFFM, noise,
    random sources, behavioral R/C/L, E/F/G/H, KiCad's raw SPICE device); a pin on
    several model ports (`3=3 3=4`) or a 4-pin MOSFET/BJT gets a wrapper subcircuit beside
    the original (ngspice refuses some nested ones).
  - XSPICE code models (`Sim.Device XSPICE`, card from `Sim.Library`) become a
    subcircuit around `A1 nodes NAME` with the card: KiCad writes a node per pin, without
    brackets, so `xspice_nodes` groups the vector ports of gates (`[ins] out`) and
    bridges (`[ins] [outs]`); `Sim.Params` override the card (rewritten only then: vector
    values don't survive `ModelCard`); bridges are the user's, as in KiCad.
  - `R` `POT` (pins r0, wiper, r1) becomes the built-in `POT` (`r=${VALUE}`, the value
    set to `r`, `pos` in the component's params: ngspice's `potentiometer` code model,
    which KiCad netlists, has the same orientation, 0 at r0). `SW` `V` / `I` (no+, no−,
    ctrl+, ctrl−) become a subcircuit with `S` (`thr`/`his` → `vt`/`vh`) or `W` behind a
    0 V source between the control pins. IBIS, transmission lines and `K` are reported,
    not simulated.
  - Values in fields are SI (`M` mega; `1UF`, `1g`, `100uF;16V` read as KiCad does them
    or better), directives SPICE (`spice_number`: `M` milli). Text items with a known dot
    command (`is_directive`) give the analyses (`.op`, `.tran`, `.ac` oct/lin as points
    per decade, `.dc` of a source), `.temp`, and the setup's extra lines
    (`.include`/`.lib` inlined; `.control` blocks, `.probe`, `.save` dropped).
- **Import tests** (`kicad/tests/all/project_import.rs`): a hierarchical, routed fixture;
  with `KICAD_CLI` and `KICAD_TEMPLATE_DIR` set, every KiCad template is compared against
  `kicad-cli`: schematic nets (`sch export netlist`) and pad positions (`pcb export
  ipcd356`, after removing its constant origin offset). `sim_import.rs`: a fixture with
  each field form; with `KICAD_CLI`, KiCad's simulation demos (pinned commit, fetched
  sparse into `target/kicad-sim-demos` or `KICAD_SIM_DEMOS`) netlisted by `kicad-cli`
  and by us must give every device pin the same operating point (skipped: IBIS; the
  XSPICE counter, whose `d_state` file KiCad's netlist doesn't find either, and whose
  failure takes the shared library down; Q17, which `kicad-cli` can't netlist).
- **Export** (`kicad::export`, KiCad 9 formats: sch 20250114, pcb 20241229, sym
  20241209): `render_project` builds the files in memory, `export_project` writes them
  into a folder that is new, empty or holds `NAME.kicad_pro` (old `.kicad_mod`s of
  `NAME.pretty` are removed first). `sx.rs` is the writer (exact mm from nm). Entry
  points: File → Export KiCad project… (a save dialog names the folder), a library's
  "Export as KiCad library…", `pcb-designer export-kicad`, MCP `export_kicad_project`.
  - Ids are written as KiCad UUIDs; objects KiCad has and we don't (pins of placed
    symbols, pads, field texts, sub-sheet files) get `kid` ids derived from ours, so
    exports are byte-for-byte repeatable. A sub-sheet file's uuid must differ from its
    sheet symbol's (KiCad's hierarchy breaks otherwise).
  - Symbols: one per (part, variant), `Part_Variant` when a part has several; pins are
    numbered by the variant's pads (`pin_numbers`): a pin on several pads becomes stacked
    pins (the extra ones hidden passive), a pin without pad keeps its number unless a
    pad has it. Lib symbol texts turn in tenths of a degree, everything else in degrees.
  - Schematic: `(x, H − y)` with `H` = `common::page_lift` (shared with the import),
    since KiCad's grid starts at the page's top left: content on our grid stays on
    KiCad's. Coordinates round to 100 nm. Mirrored symbols are `(mirror y)` at
    −rotation. Field positions are absolute, their angles relative to the symbol (0° on a
    symbol at 90° draws vertical; the import does the same), and KiCad turns a field's
    justification with its symbol: fields are written centred on the text as we draw it
    (`text_center`, 0.82 cap heights per character). Power ports become power symbols
    `LIB:PWR_NAME` (a hidden power input pin named like the net, our glyph), power flags
    `LIB:PWR_FLAG`, both in the project library too. A `/` in a label is `{slash}`.
    Sheet drawings are graphic polylines, rectangles, circles and arcs. KiCad joins a pin
    (so a power port or flag) to a wire only at the wire's end: wires are split at every
    junction and automatic dot (`Connectivity::dots`), and the dots written as junctions.
  - Dashed lines (board, footprints, symbols, sheet drawings) are `(type dash)`: KiCad
    has no dash lengths of its own (it derives them from the width), so ours are lost;
    Gerbers from KiCad differ there.
  - Board: KiCad's y is down and its page hangs from the origin, so the board is moved
    onto it (`Origin`, its top left 25 mm in, whole mm) and `aux_axis_origin` /
    `grid_origin` mark our origin; the import subtracts `aux_axis_origin`, so round trips
    are exact. Back footprints: orientation = rotation − 180, local y not negated, F/B
    swapped (`lib::Place`, the import's rules inverted). Nets: only the schematic's
    (pads without a pin get none), unlabelled ones named as KiCad 9 names them
    (`kicad_net_names`, from `SCH_PIN::GetDefaultNetName` and the driver sort: names
    without `-Pad` first, then the smallest), so `drc --schematic-parity` is clean. Zones
    unfilled, `min_thickness` the zone's `fill_min_width`; polygon pads are custom pads with a circle anchor inside
    the outline. The edge clearance is
    `min_copper_edge_clearance`, both ways. DNP is the `dnp` attribute only (KiCad's own BOM rule).
  - Footprints carry their symbol's Datasheet and Description (hidden): KiCad's
    schematic parity check compares the fields.
  - Footprint texts: KiCad turns one that would read upside down by 180° around its
    anchor and leaves the alignment, where `Text::upright` swaps it. So the export writes
    them already upright (`Place::text`), and the import takes the angle KiCad ends up
    with (`upright_angle`, unless the text is `unlocked`).
  - Tests (`kicad/tests/all/project_export.rs`): both examples and the hier fixture
    import back the same (nets, pads, symbols, wires, labels, footprints, tracks, vias,
    zones by id). With `KICAD_CLI`: KiCad's netlist has our nets (by KiCad pin number,
    off-board symbols left out, as KiCad does), its IPC-D-356 our pads, schematic parity
    is clean and ERC finds nothing but `power_pin_not_driven`. With `KICAD_TEMPLATE_DIR`
    too (e.g. KiCad's `demos`), every project there is imported, exported and checked,
    ERC against the original's findings.

## Built-in library (`model::builtin`)

- **What it is:** a standard library of generic parts, the file
  `crates/model/library/builtin.pcblib` (4.7 MB of JSON), embedded and parsed once
  (`OnceLock`, callers get a clone). Each part is one symbol with its packages as
  variants, the common one first (placing takes the first).
- **Read-only** in the app and for agents (`LibraryDoc::builtin` sets
  `DocCore::read_only`, which refuses every edit): it has no file to save to. Its editors
  leave out the drawing tools, disable the properties and offer "Save a copy…". Placing a
  part copies it into the project's library, which is editable.
- **Contents:** `Resistor`, `Capacitor` (chip, disc), `Capacitor_Polarized` (tantalum,
  SMD electrolytic, radial), `Inductor` (chip, shielded power), `FerriteBead`, `Fuse`,
  `Diode`, `Diode_Schottky`, `Diode_Zener`, `TVS`, `TVS_Bidirectional` (SOD, MiniMELF,
  SMA/B/C, DO-35/41/201AD), `LED` (chip, 3/5 mm), `NPN`/`PNP` (SOT-23, SOT-223, TO-92),
  `NMOS`/`PMOS` (SOT-23, SOT-223, DPAK, TO-220), `Conn_01x01`…`Conn_01x40` (pin header
  straight / right angle / SMD, socket; JST PH/XH 2–8, SH 2–6, screw terminals 2–4) and
  `Conn_02x01`…`Conn_02x20` (headers, socket; odd pins left), `Crystal`,
  `Crystal_GND24`, `TestPoint`, `SW_Push`, `SW_SPST` / `SW_SPDT` (slide switch CK
  OS102011MS2Q), `Potentiometer` (Bourns 3386P), board parts `MountingHole_M2`…`M4`
  (plated / plain) and `Fiducial`; hand-made `OpAmp`, `LM358`, `AMS1117-3.3`,
  `AP2112K-3.3`, `LM7805`.
- **Logic** (`generate::logic`): `74HC00`, `02`, `04`, `08`, `14`, `32`, `86` (a unit per
  gate plus a power unit, distinctive-shape symbols with pin names hidden; the 74HC00
  was hand-made until 0.9, so projects with that one don't find it in the library any
  more) and `74HC74` (two flip-flop units plus power), `74HC595` (one unit), in DIP and
  SOIC. Units of one kind share a symbol (`NAND gate`, `Logic power`, `D flip-flop`; the
  hand-made LM358 shares its amplifier): pins have no numbers, so the units' symbols are
  identical. Active-low pins are named with `~` (`~CLR`, `~OE`): there's no overbar
  markup, and a bubble on a shortened pin pushes the pin's name onto the body edge.
- **Categories:** `PartSpec::category`, also set on the part's symbol. Footprints are
  "SMD" or, with any plated through-hole pad, "Through hole" (`Fp::pad_category`),
  unless `Fp::category` overrides it (mounting holes and the fiducial are
  "Mechanical"). Hand-made parts carry theirs in the file. The `categories` test checks
  them all.
- **Generated** (`builtin::generate`): `fp::Fp` builds footprints with silkscreen
  clipped clear of the pads (lines `fp::SILK` = 0.15 mm wide, the minimum most fabs
  print; generators use the constant, not literals) and a courtyard around everything,
  `sym::Sym` symbols; IPC-7351B nominal lands for standard packages, vendor-specific
  ones say "generic land pattern, check the datasheet".
  - Generated ids are FNV hashes of names (`gid("part/Resistor")`, `fp/NAME/pad/I`,
    `sym/NAME/pin/N`) in their own range (`is_generated`), so renaming gives new ids.
    `Sym::pin` takes a key besides the name (the pad it maps to in the usual package, or
    the name), which makes the id (`sym::pin_id`); `Map::ByKey` connects pads to the pin
    keyed with their name, `Map::Pairs` (pad name, key) for package-specific pinouts (a
    pad name may repeat: SOT-223's tab is pad "2" too). Logic parts list each unit's
    pads in pin order.
  - `cargo run -p model --example gen_builtin` rewrites the generated items and keeps
    the others; `bundled_library_is_up_to_date` fails until it's run. Tests also check
    pad spacing, courtyards, silkscreen off copper and symbol pins on the 2.54 mm grid.
- **Hand-made** parts: `gen_builtin edit FILE` writes a copy with `EDIT_LIBRARY_ID` (the
  bundled id is refused next to the Built-in library), edit it in the app or through MCP
  (`edit_library`), save, `gen_builtin take FILE` merges it back (edits to generated
  items are reported and dropped). They use generated package footprints
  (`SOIC-8_3.9x4.9mm_P1.27mm`, `DIP-8_W7.62mm`, `SOT-23-5`, `SOT-223-3_TabPin2`,
  `TO-220-3_Vertical`) by name.
- `cargo run -p mcp --example render_builtin -- OUT PREFIX…` renders contact sheets
  (board and schematic) of the parts whose names start with a prefix, one component per
  variant.

## LCSC parts (`easyeda`)

- **Source:** EasyEDA Pro's web API, undocumented, no login (`api::Client`, desktop
  only: `ureq`; the browser can't reach it). Search `POST /api/v2/devices/search`
  (`uid=path=lcsc`: LCSC parts only; hits carry `product_code`, `attributes` with
  `Manufacturer`, `Supplier Footprint`, `JLCPCB Part Class`). An LCSC number: `POST
  /api/v2/devices/searchByCodes` (`codes[]`) → device uuid → `GET /api/devices/{uuid}`
  (attributes `Symbol`, `Footprint`: component uuids) → `GET /api/v2/components/{uuid}`:
  the document in `dataStr`, or at `dataStrId` AES-256-GCM encrypted (hex `key` / `iv`
  beside it, tag last) and gzipped (`api::decrypt`). Footprints come encrypted, symbols
  inline.
- **Licence:** every document's `HEAD.license` is EasyEDA's copyright notice (source
  must be named and linked, notice kept). Imports keep it verbatim in `Attribution`
  (source "JLCEDA/EasyEDA Official Library", or "EasyEDA, by NAME" for user uploads;
  links to lceda.cn, easyeda.com and the LCSC page). Their data is never committed: tests
  use hand-made documents (`tests/all/convert.rs`), `EASYEDA_LIVE=1` runs `live.rs`
  against the API; the `fetch` and `convert` examples write parts and a `.pcblib` to
  look at locally. Notices are bilingual sections `【中文/English】中文。English.`: stored
  verbatim (they forbid changes), shown a paragraph per section
  (`fields::notice_sections`). The desktop UI finds glyphs its fonts lack (CJK) in the
  system's fonts (eframe's `system_fonts` feature); the browser and the canvas font
  (SDF) have none.
- **Documents** (`doc::Doc`): one JSON array per line, kind first.
- **Symbols** (`symbol.rs`): 10 mil units, y up; records after a `PART` are a unit;
  `PIN [id, shown, _, x, y, length, rotation (= our direction)]` with `ATTR [id, parent,
  key, value, key shown, value shown]` children `NAME`, `NUMBER`, `Pin Type` (IN, OUT,
  BI, …; Undefined → passive). Pin names as with the KiCad import and the format 2
  migration: a pin without a name takes its number, a repeat on the same spot is stacked
  onto the first, a repeat elsewhere gets its number (`model::numbered_pin_name`: `NC`,
  `NC_6`; the first keeps the name). Pins sit on a 50 mil grid: each unit moves by its
  pins' most common offset from the 100 mil grid. Graphics: `POLY` (a repeated first
  point closes it), `RECT`, `CIRCLE`, `ELLIPSE`, `ARC` (three points), `TEXT`; styles
  are ignored (outlines, our widths). Numbers stay beside the symbol for the pads, as in
  the KiCad import.
- **Footprints** (`footprint.rs`): mil, y up. `PAD [id, locked, net, layer (1 top, 2
  bottom, 12 through), number, x, y, rotation, hole (null, ROUND w h, SLOT w h; size 0:
  none), shape (RECT w h radius %, ELLIPSE, OVAL, POLY path in footprint coordinates),
  _, hole offset x y, hole rotation (a slot turned 90° swaps its size), plated, _, mask
  ×2, paste ×2]`. Pad mask/paste values are ignored (unverified; -3937 appears as
  "unset"), the board's rules apply. `POLY [.., layer, width, path]` and `FILL [..,
  layer, width, _, [paths]]`; paths `x y L x y … ARC sweep x y` (counterclockwise
  positive, checked on SOIC notches), `CIRCLE x y r`. Layers: 3/4 silk, 5/6 mask, 7/8
  paste (a pad under paste drawn this way gets none of its own), 9/10/13/48/49
  fabrication (fills as outlines), 50–52 (3D pins, model) quietly dropped, others
  reported. No courtyard in EasyEDA: a rectangle around pads and body, 0.25 mm out;
  `${REF}` above on silk, `${VALUE}` below on fab.
- **Parts** (`part.rs`): name = manufacturer part number, prefix from `Designator`, value
  from `Value` else the name; properties `LCSC` (what the JLCPCB BOM reads),
  `Manufacturer`, `MPN`, `Datasheet`, `JLCPCB part class`. Manufacturers lose their
  Chinese name in brackets (`part::manufacturer`: short names in the table and in BOMs).
  Ids `Id::derived` of the LCSC number (parts, symbols, pins) or the footprint uuid
  (footprints are shared between parts), so re-imports update in place.
  `cache::Cache`: fetched parts as files, the `fetch` example's layout.
- **Fetching** (`session::lcsc::Lcsc`: the client and the cache folder,
  `<cache>/lcsc/`): `search`, `count`, `fetch` and `import` are background jobs,
  `search_now` / `import_now` blocking forms; `session::imports::lcsc_fetch` is the one fetch and
  convert step.
- **Window** (`app/src/lcsc_import.rs`, desktop only): the import window's second
  source; the window owns `LcscImport`. One search field at the top serves both sources
  (`KicadImport::query`); `LcscImport` sees a changed query and searches 400 ms later
  (also a query typed on the KiCad side, once LCSC is shown); only the latest query's
  answer is shown. Totals come from `facets.lcsc`: `count` and `totalPage` include
  users' parts. The selected result is fetched (one at a time) through the cache and
  converted for the previews. Import fetches all picks in a job that `KicadImport::ui`
  polls every frame, also with the window closed or on the KiCad source; the app
  converts them and inserts them like a KiCad import (`import_into`, same report).
- **Settings → Libraries → Include LCSC parts** (`no_lcsc`, default on): off, the source
  switch, the Parts panel count and the MCP tools are gone (`kicad_import::lcsc_enabled`,
  a global flag: the agent host checks it too) and no request is made; the headless
  mode gets no cache folder (refused). One menu entry, "Import parts…", opens on KiCad.
- **MCP:** `search_lcsc` and `import_lcsc` (deferred `Request`s, `Host::lcsc_search` /
  `lcsc_import`). The app answers searches from a background thread; an import is
  fetched in the background (`Agent::lcsc_imports`), then `Agent::lcsc_fetched` hands it
  to the main thread as `lcsc_import::Done::Agent`, which inserts it and answers. The
  headless host fetches and inserts in place (`HeadlessHost::lcsc`; `None`: refused).
  Tests fill a cache with `easyeda::samples` (hand-made documents) and point the API at
  an unreachable address.

## Later

Things decided to do later. Remove an entry when it's done; add what a change defers.

- Categories: a category field in the KiCad import window, dragging items onto a
  category folder, setting the category of several selected items at once, category
  suggestions from all open libraries (only the item's own library and the Built-in
  library today).
- Built-in library: more potentiometers (Bourns 3362P, TC33, panel RK09), SMD tactile
  switches (6×6, 3×4), toggle switches, HC-49 SMD crystal, USB-C (USB 2.0) and Micro-B
  receptacles; 1.27 / 2.00 mm pin rows, RGB LEDs, dual diodes (BAV99), resistor arrays,
  crystal oscillators, barrel jacks, more logic and regulators. Check the generic land
  patterns (power inductors, SMD electrolytics, DPAK, JST, screw terminals) against
  datasheets.
- Footprint wizards.
- Circular pad arrays.
- Pad paste ratio (KiCad's `solder_paste_margin_ratio`, warned about on import) and
  footprint-level mask/paste margin defaults (the import copies them into the pads).
- KiCad import: pins a multi-unit symbol's units share (KiCad's unit 0) land on the
  first unit only, so wires and no-connect flags at them on the other units dangle (seen
  in KiCad's `complex_hierarchy` and `tinytapeout` demos).
- KiCad export: power flags where KiCad's ERC wants them (nets powered only by power
  ports), KiCad's standard power symbols (`power:GND`) instead of our own, filled zones,
  exclusions, custom pad primitives other than one polygon, De Morgan and alternate pins.
- LCSC import: stock, price and basic/extended status beyond the search rows (a JLCPCB
  API), offline search of the cache, 3D models, the browser (needs a proxy: no CORS).
- KiCad import: back-side footprint content, text boxes, De Morgan bodies, alternate pin
  functions, exact oval drills, 3D models.
