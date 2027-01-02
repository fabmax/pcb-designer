# Gerber, assembly files and PDF (`gerber`)

## Writing

- **Files** (`gerber::generate`): one Gerber X2 file per layer (copper, mask, paste,
  silk, outline; mm, format 4.6, so coordinates are nm) and Excellon drills (plated: TH
  pads and through vias; non-plated; one per blind/buried span, `-front-in1.drl`, X2
  `Plated,1,2,Blind`, `FileKind::SpanDrill`), named like KiCad's (`Demo-F_Cu.gbr`,
  `-PTH.drl`), and a job file last (`-job.gbrjob`, `FileKind::Job`).
- **Export** (`export`): replaces `<project>/output/gerber/` and `output/assembly/`,
  writes `output/<name>-gerber.zip` (own minimal zip writer, fixed dates; the job file
  is in it) and `export.json` (`Manifest`: files and assembly files with kinds and
  labels, and `design_hash` of board + schematic + library, for "outdated").
  `view::export::gerber` refills, runs DRC (violations are warnings) and needs a saved
  project and an outline. Used by the menu (⇧⌘E), MCP `export_gerber` and
  `pcb-designer export-gerber DIR`.
- Pads are flashes; rectangles and ovals at quarter turns use R/O with swapped sides,
  everything else the `RoundRect` macro with the corner centres pre-rotated (readers
  such as PyGerber ignore the rotation of circle primitives). Polygon pads and zone
  fills are regions; holes are bridged into the outline with cut-in lines
  (`bridge_holes`), never drawn clear, as clear polarity would also erase other copper
  inside the hole. Mask files are written with negative polarity (drawn = opening).
- Dashed outlines are written as their dashes (`Shape::dashes`, a draw or arc each; a
  dot is a zero-length draw).
- Text is written as regions, one per glyph outline (`font::text_shapes`, holes
  bridged like zone fills), mirrored around its anchor on bottom layers
  (`LayerId::is_bottom`, the one rule the editor's drawing and the copper boxes follow too). Glyphs are placed relative to the anchor in f32 and offset in nm:
  board coordinates are too large for f32 at nm precision.
- Copper carries X2 object attributes: `.N` (net, from `BoardConnectivity`) on fills,
  tracks, vias and pads, plus `.P` (refdes, pad name) and `.C` on pads of components.
  `GerberWriter::object` writes `%TO` only when the set changes, `%TD*%` before the
  next set and at the end; regions clear only their aperture function
  (`%TD.AperFunction*%`), as a bare `%TD*%` would also drop the object attributes.
  Values are escaped (`,` `*` `%` `\` and non-ASCII as `\uXXXX`).
- **Job file** (`job.rs`): JSON with the creation time (UTC, from `SystemTime`; no date
  crate), the outline size at the stroke centre line, the copper count, the stack-up
  (`Board::stackup`, Board setup → Stack-up, `Command::SetStackup`, part of `Setup`):
  `BoardThickness`, `Finish` (unless "not specified") and `MaterialStackup` (silk, mask,
  copper and FR-4 between, the copper's leftover thickness split evenly; dielectrics
  aren't modelled; copper is stored in nm and labelled in µm and oz), the board rules and `FilesAttributes` scanned
  from each file's own `TF.FileFunction` / `TF.FilePolarity` lines (Gerber `%TF…*%` and
  Excellon `; #@! TF…`), so the two can't disagree.
- **Assembly** (`assembly.rs`): `-bom.csv` (lines grouped by value, footprint and all
  properties; designators naturally sorted and joined; a column per property key used)
  and `-positions.csv` (footprint origin in board mm as in the Gerbers, rotation as
  placed, Top/Bottom), laid out by the board's `AssemblyPreset` (Board setup →
  Assembly files, `Command::SetAssemblyPreset`, part of `Setup`; MCP `export_gerber
  {assembly}` sets it undoably, the CLI's `--assembly` only for that export): Generic
  (a column per property key), JLCPCB (LCSC number from `LCSC` / `LCSC Part #` /
  `JLCPCB Part #`, any case) and PCBWay (`Manufacturer`, `MPN`, SMD/THT from plated
  holes). Board parts and "do not populate" components (`Component::dnp`,
  imported from KiCad's `(dnp yes)`) are left out; DNP only touches assembly, the
  board keeps their pads. Views draw them faded (`Painter::fade` on the item's
  instances, its fields too) with a `sch_dnp` cross over the symbol body. CRLF and quoted fields, as the
  assembly services' importers expect.
- Checked against PyGerber renders (in a throwaway venv); no files are committed.

## Schematic PDF

- **Schematic PDF** (`gerber::pdf`, `view::print`): our own PDF writer (like the zip
  writer; flate2 for the content streams) draws render `Instance`s as paths: capsules
  as round-capped strokes, rings as strokes between their radii, rects with Bézier
  corners under a `cm` rotation, arcs in quarter-turn Béziers. Runs of triangles of one
  colour (text, polygon fills) become one path with every triangle turned
  counterclockwise: shared edges cancel, so no anti-aliasing seams. Alpha goes through
  an ExtGState per value. `view::print` builds a fresh `View` per sheet (depth first)
  in the light style (`View::styled`), whatever the app shows, with only junction dots of the connectivity
  (`View::set_junctions`: no unconnected rings, findings or overlays) and the user layers
  (`View::drawing`). A sheet without page gets its drawing's bounds and a margin.
  `view::export::schematic_pdf`, File menu, MCP `export_schematic_pdf`, CLI
  `export-schematic-pdf`. Checked with PDFKit renders (no PDF tools in the repo).

## Reading and viewing

- **Reader** (`gerber::reader`): Gerber X2 / RS-274X and Excellon into primitives in nm
  (circles, round lines, rotated round rects, polygons; arcs become segments). Macros
  are evaluated (primitives 1, 4, 5, 20, 21; expressions, `$n=`), LR/LS apply, trailing
  zero omission and inches work. Unsupported things are warnings, not errors (G74, G91,
  LM, thermals, exposure-off primitives). Round-trip tests write a board with rotated,
  mirrored, oval and polygon pads and probe points just inside and outside every pad,
  and grid-sample zone fills against the bridged regions.
- **Viewer** (`view::GerberView`): one scene layer per file, stacked like the board,
  labels and kinds from `export.json` (else the X2 `.FileFunction`). Negative files are
  inverted with i_overlay: the outline file's bounding box minus the openings. Clear
  polarity is drawn in the background colour (our files never use it). `describe` (an
  R-tree over objects, exact `Prim::contains`) names the file, D code, aperture,
  `.AperFunction`, pad (`.P`) and net (`.N`) under the pointer. The reader keeps each
  distinct `%TO` set once (`Image::object_attributes`, objects hold an index).
  The viewer skips files whose kind isn't an image (the job file). The app's Gerber tab (`Tab::Gerber`, not a
  `ViewId`: it has no document) uses its own `Canvas`; MCP `screenshot` target
  `gerber` (optional `layers`) renders the same view offscreen.
- **Finished board** (`GerberView::board` in `view::board3d` → `render::BoardScene`, drawn
  by `render::board3d`, see [rendering.md](rendering.md)): made from the files alone.
  - Outline: the strokes' centre lines chained by their ends (0.05 mm apart still meets),
    nested loops even-odd; without a closed loop, everything's extent. Holes are cut into
    the surfaces per side. A hole crossing the edge (castellation) is cut from the outline,
    its walls plated. Clear polarity is resolved here (other tools' files use it).
  - A hole is open on a side when a mask opening covers its centre, it is wider than
    `TENTED`, or there is no mask file; else the mask covers it (a dimple, and a cap seen
    from the other side). Blind vias end at their layer's height (`Plated,1,2,Blind`).
  - Mask files' shapes are openings whatever polarity they state.
  - Thickness and colours: `job::read_stackup`. `board3d::look` has the materials. The
    tab's Colours menu changes only the pane's copy.
  - Tab: `GerberPane::solid` picks board or layers, `app/src/board3d_ui.rs` is the board's
    canvas. `render_board --board3d YAW,ELEVATION[,ZOOM] --files DIR` renders any folder
    (checked with KiCad's demo boards exported by `kicad-cli`).
- **Outputs in the tree** (`app/src/outputs.rs`): Outputs › Gerber › files and
  Outputs › Assembly › files. Image files open in the Gerber tab; the job file and the
  CSVs are `NodeId::DataFile` and open in the system's app. Outputs › Schematic PDF
  (`NodeId::SchematicPdf`: the newest `output/*-schematic.pdf`) opens in the system's
  app, or exports when missing; it isn't marked outdated (no hash saved with it). Scanned
  when the project folder changes, after an export and when the window regains focus
  (no file watching). "Outdated" compares the manifest's hash with `design_hash`,
  recomputed once per document revision and never while an interaction is running.

## Later

- Finished board: components (3D models), solder paste, inner copper shining through,
  measuring on it.
