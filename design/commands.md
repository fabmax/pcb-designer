# Commands, undo and sync (`editor-core`)

## Commands and undo

- Serializable `Command`s (`"command"` tag) are the only way to change a project. Each
  runs in a `Transaction` with object-level before/after snapshots; on error it rolls
  back. Schematic → board sync runs in the same transaction, so one undo reverts both.
  Tests check byte-identical files after undo all / redo all.
- The `ChangeSet` drives incremental updates. The `Setup` (layers, rules, ERC and DRC
  settings) and the library list ride along as before/after (`setup`, `libraries`;
  `board_setup_changed`, `erc_changed`, `drc_changed` say which part); views ignore them. Gotcha:
  `ChangeSet::coalesce` (also behind `then`, which merges grouped commands into one undo
  step) folds only updates into an earlier change of the same object. Removals and
  re-insertions keep their event order, because undo re-inserts removed objects at
  their stored index: an object updated, then removed, becomes one removal where the
  removal happened; one removed and inserted again stays two changes (it is appended).
  `then` takes `self` (history grouping takes the top entry's set, no copy per drag
  frame; `coalesce` still walks the whole list). If undo or redo finds a change's
  object missing (history and project diverged, a bug), it logs and skips that change
  instead of panicking.
  `Change::affects_connectivity`: schematic changes always; library edits only when
  pins, pads, units or variants change.
- Several commands as one step: `Editor::execute_all` (`DocCore::execute_all`) runs them
  in one transaction: one undo step, and when one fails nothing changes, the history
  included (no redo step of the first half, the redo steps there stay). Each step makes
  its command from the project as the earlier ones left it and runs like a command of
  its own (`Transaction::next_command`: tidy, sync and `delete`'s "already gone" see that
  command's changes only). MCP's `execute`, `LibraryDoc::execute_all` and the paired
  settings commands use it. Undo groups (`execute_grouped`) are for interactions that
  grow over frames (drags, the route preview), not for batches: undoing a half-run group
  leaves it on the redo stack. Net class sizes in a batch come from copper built for
  that command (`with_class_sizes`).
- Settings that aren't objects (`Setup`) are replaced whole inside the transaction, but
  commands should change one thing: besides the simulation's (see [simulation.md](simulation.md)),
  `ExcludeFindings` / `IncludeFindings {check: erc|drc}` edit exclusions by key
  (`Command::exclusion_edits`, `DocCore::set_exclusions` for a list edited as a copy)
  and `AssignNetClass` a net's class. A command that sends a whole blob back
  (`SetDesignRules`, `SetErcSettings`, …) overwrites what someone else (an agent, the
  GUI) changed since it was read: fine for a form that is the only editor of its part,
  not for single toggles. Later: severities and net classes one at a time.

## Moves and tidying

- `keep_connected` on `Move` / `Rotate` / `Mirror` / `FlipSide`: a plan is made from the
  geometry *before* the move, then applied after it. `rubber_band` (wires, buses
  separately): unmoved wires at moving points follow (orthogonal ones shift sideways,
  far end stretched or doglegged); an end of a moved wire on something staying put (pin,
  label, power flag, junction, entry, sheet pin, branch, a collinear or diagonal neighbour, a wire's
  inside) is *held*: an orthogonal wire keeps its direction and a dogleg joins it back,
  others stretch; a single perpendicular neighbour follows instead. Unmoved wire ends,
  labels, power flags and junctions on a moved wire's inside slide across with it; stationary pins,
  sheet pins and entries' wire ends there get a new wire to it (`Plan::stubs`; wires
  only, buses leave their entries). Merging what the
  move left collinear is `segment_tidy`'s (below). `track_band`: track ends inside moved pad/via copper
  (`copper::footprint_copper`, grid-indexed ends) follow; a straight follower moves
  along and its far end slides along a single straight, non-parallel, unmoved neighbour
  (`slide`, refused if the track would turn around), else it stretches; ends of
  moved tracks on staying copper or neighbours slide the same way or get a joining
  track. A neighbour passed completely is removed and the end slides on along the track
  after it; if that is parallel, or nothing can be slid along there (pad, via, branch, arc,
  a locked neighbour, another moved track's old end: `BoardPlan::pinned`), the neighbour
  stays, mirrored about the moved track's direction. It comes back when a drag retreats
  because each step replays from the start. Gotcha: both ends of a moved track are
  worked out before either is set (`slide_or_join`): one may slide past where the other
  still is. Sheet symbols drag their pins' wires. Gotcha: everything scanned per command
  is limited to the points involved (`attach_counts` with a `wanted` set) — a full pin
  scan per step made symbol drags 10× slower.
- **Segment tidy** (`segment_tidy`, run by `Editor::execute_grouped` after every
  command; wires and buses per sheet, tracks per copper layer): around the points the
  command changed, overlapping collinear segments become one, a segment is split where
  another's end or a junction (wires also: a power port or flag, and a pin, sheet pin or entry's wire end, from
  `Kind::pins_in`; other labels have no dot and don't cut; buses aren't cut at their entries; tracks: a via) lies inside it, and collinear segments
  meeting with nothing else attached are joined (wires: `attach_counts`; tracks: no pad
  or via copper covering the point; no tee). So a T always ends wires, and four ends
  meeting stay four (joined they'd only cross, unconnected). Tracks: only straight ones,
  and they become one only with the same width and lock (`Seg::class`; a wider track on
  top stays, its ends split the one below); arc ends still count. `Command::tidy_keep`
  says which ids survive: a move's moved segments are never split or dropped (a drag
  replays its Rotate and Move with the ids it started with); moves without
  `keep_connected` (a carried paste's steps) and `SetTrackPaths` (shoves, several per
  step) skip the tidy. A shove drag step runs its Move and pushes as one transaction
  (`Editor::execute_then`), tidied after the pushes: tidied after the Move alone, a track
  dragged onto another merged with it before the shove could push it. The kept id:
  moved, else untouched, else changed, else new. Gotcha: only segments reaching into the
  box around the changed points are indexed, and `attach_counts` / `pads_near` skip
  symbols and footprints farther than the library's longest pin or pad reach from it; a
  full scan per command made the 10k stress sheet 8× slower to build and drags 3× slower.
  A changed symbol's pins come from its before and after objects; a deleted one's
  component is gone from the project, so `points_of` finds it among the removed
  objects. Wires saved before pins, ports and flags cut them stay whole until an edit
  nearby, so readers of a project (the KiCad export) can't count on the cuts.
- `MoveToSheet {ids, sheet}` keeps ids (so components keep refdes, footprints, routing).
  A symbol takes its fields and the no-connects on its pins (`query::pin_positions`);
  unlisted wires stay. A sheet re-parents with its subtree, refused below itself,
  renamed like a copy on a clash. No net repair: the app counts renamed nets in the
  status bar. Gotcha: a moved sheet keeps its symbol position, which may lie off the new
  parent's page.

## The document and its views

- `editor_core::DocCore` is an open project without anything to draw it: the `Editor`,
  the path, `revision`, `read_only` (the Built-in Library: every command fails with a
  reason), `load_issues`, and what is derived and kept up to date: `Connectivity`,
  `BoardConnectivity` (`update_connectivity(busy)`, deferred while a drag is busy and
  they take long), the last `DrcReport` (rechecked after board changes), the route
  preview's edits and the shove drag's base, net class sizes for `AddTrack` / `AddVia`.
  Commands run through it (`execute`, `execute_grouped`, `execute_all`, `undo`, …), not
  through the `Editor` alone: that skips read-only and the class sizes.
- What shows a `DocCore` follows it by its **change log**: every change set in order
  with a running number (`log_end`, `changes_since(seen)`; the last 256, a follower
  further behind starts over from the project as it is) and a generation per derived
  value that goes up when it is recomputed (`connectivity_gen`, `copper_gen`,
  `drc_gen`). `view::ViewSet` (the views of the sheets and the board, the text being
  edited in place, the simulation overlay) is such a follower: `ViewSet::sync(&core)`
  applies the sets it hasn't seen, then the connectivity, copper and DRC markers whose
  generation moved. Several sets can follow one core (a set per window:
  `view_set.rs`). Gotchas: a set is applied against the project as it is *now* (several
  may have piled up: `apply_objects` redraws by id from the current state, so that is
  fine, but don't read "the object after this change" from the project while applying);
  a `ViewSet` draws its views when they are first looked at (`ViewSet::undrawn`,
  `is_drawn`; `sync` does nothing before): a document nobody looks at (a library's, the
  headless host's until an agent asks for a picture) draws none, and views drawn late
  are drawn from the project as it is then.
- Who holds what: the session holds the `DocCore` (`Session::project.doc`), a window its
  `ViewSet` (`WindowState::views`, `HeadlessHost::views`). Code that edits takes
  `&mut DocCore` and knows nothing of views (the placing tools, the clipboard, MCP's
  commands); code that needs a view takes it or the set as well. **Nobody tells the
  views about an edit: what reads a view syncs first** (`ViewSet::view(core, id)`,
  `view_mut`, `target`, the text edit, `restyle`, …; the check is a few comparisons
  when nothing changed), so a view can't be read stale against a newer project (its
  index would name objects that are gone). The one unsynced reader is
  `ViewSet::drawn(id)`, for code right after a sync without the core at hand
  (`ProjectTarget`'s `&self` queries: it syncs when made and after each of its edits).
  The shell calls `set_busy` and `sync` once per frame after
  `core.update_connectivity(busy)` (its result says whether to repaint). A set given
  another core starts over (`DocCore::instance`, unique per process: a project opened
  in place of the last; the app makes a new set anyway). `view::export` (`gerber`,
  `schematic_pdf`) are functions of the core.
- `view::Document` is a core with one set, for tests, examples and the command line
  (the app doesn't use it). It derefs (mutably too) to the core, and keeps the set in a
  `RefCell` so that `view(&self)` can sync: it returns a `Ref<View>` (pass `&doc.view(v)`
  where a `&View` is wanted; drop it before editing). `execute` is forwarded so that
  `doc.execute(f(doc.project()))` borrows.
- The placing tools don't start the in-place edit of a text they place (that is a
  view's): `sch_tools::Placed::text` and `PcbPlacer::take_new_text` hand a `NewText` to
  the shell, which calls `ViewSet::begin_new_text`.
- A press while a text is typed only finishes it, in every editor and with the Text tool
  too (the next press places a new text). The shell commits the edit on that press
  before the tool sees it, so it notes `typing` first and passes it in the target
  (`SchTarget` / `PcbTarget::typing`): the Text tool then neither ghosts nor places.

## Sync and parts

- Sync (`sync.rs`): a component is on the board exactly when its variant has a footprint.
  It checks changed components *and* the components of changed parts (a part edit can
  take a variant's footprint away), then adds placements in the staging area or removes
  them; copper at removed ones stays. New placements go to the staging area right of
  the outline (`sync::Staging`): a skyline of 1.27 mm columns, 100 mm wide, each holding
  how far down it is taken; a footprint (`query::footprint_extent`: pads, graphics, texts
  as boxes, plus a margin) goes where it sits highest, then leftmost, its origin on the
  1.27 mm grid. Footprints already reaching into the area take their room (prefiltered by
  the library's largest reach: an extent per board footprint per placement made the 10k
  stress build 2× slower). A skyline keeps no holes: room freed above other staged
  footprints (one moved onto the board) isn't reused. It keys on `variant.footprint.is_some()`, not on
  the footprint lookup, so a dangling reference never deletes placements.
- When a component's footprint became another one (its variant changed, or the variant's
  footprint did: `footprints_before` reads it from the transaction), sync also puts its
  reference and value texts where the new footprint has them (`command::reset_fields`).
  They keep their ids and whether they're hidden, not a size or place set by hand.
- `ImportParts` / `UpdateParts` carry `PartBundle`s (part plus exactly the symbols and
  footprints it references, checked by `check_bundle`), built by `Library::bundles`,
  which also sets the part's `source`. Use `Command::import_parts(&lib, ids)` rather
  than cloning a library into the command.
- `UpdateParts` replaces project parts by the library version (variant kept by id, then
  name). It refuses when placed units would disappear; `check_part_still_fits` guards
  `Update` of a used `LibPart` the same way.
- Part states (`query::part_statuses`): the stored `source.content_hash` is compared
  with the library's hash and with the copy's own → up to date, library changed,
  modified locally, both changed, library missing, removed from library, local.
- `query::unused_library_objects` lists unused parts, then the symbols/footprints only
  they need; deleting in that order passes the in-use checks.

## Integrity

- Integrity (`model::integrity`): `Project::check_object` is the one rule set an object
  must satisfy against its project: the objects it refers to exist (sheet, component,
  owner, image, a part's symbols and footprints), its layers are the board's (copper for
  tracks, vias and zones) and its values are usable (via drill below its diameter, a
  track's width, three corners for a zone or keepout, image and sheet sizes). The match is
  exhaustive: a new object kind has to say what it needs. `Insert`, `Update`, `Paste`
  and the adding commands that build an object (`AddVia`) check through
  `command::check_references`, which adds the rules about a *change* (`check_sheet`: a
  sheet keeps its parent, one root, sibling names). `Project::validate` runs it over
  every object, plus the rules between objects (one footprint per on-board component,
  the sheet tree, `Library::validate`): the KiCad project import refuses on issues, and
  `DocCore::open` keeps them in `load_issues` (the app opens the project all the same,
  logs them and says so in the status bar). Gotcha: `Move` and friends don't re-check,
  so an object that broke a value rule before it existed (an old file) still moves; a
  raw `Update` of it must fix it.
- `Update` validates references and keeps ownership fixed: a footprint's or symbol's
  `component` can't change, and a symbol can't take a unit its component already has
  placed (checked against the project before the update, so two symbols can't swap
  units in one `Update`).
- `SetComponent` refuses an empty or already used reference (except ones ending in `?`,
  which annotation numbers later).

## Clipboard

- Clipboard (`clip`): a `Clip` is versioned JSON (`pcb_designer_clip`, a `domain` tag,
  the `anchor` it is held by) of whole objects in their original coordinates.
  Schematic clips carry the parts their symbols use (components come first). `Paste`
  gives new ids, keeps a refdes if it's free (so cut + paste keeps it) else the next
  one, imports missing parts (present ones win), then moves everything by
  `at - anchor`. Library item clips (pins, pads, graphics, texts) are pasted by
  `view::item::paste_elems` as an `Update` (the copies get ids of their own). Version 3:
  an older clip is refused.
  - A sheet symbol is copied with its sheet tree (`Sheet` objects parents first, then the
    sub-sheets' contents). Paste maps old sheet ids to new ones, names a top-level copy
    like `unique_sheet_name` (amp → amp2 → amp3) and drops copied title blocks. Only the
    top-level objects move by the delta (`placed`); sub-sheet contents keep their places.
  - Board clips carry board-part footprints with their component, fields and parts (a
    `library`, imported on paste). Footprints of schematic parts are left out and counted
    as skipped: they follow the schematic.
  - `Duplicate {ids, delta, count, increment}` is copy + paste in one command (MCP's
    duplicate), `count` times. `increment` raises the last number in the names of the
    listed labels (not of power ports, buses and labels inside copied sheets).
