# App (`app`)

The egui shell. How windows and projects share state is in [windows.md](windows.md);
this file is what one window shows and how.

## State and tabs

- **Who holds what:** a window's code runs on `WindowCtx { app: AppState, proj:
  ProjectState, win: WindowState }`. The project document is `doc()` / `doc_mut()`
  (`proj.session.project.doc`, also edited as the Project Library). The tab tree is drawn
  by `TreeBehavior`, which borrows the window's fields one by one; what it can't do
  itself becomes a `Deferred` (close or move a tab, enter a sheet, an item tab opening
  another item, a context menu pick, Gerber and plot actions), handled right after the
  tree is drawn.
- **Tabs:** sheets, the PCB, library items, Gerber and simulation outputs. Every tab
  closes. A closed view keeps its pane (camera, selection); `show_view` / `insert_tab`
  reopen it in its remembered group (`view_groups`). Gotcha: `TileId`s are sequential,
  so `set_layout` clears `view_groups`. A sheet's tab has its name, the root's is
  "Schematic"; View → Side by side splits sheets and PCB. Panels and tab groups are
  rounded, with 6 pt gaps of window background.
- **Panes** (`Panes`): one per view, made on first use; sheet panes share their grid.
  `sheet_view()` is the sheet worked on (the active one, else the last shown): new
  sheets, placed parts and `focus_schematic` go there. After a revision change
  `close_missing_sheets` closes tabs and drops panes of deleted sheets. Hovering a
  sheet's canvas while placing moves `SchPlacer::sheet` there (`switch_sheet` clears the
  old preview). Double-clicking a sheet symbol opens its tab; deleting a non-empty sheet
  asks first (`confirm_sheet_delete`).
- **Library item tabs** (`library.rs`): a `LibraryEditor` is a loaded library (document,
  issues, message) with its `ItemTab`s, at most one per part, symbol or footprint
  (camera, selection, tool, array mode, part form). Libraries have no tab of their own.
  `ItemEditor` borrows a tab with its library (`LibraryEditor::editor`,
  `WindowCtx::editor`) and holds the editing code. Tab ids (`Tab::Item`, `Focus::Item`)
  are unique in the run. Undo is the library's, shared by its tabs; undo and redo bring
  the tab of an item they changed to the front (`front_tab_of`). A tab never shows
  another item, except the preview: "Edit footprint" and "New part" set
  `ItemTab::navigate` for another tab.
  - `open_item` is the one way in: the item's tab if it has one, else the preview tab
    (its tile gets a new `ItemTab`, even across libraries; it may hold a simulation's
    output, "Output tabs" in [simulation.md](simulation.md)), else a new tab after the
    one used last. A single click or arrow key in the Project panel previews
    (`project_panel::preview`), Enter and double-click open, everything else opens
    normal tabs, agents open none. A preview covering the focused tab takes focus (else
    focus falls elsewhere and the Project panel's selection follows it away).
  - A preview becomes normal on a double-click of its tab or an edit in it: the
    library's revision is compared around the tab's canvas (`pane_ui`), panels and
    actions (`keep_if_edited`), so undo, MCP and Project panel edits don't count.
  - `Settings::max_library_tabs` (1–50, default 10) counts item tabs of all libraries.
    `item_tabs::to_close` picks hidden before visible, least recently used first
    (`ItemTab::used`, from `tab_clock`; the focused tab is touched each frame), the
    preview last; never the focused or just opened one. Closing loses nothing.
  - `maintain_item_tabs` (each frame, `drop_orphan_tabs`) closes tabs of deleted items
    and drops `ItemTab`s without a tile: state and tiles stay one-to-one.
- **Move to sheet** (`sheet_picker.rs`, no default key): a dialog of sheet paths with a
  filter, without the current sheet and the selected sheets' subtrees. The move and the
  carry on the target share one undo group, so Esc undoes the move. Sub-sheets dragged
  in the Project tree onto a sheet re-parent (`project_panel::can_drop_sheet`: not onto
  itself, its subtree or its parent; not while searching).

## Canvas chrome

- **Canvas context menu** (`menu::canvas_menu`): a right click (no drag; a right drag
  pans) selects the object under the pointer unless it's selected, and offers the
  clipboard, rotate/mirror (flip on the board), delete and Move to sheet; one schematic
  part selected adds "Place remaining units" and "Tune R1". Picks run as
  `Deferred::Action` after the tiles. The findings tooltip waits while a popup is open.
- **Floating tool bars** (`toolbar.rs`) are drawn after the canvas and sense
  click-and-drag, so presses never reach the canvas. View buttons (layers, grid/snap,
  fit) sit at the bottom left. Icons are 24 pt, 4 pt inside the button's fill: a dock
  button is 32 pt (`DOCK_BUTTON`, bar 40 pt), a tool bar button 34 pt
  (`toolbar::BUTTON`, its fill 1 pt inside so neighbours don't touch); header and view
  buttons follow `BUTTON`.
  A `ToolButton` with a `flyout` (`toolbar::group`: the drawing
  tools, `draw_tools`; the schematic's label / no connect / power flag) shows the
  active tool of its list, else the one picked last (`ui.data`, `id.with("picked")`),
  with a corner arrow and no tooltip (it would cover the column). Hovering opens the
  column in a Foreground `Area` to its right; it stays open while the pointer is on the
  button, the column (last frame's rect, `id.with("column")`) or the gap between. The
  column's tooltips open to the right (`RectAlign::RIGHT_START`).
- **Usage hints** are in the status bar (right side, truncated), computed from state
  each frame, not left by the canvas: `WindowCtx::status_hint` asks the focused item tab
  (`ItemTab::status_hint`), else the project view hovered last frame (the status bar is
  drawn before the canvases: `PcbPlacer::status_hint` with the route warnings,
  `SchTool::hint`), else the Gerber tab or the active view, as a `view::hint::Hint`. The
  status bar has no editor title and no grid; at its right is the unit picker
  (`unit_picker`; the unit is global).
- **Readout** (`toolbar::canvas_readout`, each editor canvas's bottom right, not the
  previews'): pointer position and grid. While dragging it shows the dragged position in
  the strong text colour: `Interaction::drag_position` (the grabbed anchor plus the
  snapped offset), a handle's snapped point (`Grips::position`), or a tool's snapped
  cursor (`position()` of `SchPlacer`, `PcbPlacer`, `Placer`; only on the canvas under
  the pointer). Decimals per unit: `Unit::cursor_decimals`. A unit change
  (`units::set_unit` only, from the status bar or settings) is caught after the frame,
  which saves the settings and rounds every editor's grid (`grid_memory::stored`).
- **GPU canvases** (`canvas.rs`): each `Canvas` has a unique id and its own `GpuScene` in
  `CanvasResources`; dropping it queues the id and the next `prepare` frees the scene.
  Gotcha: a new canvas only receives the scene's incremental uploads, so it must start
  with a scene not uploaded elsewhere (a fresh `ItemView`, or keep canvas and scene
  together). They can't be clipped: rounded corners are masked afterwards
  (`theme::round_corners`).
  - **Endless pan** (`Canvas::pan_drag`): middle/right drag pans by the pointer's own
    movement, not egui's `drag_delta`. Within `WRAP_MARGIN` of the edge it warps the
    cursor across (`ViewportCommand::CursorPosition`, `wrap_point`). Gotcha: the warp's
    arrival is detected by position (macOS sends no event, Windows does): a position
    closer to the target than to the last one, which was still on the old side. Others until then are moves queued from
    before the warp (several frames' worth with a fast mouse): they pan, but don't count
    as a failure. Only after `WARP_WAIT` the warp is tried again, `WARP_TRIES` times
    (Wayland can't warp); the next drag starts anew, never a switch for the whole run.
    `Pan::step` is pure and tested; scripts can't test the rest: the warp moves the real
    cursor.
  - **Crosshair** (View → Crosshair, Shift+X, `Settings::crosshair`): drawn by
    `Canvas::ui` with egui at the raw pointer while hovered, under the overlays. The
    switch is a global (`canvas::set_crosshair`, set each frame) so every `Canvas::ui`
    (editors, Gerber viewer) follows it; previews only `paint`. Colour
    `Palette::crosshair`, the 45° lines at half strength, one physical pixel wide; dashed
    rays from a hole around the pointer (`CROSSHAIR_*`).
- **Previews** (`preview.rs`): `Preview` is a view-only `ItemView` + `Canvas` in a box,
  fitted every frame to `ItemView::content_bounds` (no grid, axis or origin, square
  corners with a border, a hint or error when empty), in its item's editor theme
  (`Canvas::editor` also colours the crosshair); it restyles itself on a theme change.
  Previews switch items rather than being recreated, so their count stays fixed (two per
  part form, two in the import window). The part form shows the chosen unit's symbol and
  variant's footprint (`view::item::PartPreview`, else the first); a click opens the
  item.

## Panels

- **Tool windows** (`dock.rs`): icon bars on both edges, never opened automatically.
  Each bar has a top and a bottom `Group` (the left bar also the bottom area's, at its
  foot); one open panel per group; a side's two groups stack with a split
  (`left_split` / `right_split`). `Dock` keeps the groups' panel order and open panels;
  `normalize` (on load) puts every panel in exactly one group: a new panel goes to
  `Panel::default_group` and opens there when it's open by default and the group shows
  nothing else. Default (`Dock::default`, also View → Reset panel layout, which keeps
  sizes and shows hidden panels): Project, Properties over Parts (Files on the web).
  Buttons sense click-and-drag: `dock_drag` holds the dragged panel, the bars record
  `DropZone`s each frame, `dock_drag_ui` (after both bars) draws the indicator and on
  release moves it (`drop_target`: the nearest group of the bar under the pointer;
  `move_panel`'s index counts the bar's buttons). Hidden panels (`Dock::hidden`, View →
  Panels, `Cmd::PanelInBar`) keep their place but have no button and never open; `show`
  (a panel's shortcut) un-hides. A bar without buttons isn't drawn, except during a
  drag. Saved in the workspace when no pointer button is down.
  - Panels: Project (⌘1), Chat (⌘J, [chat.md](chat.md)), Messages (⌘3), Properties (the active tool's settings while a
    tool other than select is active, `tool_active`, or an item tab's array form or
    drawing tool), Board setup, Overview, Schematic setup, Nets (⌘9), Parts (⌘0), Agent
    activity. `Panel::ToolSettings` and `Action::PanelToolSettings` are never available
    but stay so that saved layouts and keymaps naming them parse.
  - Panel content is drawn through `dock::fixed_size`, which clips overflow: egui grows
    a resizable panel to wider content and keeps that size, and grids overflow for a
    frame when they reuse the previous selection's column widths.
- **Messages panel** (`messages.rs`): a tab per `Category` (Schematic: ERC; Board: live
  shorts, flagged copper, the last DRC; Libraries: the loaded libraries' issues), the
  tab headers in the title bar (`panel_frame_ui`), or on a row of their own below
  `TABS_WIDTH` plus the title. `status` counts each category's findings not excluded by
  severity (shorts in the short rule's severity, flagged copper a warning, library
  issues warnings); the badge is a check, else the count in the worst one's colour on a
  faint tint of it (`theme::badge_fill`, `BADGE_TINT`). The bar button's bubble is the
  same, opaque, red when the current problems include errors (`Unseen::errors`).
  Opening the panel on a fine tab switches to one with problems (`tab_to_open`).
  - ERC and DRC findings are a table (`messages::findings_table`): collapsible groups
    per (severity, rule) (at most `SHOWN` rows; ERC rules ranked by `ErcRule::ALL`),
    rows sorted by message so they don't move when ignored. The Finding column is as
    wide as its widest content, measured each frame with room for "n ignored", so the
    Ignore column doesn't jump. A row's checkbox excludes its finding, a group's all of
    them; excluded findings stay, dimmed. Exclusion comments are kept in files and MCP
    (`exclude_findings`); the panel doesn't show them.
- **Parts panel** (`parts_ui.rs`): `rows` lists per library (Project Library first,
  Built-in last, empty ones left out) the parts the last active editor places
  (`!is_board_part` for the schematic, board parts for the board). Search: every word in
  name, category, description, default value or properties. Under each library a
  `Row::Category` per category (natural order), its parts nested, then the
  uncategorised. Rows go through `nav_list::show_with_menu` (library rows get their own
  background, `fill`); the selection is (library key, part id); keys skip library and
  category rows; a click folds them (`toggled`: the `Fold`s changed from the default,
  libraries open, categories closed; everything with matches open while searching).
  Labels truncate: an overflowing row would widen the panel, so the preview takes the
  width from before the list. Actions are the Project panel's `Act`s (`Place` imports
  into the Project Library). Placing surrenders the field's and list's focus so the
  canvas gets R / X / Esc. P is `SchFindPart` / `PcbFindPart` (two actions: an action
  has one context). The preview is `preview::Preview`, invalidated when the library
  changes.
  - Under the search field: "Import libraries", or per source its matches for the query
    (`KicadMatches` from `KicadImport::match_count`, symbols or footprints, cached per
    query, at most `MATCH_LIMIT`; `LcscMatches` from `LcscImport::match_count`, a search
    of page size 1 after a pause); a click opens the import window on that source with
    the query (`open_searching`). The KiCad catalog is scanned on a background thread
    the first time (reading every `.kicad_sym` takes seconds); `catalog()` joins that
    scan instead of starting another.
  - **Drag and drop** (Parts panel and the Project tree's part rows): part rows sense
    clicks and drags in one widget (`nav_list::show_with_menu`'s `draggable`,
    `Output::drag_started`). Gotcha: not a drag-only widget on top of the row: egui's hit
    test then drops the click widget below, and a drag-only widget counts as dragged on
    press, so a click never selects. A drag start is `Act::DragPart` → `part_drag`
    (`PartDrag`). The canvas isn't `hovered` while another widget is dragged, so
    `view_ui` takes `contains_pointer` of a canvas of the right kind (sheets for
    schematic parts, the board for board parts) as hovering: it feeds the tool the
    pointer, and a release there is the placing click (`place_click`). After the tiles,
    `update_part_drag` starts the Place tool (`place_part`) when the drag enters such a
    canvas, shows the part's name at the pointer elsewhere, and on a release anywhere
    else ends the tool it started.
- **Nets panel** (`nets_ui.rs`): rows from the schematic netlist (pins, sheets) and the
  board's ratsnest by net index (routed, n unrouted, no pads), cached per revision,
  drawn with `show_rows`, with the net class (the context menu assigns one,
  `NetsAct::SetClass`). A click is `WindowCtx::select_net`: the net's wires, labels and
  junctions on the sheet worked on (else the first sheet with any; the parts when it has
  no wires), and with the board active its tracks and vias. A double click also fits
  the active view.
- **Board setup** (`pcb_ui::board_setup`): the Default class's sizes and the board rules,
  a card per net class (name and nets commit on Enter / focus loss, `committed_text`;
  sizes live while dragging, one undo group), DRC severities, then "Reset to defaults"
  (rules and severities in one undo group; not the layer count, net classes or
  exclusions).
- **Agent activity** (`activity_ui.rs`, `Agent::activity`, at most 500, session only):
  per call the request name (snake case of the `Request` variant, not always the
  tool's), its `describe`, the `Debug` arguments, the `mcp::Outcome` (`handle` returns
  it: the result text truncated, the error, or `Deferred` for calls answered later) and
  the undo step when the revision changed. Every responder goes through an `mcp::Relay`;
  `Agent::poll_answers` (every frame, busy or not) passes deferred answers on and
  writes them into their entry (by `seq`). The header (`agent_switch.rs`) has the
  Access switch (`Cmd::ToggleAgent`; a red dot and its tooltip say why a start failed)
  and the URL. While the server runs the bar button has a green dot (`Badge::Live`).
- **Properties** (`properties.rs`) draws the rows of `view::props` (see
  [views.md](views.md)); the library editors draw a symbol's or footprint's elements the
  same way. The widgets are in `prop_rows.rs`: `Form::editor` has one per `Editor`, all of
  which can show "mixed", and `Form::rows` keeps the rows between frames. Below them comes
  what one object only shows (`details`: simulation, pins, "Reset to library position"). Text fields (`fields::committed`) are keyed by the
  selection, so an edit never lands on another one; dragged values are one
  undo group through `Fields`.
- **Project tree** (`project_panel.rs`): the project (the root sheet as "Schematic" with
  its sub-sheets nested by name, PCB, Simulation, Project Library, Outputs), the
  Built-in Library (read-only), External Libraries. New sheets come from the + menu or a
  sheet's menu (a name dialog, then the symbol follows the cursor). Menus and activation
  are pure functions returning `Act`s. In a library's Parts, Symbols and Footprints,
  `categorized` puts a folder per category first (`NodeId::Category(owner, group,
  text_hash(name))`, natural order), then the uncategorised. Items carry their category
  as `Node::keywords`, so the search finds a category's items. "Rename category…" is
  `LibraryDoc::rename_category`: one `Update` of the group's items in it. Category
  fields (part form, symbol and footprint summaries) are `Fields::category`, suggesting
  `fields::categories` (the library's and the Built-in's, cached). `mark_warnings` (over every root, in `tree_nodes`) sets
  `Info::marked` on the nodes above a warning (`Info::warn`: a part's library changed,
  an analysis outdated or failed, outputs outdated, a library modified or missing): a dot
  in the warning colour on the icon, so collapsed nodes still show it. A node whose own
  detail warns gets no dot. Gotcha: egui drops
  focus on Esc before widgets run unless the focused widget's event filter claims Esc.

## Forms and dialogs

- **Panel forms** (`fields.rs`): panels and windows draw in a `form_scope` (the dock
  wraps `panel_ui`, `theme` wraps window contents): every `fields::grid` in it shares one
  label column, last frame's widest `fields::label` (at most 45 % of the width, longer
  labels wrap; a change repaints). In a grid (`IN_GRID`, a thread local) value widgets
  fill the value column: `fill`, `combo_box`, `units::drag`, `Fields::number`,
  `Fields::text_hint`, `SiFields::field` (their `width` is for outside grids); `pair`
  halves it, `sized` leaves room for a button. Use these in grids, not
  `egui::ComboBox` / `ui.add(DragValue)`.
  - Text: `subject` (a section title with a dim subtitle; tool settings reserve it with
    `reserve_subject` and draw it last, as the tool sets its help), `section` (bold
    14 pt, no space at the panel top), `collapsing` / `collapsing_note` (rarely edited
    sections, closed at first, with a note of what's inside), `hint` (one line),
    `info_button` (longer help: hover shows it, a click pins it), `check_row` (label
    left, bare box), `search_field` + `summary` (list panels).
  - Every `CollapsingState` header goes through `collapsing_header`, which toggles on a
    click anywhere on the header (a click area registered after it, so on top; egui's
    toggles on the arrow only); bodies are unindented (`body_unindented`,
    `show_body_unindented`), so an open section looks like a plain one. The arrow starts where
    the labels do: `collapsing_header` narrows egui's `indent` to the arrow while drawing
    the header.
  - Every search or filter field is `clearable`: a round × at its right end while it has
    text (added after the field so it gets the click; it clears, keeps the focus and
    marks the field changed).
  - The Settings window keeps its own wide layout (`Rows`), the part form its own field
    widths. Panel, tab and section titles share `theme::TITLE_SIZE`; panel title rows
    and the tab bar have the `panel_header` shade and `TITLE_ROW_HEIGHT` (the dock paints
    the shade once the row is laid out), the active tab the panel's colour.
- **Text fields** commit through `fields::committed`: Enter (multi-line: ⌘Enter) or focus
  loss; Esc drops the edit. It keeps the edit in egui temp data while focused and commits
  whenever it finds an edit without focus. Gotcha: a click elsewhere drops the focus
  before the field is drawn, so a "reset the buffer while unfocused" check ahead of the
  field loses the edit. DragValues commit on their own. Fields that add something (a
  parameter, a property) add on Enter too (`fields::entered`).
- **Dialogs:** `theme::dialog` (modal, accent title in `theme::bold_label`)
  and, for non-modal resizable ones, `theme::window` (same frame and title, a × button,
  opens centred: Settings, KiCad import). Name prompts are `name_prompt.rs`.
- **Question dialogs** (`ask.rs`) are in-app modals (`Prompt<T>`), never
  `rfd::MessageDialog`. Gotcha: `rfd`'s Linux portal backend shells out to `zenity` and
  returns `Cancel` when it isn't installed, which blocked closing a modified project. The
  button Enter picks (`default_primary`) is drawn with `theme::accent_button`;
  destructive confirms have none.
  - Closing a window (`handle_close` in `eframe::App::logic`, so occluded or minimized
    closes are caught) cancels the close and asks once (`ask_close`): the single-item
    Save question, or for several unsaved items `Prompt::save_several` (a checkbox each;
    Save All, Save Selected, Don't Save, Cancel). The answer becomes
    `CloseFlow::to_save`, saved in turn by `continue_close` (each save's `then`, so a
    Save As dialog continues it; items saved meanwhile are skipped); a failed or
    cancelled save clears `closing` and the window stays.
- **Native file dialogs** (`file_dialog.rs`) never block the frame. Gotcha: a blocking
  `rfd::FileDialog` runs a nested event loop inside winit's event handler, and on macOS
  the save panel can deliver an event winit queued meanwhile: winit aborts ("tried to
  handle event while another event is currently being handled"). So `Dialog<T>` opens
  `rfd::AsyncFileDialog` (a sheet on macOS), polled each frame; `T` says what to do with
  the path (`Chosen`). A save that needs a dialog (unsaved project, Save As) takes a
  `Then`: what it interrupted (an export, opening another project, quitting) runs once
  it saved. Gotcha: save first, then run the `Then` if it worked
  (`then.filter(|_| save())` never saved when nothing waited). A script's `dialog PATH` /
  `dialog cancel` answers the next dialog (`Dialog::answered`), so saves are testable.

## Input

- **Keymap** (`keymap.rs`): actions are global or per context (library, schematic,
  board); contexts may share keys. The same function has the same default key in every
  editor (tested), and what is used most gets a plain letter. X mirrors, except on the
  board, where F flips and X routes (`Action::applies`). `/` and `.` also match with Shift
  held (`matches_typed`): some layouts need it to type them. `ToolMeasure` (M) and `ToolSelect` are global. The
  Gerber tab has no context: `Focus::Gerber` (clicking or opening it) routes M, Select,
  Esc and fit to it (`gerber_action`) and blocks the other view keys. `WindowState::focus`
  (`Project`, `Library(key)`, `Gerber`) picks who takes keys; `active` is the project
  pane and stays meaningful under any focus (paste target, sheet worked on).
  `follow_visible_tabs` (every frame) drops focus from hidden tabs. While an egui widget
  has the keyboard (a field, the tree, a list) only `works_while_typing` actions run.
  Gotcha: egui lets a widget's focus go on a click elsewhere, not on a press that becomes
  a drag, so a press on a canvas takes the keyboard itself (`canvas::take_keyboard`):
  else a part dragged right after a click in the tree can't be undone.
- **Clipboard:** egui-winit turns ⌘/Ctrl+X/C/V into `Event::Cut/Copy/Paste(text)`, not
  key events; `Keymap::triggered` maps them back to their shortcuts, and
  `Shortcut::event` does the reverse for native menu picks and scripts (so text fields
  still get them). Writing goes through `ctx.copy_text`; reading uses the paste event's
  text, else `arboard` (`clipboard.rs`). A paste goes to the view under the pointer and
  is carried onto another sheet when the pointer moves there (`paste_and_carry`).
  Scripts use the real system clipboard. Gotcha: egui's labels never take the keyboard,
  also not when text in them is selected, so `Keymap::triggered` leaves copy and cut to
  egui while `text_selection::any` (until a press elsewhere, or select all). It watches
  the mouse itself: egui takes a plain click for a selection of the whole label.
- **UI scale** is egui's zoom factor (`Settings::ui_scale`, 80–200 %); egui's ⌘+/⌘− zoom
  keys are off (`zoom_with_keyboard`): those keys zoom the canvas.

## Menus and platform windows

- **Main menu** (`menu.rs`): described once as data, drawn by egui (`bar_ui`) or, on
  macOS, natively with muda (`native_menu.rs`; winit's default menu is off). It syncs
  every frame, in place when only texts or states change. Gotcha: macOS menus take their
  key equivalents before the window sees the key, so only ⌘ shortcuts become key
  equivalents, and picking one replays its shortcut as an egui key press (keymap context
  and typing rules still apply).
- **Dock menu** (macOS): its New Window (`native_menu::dock_menu`) adds
  `applicationDockMenu:` to winit's `WinitApplicationDelegate` class at runtime
  (`class_addMethod`) and returns a muda menu, whose item comes back through muda's
  events. Gotcha: it relies on winit's delegate class name.
- **Help menu, About** (`about.rs`): Documentation opens the Pages site; links open in the
  browser (eframe's `links` feature). About is our dialog, in the app menu on macOS
  (replacing the system's panel), in Help elsewhere. Check for updates (desktop only)
  asks GitHub's `releases/latest` with `ureq` in the background and compares the tag's
  numeric parts with `CARGO_PKG_VERSION` (`is_newer`).
- **macOS window** (`title_bar.rs`): transparent title bar with full-size content; our
  strip shows the icon, the project name and "— Edited". Height and button extent come
  from the `NSWindow` (32 pt on macOS 26). The system drags the window by the title bar
  area the strip covers. Gotcha: no `StartDrag`: with it two drags run, and the window
  jumps when it moves to a screen of another scale (winit starts its drag from
  `NSApp.currentEvent`, not the press). Double-click follows `AppleActionOnDoubleClick`;
  no strip in full screen; `setDocumentEdited` for the dot. Every window gets the window
  style (`window_builder`); only the first has an `eframe::Frame` to take the `NSWindow`
  from, another's is the key window the first time its viewport is focused (checked
  against the viewport's outer size, so a file dialog isn't taken for it), kept in a
  `MainThread`; until then the strip uses `Chrome::DEFAULT` and shows no dot. The window
  appearance follows the app theme.
  - Gotcha: `theme::apply` pins egui's theme, or an appearance change swaps our visuals
    for egui's defaults.
  - Gotcha: winit delivers a click on an unfocused window as press, release, release, and
    egui saw a double-click. `pointer_filter.rs` drops releases without a press.
- **Windows window** (`win_title_bar.rs`): our strip (icon, egui menus, the project name
  with a dot when unsaved, min/max/close) in place of the system title bar, with the
  native frame kept (shadow, rounded corners, resize borders outside the window, Snap).
  A `SetWindowSubclass` over winit's window procedure, installed on the first frame:
  `WM_NCCALCSIZE` lets the default proc compute the frame, then puts the top back (inset
  by the frame height when maximized: the window then reaches past the screen's edge);
  `WM_NCHITTEST` answers from the `Layout` the strip publishes each frame (physical
  pixels; pure, unit-tested): the top frame height resizes (not when maximized), the
  window buttons are `HTMINBUTTON`/`HTMAXBUTTON`/`HTCLOSE` (Snap layouts need
  `HTMAXBUTTON`), the menu buttons `HTCLIENT`, the rest `HTCAPTION`, everything
  `HTCLIENT` while an egui popup is open (so a click closes it). `menu::bar_ui` returns
  its buttons' extent for the hit test (egui's `MenuBar` takes the full width).
  `SetTheme` follows the app theme. Not tested on Windows 10 (DWM draws no top border
  there for this layout).
  - Gotcha: mouse input on the window buttons comes as `WM_NC*` messages egui never
    sees, so the subclass tracks hover (`TrackMouseEvent` with `TME_NONCLIENT`) and the
    press, repaints through a stored `egui::Context` and posts `WM_SYSCOMMAND` on
    release; it swallows the button down/double-click messages (Windows would draw
    classic buttons).
  - Gotcha: the title bar becoming client area grows the client by its height: `install`
    shrinks the window (or its restored placement when maximized) by that much, so the
    saved size stays the size.
- **App icon:** `cargo run -p render --example app_icon -- crates/app/assets/icon.png`
  (committed; deterministic), drawn on black and white to recover alpha; the squircle is
  two offset triangle fans so their hairline gaps cover each other. It's the window icon
  everywhere. The `.app` (`scripts/bundle-macos.sh`) has the Liquid Glass icon
  `crates/app/macos/AppIcon.icon` (Icon Composer: a solder-mask green gradient and one
  glass group, the opaque copper `Assets/copper.svg` with holes for the drills over
  `drills.svg`'s slightly larger dark circles, so the copper keeps its glass edge).
  Xcode 26's `actool` compiles it into `Assets.car` (`CFBundleIconName`) and an
  `AppIcon.icns` for older macOS; with Command Line Tools only the script falls back to
  the PNG. `swift scripts/icon-preview.swift APP OUT` draws the bundle's icon as macOS
  shows it.
  - Gotcha: the glass closes an open stroked SVG path with a hairline chord, so each
    trace segment is its own `<line>`.
  - Unbundled (`cargo run`) macOS shows the app as `pcb-designer`; `setProcessName` and
    an embedded `__info_plist` don't change that.
- **Icons** (`icons.rs`): SVGs, generic ones from Tabler (`crates/app/icons/tabler/`,
  MIT, with its licence), electronics ones our own in its style (AGENTS.md). All in
  `currentColor`; faint parts use `fill-opacity` / `stroke-opacity`, a cut-out ring
  `#000`. `paint` replaces `currentColor` with white, rasterises with resvg (no text, so
  `default-features = false`) once per icon and pixel size (textures in the context's
  temp data), snaps the square to pixels and tints it: no per-theme variants. A test
  renders every icon and checks it's non-empty and white only.
- **UI fonts** (`theme::install_fonts`): egui's defaults plus JetBrains Mono (the canvas
  font, `font::REGULAR`) as the last fallback of both families, for arrows and ⌘ ⇧ ⌥ (so
  `format_shortcut` shows symbols). ↺ and other symbols are missing:
  `theme::tests::ui_strings_have_glyphs` scans the string literals of `app` and `view`
  and fails on a character without a glyph.

## Settings and persistence

- **Settings** (`settings.rs`, `PCB_DESIGNER_CONFIG` overrides the folder): theme, unit,
  UI scale, recent projects, changed key bindings, MCP port and start-on-launch,
  library cache folder, layer colours, the Settings window's page and size, the most
  library tabs. Panels, the window frame and tool settings are the project's
  (workspace). Saves merge (`Settings::save_changes`, `AppState::settings_base`): each
  top-level field changed since loading or the last save is written over the file's,
  the rest kept, `recent` merged, so several running instances don't undo each other;
  their changes apply only at the next start. One broken field resets the whole file.
- **Settings window** (`settings_ui.rs`): a category list with a search field, the page
  on the right; changes apply at once and come back as `Changes`. Search: each row is in
  `ENTRIES` (page, label, keywords; `Rows::row` looks its keywords up by label, so a new
  row needs an entry); keymap rows match by action name and shortcut text. `--show
  settings:PAGE` opens it. Gotcha: egui grows a window to its content, so `MIN_SIZE` is
  as wide as the widest page (Appearance's UI scale buttons), else switching pages
  widens the window; a wider page needs it raised, and text of unbounded length wraps or
  sits in fixed-width fields.
- **Layer colours** (`view::style::LayerColor`, `Styles::layer_colors`): changed board
  layer colours per theme, part of every `Style` (`Style::board_layer_color`: board,
  footprint editor, Gerber viewer and MCP renders follow); a change sets the styles anew
  and restyles. Stored as hex strings; schematic colours are fixed. The page edits one
  theme's (`colors_of`, at first the PCB editor's) from a `Style` of that theme.
  `color_edit`: a swatch with our own picker popup (egui's copy button's glyph is
  missing in our fonts) and the hex code (pasted codes apply while typing, `#` optional).
- **Remembered tool settings** (`view::tool_memory`): `SchSettings`, `PcbSettings`,
  `tools::Settings` and `ArrayForm` serialize their style fields; transient ones
  (rotation, the next name, the routing layer, the zone net) are `#[serde(skip)]` and
  come from the struct's `Default` (container-level `#[serde(default)]`). A new field is
  remembered unless skipped. Kept as untyped JSON per family (`ProjectState::tools`, so
  one that no longer parses falls back alone), in the workspace. `sync_tool_memory`
  (every frame) stores what differs from the defaults, saves the workspace a second
  after the last change and hands library editor changes to the other editors
  (`ItemTab::recall`). `set_tools` applies a project's (missing families: defaults);
  Settings → Tools' reset uses it too.
- **Remembered grids** (`grid_memory`): size, fine grid, snapping and visibility, in the
  same map under a key per kind of editor (`schematic_grid`, `board_grid`, `symbol_grid`,
  `footprint_grid`, `gerber_grid`). `sync_grids` runs at the start and the end of every
  frame of every window. Each editor notes what it last had in common with the project
  (`grid_seen`): one that differs from its note was changed by the user and is stored, one
  that doesn't takes the project's. A new editor, or a preview tab that changes its item,
  has no note, so its initial grid never counts as a change. The unit the grid was chosen
  in is saved with it; under another unit it's rounded when read, not in the file.
- **Workspace** (`workspace.rs`, `PROJECT/.pcb-designer/workspace.json`; the folder has a
  `.gitignore` of `*`): what a project looks like in its window: the tab tree, panes'
  cameras and hidden layers (by name; a new view hides `view::HIDDEN_BY_DEFAULT`), item
  tabs, the Project panel's expanded nodes (absent: the defaults, applied once per
  project), the panels, the window frame and the remembered tool and grid settings (the library
  editors' too: libraries are shared, tool choices needn't be). Tabs refer to items by
  library file and id (`TabRef`, `LibRef`). The frame is read in `desktop::main` for the
  startup project (`workspace::window_of`); opening another project in a running window
  doesn't move it.
  - New projects start with the defaults (`Dock::default`, the window the OS's or
    cascaded). Panel changes save it once a resize is done. Saved on save, before another
    project replaces it and in `on_exit`; restored in `replace_document` and at startup
    (not with `--side-by-side`). Tabs that no longer resolve (deleted sheets, libraries
    not loaded) are dropped; a layout with nothing left keeps the default tree.
- **Window** size, position, maximized and fullscreen are tracked every frame
  (`track_window`) and saved in `on_exit` (eframe persistence is off). A position on a
  screen that is gone is left to the OS (macOS keeps titled windows on screen).
- **Opening:** File → New window (`Action::NewWindow`, ⌘⇧N) opens a new project in a
  window of this process ([windows.md](windows.md)). Open, Open recent and Open example ask This Window / New Window
  (`ask::open_where`), except in a blank window (`is_blank`: untitled, unmodified, no
  symbols, wires, footprints…). A taken MCP port (another instance) moves the server to
  the next free one (up to 20 tries; `Agent::note` says so). `Settings::last_project` and
  `reopen` are written even when unchanged (`save_changes_always`), so the instance that
  quit last wins.
- **Project name** (`Project.name`, independent of the folder): `SetProjectName` through
  `Setup` (undoable). A project still named "Untitled" (`app::UNTITLED`) takes its
  folder's name when saved (`save_to`), an undo step of its own.
- **Recovery copies** (`recovery.rs`): saving stays explicit. Each running app has a slot
  in the settings folder's `recovery/` (unsaved projects too, nothing in project
  folders); a copy is written 5 minutes (`INTERVAL`) after the first change not in it,
  on a thread (a clone of the project), into `project.next/`, then swapped in, the meta
  file last. The slot empties when the document is unmodified again (saved, undone) or
  replaced, and goes on a clean quit. The app holds an exclusive lock on the slot's
  `lock` file (`File::try_lock`); the OS lets go when it crashes, so unlocked slots are
  what `left_over` offers at start and when opening their project (Restore / Discard /
  Later). Restore opens the copy with `DocCore::mark_unsaved` and its folder, if it
  still exists; the copy then moves to this app's slot.
- **Scripted and screenshot runs** (`--script`, `--screenshot`; AGENTS.md) keep
  1600×1000, never write settings or workspaces (recovery copies only with
  `PCB_DESIGNER_CONFIG`), don't apply a project's dock or tools (`--panel`, predictable
  tools), and capture egui's output (the native window buttons don't show).

## Later

- The long-press pick list in library item tabs (cycling by clicking works there).
- Item tabs: a "Keep preview open" action and a "Close tab" key; a way to discard a
  listed library's unsaved changes short of removing it from the project.
- macOS: more content in the title strip; "Fill" on title double-click (no public API,
  zooms today).
- Native menus don't show shortcuts without ⌘ (they would steal typing).
- The native macOS Edit menu's system items (Autofill, Start Dictation, Emoji &
  Symbols): AppKit adds them to any menu titled Edit; whether they can be removed is
  unknown.
- CJK text in the editor views: the canvas font (the `font` crate) has Latin only, so
  Chinese part names, values and texts on sheets and boards show boxes (the UI around
  them uses system fonts). Needs SDF glyphs for a CJK font, generated on demand.
