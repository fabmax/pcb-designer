# Simulation (`sim`)

User-facing behaviour is in [docs/simulation.md](../docs/simulation.md).

**Decisions:** the schematic simulates as drawn (no separate simulation schematic).
Sources are ordinary components (one part per kind, `VSource` / `ISource`, the waveform
picked in Properties), kept off the board by having no footprint; a test bench sub-sheet
keeps them out of a design's main sheets. The setup lives in `schematic.json`
(`Schematic::simulation`, like the ERC settings), so it rides in the change set's
`Setup`. The plot is a tab beside the schematic and a widget of our own (`egui_plot`
lacks log axes, a second y axis and per-column decimation, and doesn't follow the
palettes). ngspice comes with the app (see "Bundled ngspice"): its shared library in the
app's process by default, worker processes of our own for sweeps, as the fallback and as
the safe setting. Not goals for now: mixed-signal, board parasitics, RF.

Who holds what: `sim::Session` (runs and results) is in the project's
`session::SimRunner` with Run all's queue, failed attempts, staleness and the tuner (see
[session.md](session.md)); the app's `SimPanel` is a window's UI state (the current
simulation, plot views, hover, the overlay cache); `SimUi` pairs the two for a borrow.

## Model and setup

- **Model** (`model::simulation`; not `model::sim`, which would clash with the `sim`
  crate under `use model::*`): `Part::sim: Option<SimModel>` is part content (in the
  content hash, so "Update from library" brings it). `SimModel { device, pins, params }`:
  `pins` are `(unit, pin)` in SPICE node order, empty = every unit's pins in symbol
  order; `params` override a primitive's `.model` card or go to a subcircuit instance;
  `${VALUE}` takes the component's value. `SimDevice::Ignore` leaves a part out silently
  (connectors), `sim: None` with one warning listing them. `Component::sim:
  ComponentSim` holds overrides, `exclude` and a source's `Source { waveform, ac,
  ac_phase }`. Waveform and analysis numbers are SI `f64`; values and parameters stay
  strings.
- **A source's value** is its waveform text ("SIN 1 V 1 kHz AC 1 V"), set by
  `Transaction::normalized` on every insert or replace of a component with `sim.source`
  (it takes the project, to say V or A from the part's device), so `${VALUE}` fields show
  it and no edit path can forget it. The waveform is the truth, the value text its
  display: a number put where the value shows becomes the DC level
  (`Source::from_value`: "5", "3.3 V", "DC 12 V"), for a component without a source yet
  (placed with a value, by hand or by an agent) and when the value was edited while the
  source wasn't (compared with the component as it was; the AC magnitude stays). Text
  that is no number is replaced by the waveform's again. Components with a value only
  (older files) are read the same way by the netlist and the tuner, not rewritten.
- **Setup** (`Schematic::simulation`, written only when not default, in `Setup`,
  `simulation_changed`): commands change one thing each, from the setup as it is now:
  `AddAnalysis`, `SetAnalysis`, `RemoveAnalysis`, `SetProbes`, `SetSimCircuit`
  (`SimCircuit`: ground, supplies, temperature, extra lines) and `SetTuneRows`;
  `SetSimulation` replaces all of it. The forms edit a copy: `DocCore::set_simulation
  (after)` runs `Command::simulation_edits(before, after)`, the commands for what
  differs, as one undo step (analyses in another order: one `SetSimulation`), so a probe
  toggle doesn't write back the rest. `check_simulation` refuses duplicate ids or names,
  empty names and bad ranges, but not what the setup refers to (a swept source, probed
  pins, tuned components): those may be deleted, and refusing then would refuse every
  later setup edit; the netlist reports them when the analysis runs.
- **Probes:** `Probe::Voltage { net, at, reference, logic }` binds to an object first,
  the net name second (`plot::Signal::of_probe(p, conn)`: a renamed net still follows its
  wire); `reference` makes it differential, resolved the same way. `Probe::Current` is a
  pin, `Probe::Power { component }` makes the netlist sense every pin of that device and
  `SimResult::power` sums V·I (none for AC).
- **SI values** (`model::si`): `parse` takes `10k`, `4k7`, `2R2`, `5V1`, `µ`/`u`, `meg`,
  units and trailing words; `M` is mega (SPICE says milli). It refuses `1N4148` (a unit
  word must follow the number). `format` is engineering notation; `spice` writes 12
  significant digits, plain from 0.001 to 10⁶ else an exponent, never a suffix (`100e-9`
  is otherwise `1.0000000000000001e-7`).

## Netlist

- `sim::netlist::build(project, conn, analysis)` → `Netlist { text, nodes, devices,
  sense, problems }`. Nets with pins become nodes; ground is the nets of ground-styled
  power ports (or named `GND` / `0`, or the setup's `ground`), several join as `0` with a
  note, none is an error. Node names are `node_name(net)`: lower case (ngspice lowercases
  vector names), unique case-insensitively, `+5V` → `p5v`. An unconnected pin is still a
  net of its own (`Net-(R1-1)`); pins of unplaced units get `nc_…` nodes;
  `.options rshunt=1e12` keeps floating nodes solvable (it shows in the ninth digit).
  Problems carry the component's symbols for zooming.
- **Devices** go per component in refdes order, named letter + refdes unless the refdes
  starts with the letter (a MOSFET `Q2` is `MQ2`). Model cards are parsed and rewritten
  (`ModelCard`), shared by name; component overrides make `NAME_DEVICE`; different texts
  under one name are renamed `_2`. VDMOS cards get three nodes, other MOSFETs a bulk tied
  to the source. A SPICE line (`SimDevice::Spice`) names its device itself: a letter
  right before `${REF}` is dropped when the refdes starts with it (`V${REF}` for `V1` is
  `V1`, as KiCad names devices). `value_number` finds the number of a value or a voltage
  inside a part number (`BZT52C3V3` → 3.3) for `${VALUE}` parameters. `Netlist::pins`
  lists every simulated pin (`DevicePin`) for labels (`I(R1.1)`) and the device table.
- **Current probes** insert a 0 V `VSENSE_…` in series with the pin; an operating point
  senses every pin of every device (cheap there), a sweep only its probes, so the two
  netlists differ. Sensing every pin in sweeps too would make probes pure view state,
  but measured on the amplifier example's transient (10201 points) it costs 2.5 times
  (107 → 264 ms), felt where the tuner reruns while a slider is dragged; ngspice's
  `.options savecurrents` is cheaper but fails in AC ("vector @c1[i] is not available")
  and has no currents for a subcircuit's pins. So probes stay in the netlist, and the run
  remembers what it measured (`Finished::probes`, `with_probes`).
- **Supplies** are `VSUPPLY_…` to ground: the setup's, then `automatic_supplies` (power
  port nets that `unpowered_nets` finds without a voltage source pin or a setup supply,
  whose name says the voltage, without a `PowerOut` pin, i.e. a regulator, and not in
  `Simulation::unsupplied`). Decided at netlist time rather than written into the setup
  on the first run: the setup doesn't change behind the user's back, and renaming or
  deleting a net leaves no stale supply.
- **ngspice 45 and older** (a user's own library: Ubuntu ships 45): current sources have
  no `r=` (PWL repeat), so a repeating PWL current source is netlisted as the I element
  with its DC and AC parts, plus a hidden repeating V of the PWL less its start driving a
  G of gain 1 beside it.

## ngspice

- **Output gotchas:** plots come last analysis first (reversed on read); an operating
  point has no scale vector; vector names are `v(node)` and `i(vsource)` (older versions
  `v1#branch`); `No. Points` can exceed the data of a stopped run (the reader takes whole
  points). B-source lines must use subcircuit parameters by bare name or through a
  `.param` in the subcircuit: `{…}` expressions of parameters inside a B-source evaluate
  wrongly in ngspice 47 without an error. `set ngbehavior=ltpsa` (LTspice/PSpice
  compatibility, as KiCad runs it: vendor `params:` subcircuits fail without it) must be
  set before the circuit loads.
- **libngspice** (`sim::Libngspice`, `shared.rs`): loaded with `libloading` (never
  unloaded; one `Api` per path), found from the `ngspice_library` setting,
  `NGSPICE_LIBRARY` (both errors when they don't load), the bundled one
  (`bundled_library`: beside the executable, or in development
  `target/ngspice/<triple>/lib` upwards from it, the triple from `sim/build.rs`), then the
  usual places (Homebrew, Linux `libngspice.so.0`, Spice64's `ngspice.dll`, KiCad's).
  Gotcha: Windows loads it with `LOAD_WITH_ALTERED_SEARCH_PATH` (absolute path,
  `shared::open`); the default search order skips the DLL's own folder, so the MinGW
  runtime DLLs beside it aren't found (`LoadLibraryExW failed`).
  - One instance per process: a global `RUN` mutex serialises runs, the callbacks write
    into a global `SINK`. Gotcha: never hold it across an ngspice call (`SendChar` also
    comes on the calling thread).
  - A run: `ngSpice_Circ` (fails only on "circuit not parsed": "Error on line" is a line
    ngspice drops and goes on), `bg_run`, wait for `BGThreadRunning` (`bg_halt` on
    cancel), `write '<tmp>/out.raw'` (single quotes: double ones stay in the name) read by
    the raw reader (`write` sorts vectors: compare by name), `destroy all`, `remcirc`.
  - Streaming: `SendInitData` names the vectors (`out` → `v(out)`, `v1#branch` → `i(v1)`,
    the scale moved first), `SendData` appends each point to the `Live` plot, `SendStat`
    ("tran: 42.3%") sets its progress.
  - Init: `set ngbehavior=ltpsa`. Without its spinit (a library looks in a compiled-in
    folder, Homebrew's isn't found) it has no code models and vendor op amps' POLY
    sources fail, so `codemodel` loads them from `lib/ngspice` beside it.
  - Gotcha: `ControlledExit` (a `quit`, or it gave up, e.g. it can't allocate a run's
    vectors on macOS; Linux overcommits and runs on) spends the instance for the rest of
    the process: `ngSpice_Init` again (with or without `ngSpice_Reset`) leaves it corrupt
    and later runs crash. So the run fails with "ngspice exited", `Libngspice::exited`
    makes library runs fail and `Engine::backend` / `describe` pick a worker.
- **Worker** (`sim::Worker`, `worker.rs`): the library in a process of our own, `PROGRAM
  ARGS… LIBRARY` with the netlist on stdin: the app is its own worker (`pcb-designer
  --sim-worker`, handled first in `main`), tests use the `sim-worker` binary
  (`CARGO_BIN_EXE_sim-worker`; other crates' tests have none). It answers in
  tab-separated lines starting with `MARK` (ngspice may print to stdout itself): the live
  plot as it grows (polled every 10 ms), then plots, log, warnings and `done` or `error`.
  Floats as Rust's shortest round-trip text, so worker and in-process results are
  identical. Stop kills it and keeps the live points; dying without an answer is
  "ngspice crashed". `version` runs one with `--version` (cached).
- **Engine** (`sim::Engine`, from `EngineSettings`: the library path, `process_only`, the
  `WorkerCommand`): `Libngspice::locate` once, then the library in this process (not with
  `process_only`) and a `Worker` on the same path. `backend` is the library, but a worker
  for sweeps (parallel), once ngspice exited here, and with `process_only`; without a
  worker command (`HeadlessHost` default, other crates' tests) sweep steps run one at a
  time (`Backend::parallel` false). The app, the headless host and the `simulate` CLI
  use `Settings::engine`; `describe` says e.g. "libngspice-47, shared library (bundled)".
  The runner looks for ngspice once and again when a setting changes; the Settings page
  caches its own lookup per `EngineSettings`.
- **Bundled ngspice:** `scripts/build-ngspice.sh` builds the release pinned in
  `scripts/ngspice.env` (checksum as Homebrew's) with our patches
  (`scripts/ngspice-patches`) into `target/ngspice/<triple>/` (about 85 s, 5.6 MB):
  shared, XSPICE and KLU; no OSDI, OpenMP, FFTW, readline, X11. Not shipped: `table.cm`
  (GPL, loads into our process), the Icarus bridge. Licences: BSD, XSPICE public domain,
  `numparam` and KLU LGPLv2 (an unmodified shared library is fine); COPYING ships with it.
  Gotcha (patched): ngspice 47's `ft_numparse` tests `(double)(int)val == val`,
  undefined above `INT_MAX`; current clang folds it, so `.options rshunt=1e12` became
  2.1 GΩ and every result drifted by ~1e-6.

## Runs and results

- **`sim::Session`:** one run at a time. The netlist is built on the UI thread (it needs
  the project); only `Backend::run` goes to a thread (`SharedBackend = Arc<dyn Backend +
  Send + Sync>`), collected by `poll` each frame (`JoinHandle::is_finished`). `start`
  abandons a running run first (Run while running restarts; its worker ends on its own,
  the result dropped); `stop` cancels and keeps the run until `poll` collects what it has
  (`Finished::stopped`, `range` the whole analysis so the axis doesn't shrink; a stopped
  sweep is cancelled). Dropping the session abandons its run.
  - A single run streams into a `Live` (`Arc<Mutex<…>>`); `poll` brings
    `live(analysis)`, a `Finished` with a new `run` number, up to date by appending
    (`Live::update`) every 100 ms, less often past 200k points (the plot rebuilds its data
    from all of them). The plot and table show it while it runs (`range` fixes x; not
    dimmed), with "Running… 42 %" and a bar along the top of the plot.
  - Backends that can't block (the browser's: `Backend::start` returns a `Pending`) aren't
    run on threads: `Steps::Polled` polls them in `poll` and starts a sweep's next steps
    as slots free up.
  - Results are kept per analysis id with the summary rows (`report::rows`, computed
    once), dropped by `retain` when the analysis is deleted. The last `Attempt` (started
    or refused) keeps the netlist problems, ngspice's errors and warnings and the log;
    Messages' Simulation tab shows it.
- **Stale** = the netlist the analysis would get now differs in text from the one it ran
  (so edits that don't reach the netlist, like moving a symbol, don't count), rebuilt
  once per revision, with the probes the run measured (`Finished::probes`) added:
  unticking a current probe would otherwise make the run stale (ticking one it didn't
  measure does). `SimRunner::check_stale` checks all analyses at most once a second
  (`STALE_EVERY`), only after an edit or a run, not while busy or with stale
  connectivity (`is_stale` caches per revision, so stale connectivity would stick), and
  only while something shows it (the tree node expanded, the panel or a simulation tab).
- **Run all** (`SimRunner::run_all`, ⇧⌘R): a queue that `next_in_queue` (each frame,
  after `poll`) starts one at a time; a run it didn't start is replaced. Outcomes count
  into `Batch` (only runs it started) and end in one status line. Stop and a single run
  (also the tuner's and an agent's) drop the queue.
- **`SimResult`** reads by net (`voltage`, ground as zeros) and pin (`current`); `Vector`
  has `db`, `phase`, `magnitude` and `at` (interpolated). `sim::report` gives the text
  summary and CSV of `simulate`: the nets, then per device its pin currents and
  (operating points) `P(R1)` = Σ V·I into the pins (positive: the device takes power).
  `report::devices` is that table with each pin's voltage and current.
- **Parameter sweeps** (`Analysis::step`: a `TuneParam` and `StepValues`, linear or log,
  at most `MAX_STEPS`): `Session::start_with` builds a netlist per value
  (`Overrides::try_with` on top of the tuner's, refused when the parameter is gone) and
  runs them on `min(steps, cores)` threads pulling from a shared index; a failed step
  cancels the rest and names its step. `Finished` keeps the first result as `result`
  (everything that ignores steps keeps working), the others in `rest`, the values in
  `step`, and `base` (the netlist without the step) for the stale check. The tuner's
  overrides leave the swept parameter out (`SimRunner::overrides(project, analysis)`) and
  its row is disabled. `plot::data_steps` merges the steps onto the union of their x
  samples (transients step differently; the first step's x past 400k), traces by signal
  then step, labelled "V(OUT) · R1 = 4.7 kΩ". An operating point gets a column per step;
  sorting by one shows its values on the schematic (`PlotState::sort`, in the overlay
  key). Phase margins pair magnitude and phase traces of the same step.
- **Tuner** (`sim::tune`, `app/src/tune_ui.rs`): rows are `Simulation::tune`
  (`TuneParam`: a part's value, a source's field by key from `Source::fields_mut`, or a
  control parameter in `ComponentSim::params` (`state`, `pos`, linear 0–1; a switch steps
  0 and 1); the setup check refuses a parameter twice, min ≥ max, and min ≤ 0 on log
  rows). The values live in `SimRunner::tuner` (not saved); `Tuner::changed` is what
  differs from the document, and `Overrides` (component copies with the values put in)
  is what `netlist::build_with`, `Session::start_with` and `is_stale` take, so a tuned run
  isn't stale and an untuned one is. A part's value is stored as its value text reads
  back (`si::value_text`), so Apply (one `Update`) leaves nothing tuned. Re-runs: on
  release or a typed value, and while dragging when the last run took under
  `tune::LIVE`; `tune_run` skips a run whose netlist matches the last and queues one
  (`tune_pending`) while a run goes. Agent runs use their `values` only.
  - Gotcha: the tuner's height doesn't depend on what is tuned (the "Tuned:" summary sits
    in its header) and rows `push_id` their parameter: a layout change under a dragged
    slider ends the drag.
  - "Tune R1" in the schematic's context menu takes a symbol or its field; a source's
    level (value, amplitude, high, v2) first.
- **Measurements** (`sim::measure`): over a window with interpolated ends; average and
  RMS integrate linear pieces exactly (uneven transient steps weigh right); frequency
  from mean crossings with 10 % hysteresis, upward ones when there are two, else every
  crossing as half a period; rise and fall 10–90 % of the window's range, the first edge
  that starts below 10 %; AC peak, −3 dB points either side (interpolated in log f) and
  the phase margin at the first downward 0 dB crossing. `measure::table` is the plot's
  Measure table (cached per range and data in `PlotState`), over the cursors when both
  are set, else the visible x. Agents get the same numbers.
- **Distortion and spectrum** (`sim::spectrum`): our own, not ngspice's `.four` (printed
  text, fixed to the netlist, blind to cursors) or `.disto` (small-signal, unreliable).
  `distortion` takes the fundamental from `measure`'s crossings and the last whole
  periods of the window (the most settled; ngspice's first sample lands a little after
  the start, so a 10-period run measures 9), then integrates each harmonic exactly over
  the linear pieces (by parts: the value terms cancel between pieces, the slope terms use
  sin(x)/x so short steps don't cancel out): no resampling or window function. Harmonics
  up to the 10th, below half the mean sample rate. THD+N is `rms_ac² − fundamental²` of
  the same interpolant (Parseval), so it shows the floor linear pieces leave: (ωΔt)²-ish,
  about 0.015 % at 100 steps a period. The spectrum view resamples evenly to a power of
  two (2^10…2^18), Hann window, our own radix-2 FFT, dB of RMS. In the tab, Spectrum is
  per analysis (`SimPanel::spectrum`) with its own `PlotState` (`spectra`), so the time
  view keeps its zoom and cursors; its window is the time view's cursors, else its
  visible x; Measure there shows `spectrum::table` of the time traces over it.

## Built-in models

- **Generated parts** (`builtin::generate::sims`): a table by part name sets the models
  (1N4148, B5819, zener with `BV=${VALUE}`, 2N3904/2N3906, 2N7002/BSS84 as VDMOS, a
  Butterworth–Van Dyke crystal with `f=${VALUE}`, ferrite and fuse as 0.1 Ω) and adds
  `VSource` / `ISource` and `Resistor_Sim` / `Capacitor_Sim` / `Inductor_Sim`
  (Simulation category, a "No footprint" variant only, so off the board; they share the
  board passives' symbols, which stay in Passives). The hand-made parts' texts
  (behavioural op amp, LM358, regulators) are `pub` there and stored in the file:
  changing one means setting it again on the part, then `gen_builtin`.
  `every_part_simulates` checks every part has a model with real pins.
- **Switches and the potentiometer** are subcircuits whose `state` / `pos` parameter is
  the control (`SimModel::control` finds them by it). `SWITCH`: an `S` switch driven by a
  PWL control inside (`state`, flipped at `toggle` seconds when > 0, else at 1e30; PWL
  corners are breakpoints, so it switches exactly then even with coarse steps; a
  behavioural R with `time` changes up to a step late). `SWITCH_SPDT`: COM to A at 0 (the
  inverse throw: a model with VT −0.5 controlled from (0, c)). `POT`: `r=${VALUE}` split
  at `pos`, 0 at pin 1, each side at least 1 mΩ.
  - **Toggle times** (`model::TOGGLE`, a component parameter like `state`):
    `SimModel::can_toggle` is "the subcircuit header declares `toggle`"
    (`SubcktHeader::params`); older copies of the switches don't, and the netlist refuses
    a toggle time for them with "update the part" instead of ngspice failing.
    Properties (`view::props::sim`) has State (Initial state when it can toggle) and
    "Toggles at" rows and leaves both out of the generic override rows.
- **Logic** (`builtin::generate::logic`, the 74HC parts): XSPICE digital inside a
  subcircuit, so every pin stays an analog net. An input: `v(pin)/v(vcc)` from a B-source
  into an `adc_bridge` at 0.5 (Schmitt inputs: ±0.1 shifted by their own state, fed back
  through a fast `dac_bridge`); gates and `d_dff`s; an output: `dac_bridge` 0…1 times
  `v(vcc,gnd)` in a B-source, 50 Ω out (the 595's QA…QH through an `sw` that opens with
  ~OE). Levels and thresholds follow VCC, delays are fixed (typical 5 V), the output
  current comes from GND. Every input has 3.5 pF; `Rq` 1 MΩ keeps VCC from floating.
  - XSPICE gotchas: bridges take arrays (`[n]`) even for one node; `d_dff` takes `NULL`
    for an unused set/reset; a subcircuit `gnd` isn't ground (the B-sources reference
    node 0 for the 0…1 signals); digital nodes aren't in the raw file (they never leave
    the subcircuit).

## In the app

- **Project tree** (`project_panel::simulation_node`): `NodeId::Simulations` below the
  PCB, a `NodeId::Analysis(id)` per analysis in setup order. Add is an `Entry::Sub` (on
  the node and the header's +); rename (`Naming::Analysis`), duplicate (right after,
  `sim_ui::duplicate`) and delete are one setup edit each. Rows show
  `sim_ui::tree_detail`: progress, "queued", the failed attempt's error count (per
  analysis, `SimRunner::failed`: the session keeps only the last attempt), "outdated".
- **Current simulation** (`SimPanel::current`, the workspace's `sim_current`): set by a
  click in the tree (`Act::PreviewAnalysis`), a press in its tab (`PlotAct::Focus`), a
  tab button, adding, running. No fallback to the first: the panel says to select one
  and ⌘R refuses (it adds an operating point only when there are none). Probes fall back
  to the first sweep, MCP to the first analysis.
- **Output tabs:** `Tab::Simulation(id)` / `Focus::Simulation(id)`, one per analysis,
  `TabRef::Simulation { analysis, preview }` in the workspace. `SimPanel::preview` is the
  analysis in the preview tab; there is one preview tab (`take_preview_tile` hands its
  tile between library items and simulations). A Run brings its tab to the front or
  shows it in the preview (`open_analysis(id, true, false)`; a preview stays one); Run all
  and agents' runs open none. New tabs go next to other simulation tabs, else right of
  the schematic when it's alone in its group. Tabs of deleted analyses close on the
  revision change (`close_deleted_analyses`). The focused tab's analysis is the tree's
  selection (`focus_node`).
- **Panel** (`app/src/sim_ui.rs`): the current simulation's name, Run / Run all / Show /
  Stop with the last attempt's error count linking to Messages, its form, the result
  table, and "Circuit" collapsed (ground, supplies, temperature, extra lines, netlist and
  log window); with the Simulation node selected, Circuit only. Every edit is the
  commands for what changed (`DocCore::set_simulation`); value fields (`SiFields`) keep
  text that doesn't parse (red, not committed).
  - The result table: named and probed nets, "Show all nets", a filter; a click selects
    the net. A sweep's rows have Plot, Signal and Logic (`set_logic`, probing the net if
    needed); ticking adds or removes a `Probe` (one `SetProbes`). An operating point's
    have Signal and Value. Gotcha: the rows are laid out by hand (`results_ui`'s `row`:
    fixed check box and value columns, the signal column the rest of
    `fields::form_width`, names truncated); an egui grid gave its cells more than asked
    and ran past the panel.
  - Circuit lists the setup's supplies, the automatic ones (typing another voltage makes
    it a setup supply, ✕ adds it to `unsupplied`), then `unsupplied_nets` with **Add**.
  - Gotcha: value widgets in grids stop at `form_scope`'s right edge (`value_width`):
    egui grids keep a column as wide as it ever was, so one wide frame made fields
    overflow the panel for good; grid combos truncate their text for the same reason.
- **Model editing** (`app/src/sim_form.rs`): the parsing lives in `model::simulation`
  (`ModelCard`, `SubcktHeader`, `SimModel::problems`, `SimDevice::ports`) so the
  netlister, the library's issues (`sim_issues`: pins mapped twice or not on the part)
  and the forms agree. `auto_map_pins` matches port names and aliases, then fills with
  unused pins; a subcircuit whose ports change is mapped again. A component's
  settings are rows of `view::props::sim`, shared by several parts like the other
  properties (`views.md`); an empty override field is no override. `sim_form` adds the
  section's note, hints and waveform preview.

## Plot

- **Data** (`sim::plot`, headless): `signals` = the analysis' probes, or without any the
  named nets (at most 8, not saved). `Signal` is `Voltage`, `Diff`, `Current` or `Power`;
  `plot::vector` and `signal_label` read any of them from a result. `data` makes the
  traces: AC is dB left and unwrapped phase right (dashed, "V(X) phase"; a net without AC
  signal, a supply, is −6000 dB: `NO_SIGNAL_DB` and below reads "−∞ dB" and `fit_y`
  leaves it out); else one axis per unit in the order V, A, W: the first present left,
  the next right, a third on `Axis::Right2` further out. `plot::data` keeps the probes'
  order (MCP's answers follow it); plots call `PlotData::sort_by_name` (natural order),
  each trace keeping its probe index in `Trace::signal`, which picks its colour and is
  what the readout's actions pass. `PlotData::color` gives a colour per step for one
  signal, else per signal with steps faded towards the chart.
- **Logic traces** (`Probe::Voltage::logic`, to ground only): `set_logic` marks those
  traces with their threshold (`Trace::logic`, `logic_threshold`: halfway between the
  trace's own min and max over the run, so any supply works; not in AC or spectra), and
  they leave the axes (`axis_unit`, `fit_y` skip them). `logic_runs` gives a lane's
  levels with interpolated edges over the visible range; runs under a pixel wide become
  one bar per column, so a busy clock costs a line per pixel. Hover and readout show
  their level (0 or 1, no B − A).
- **Layout** (`session::plot_layout`, one for the app and agents' pictures):
  `Frame::new` places the chart (margins for the axes in use; the left one grows to fit
  the lane labels, measured by the painter's own `text_width`) and splits it: voltage
  traces above (y zooms, ticks and the box zoom's y use that part), a lane per shown
  logic trace at the bottom (26 pt, at most 60 %; alone they fill it, up to 48 pt each).
  `marks` gives the background, grid, ticks, traces (clipped to the analog part,
  `clip_polyline`) and lanes as `Mark`s, y down. The app (`plot_ui.rs`) paints them with
  egui and adds what is interactive (cursors, hover readout, the box); MCP's `plot_scene`
  flips y into a `render` scene (text in the canvas font, dashes cut by hand) and adds a
  legend above, the app's table being its legend; it needs the analysis' `logic_flags`.
- **Numbers:** read-out values go through `plot::value_label` (`reading`: volts under
  1 µV are 0 V, the solver's femtovolt noise; −0 is 0), also in the result tables and
  the schematic's tags. Axis ticks (`Scale::labelled_ticks`) share one SI prefix and
  decimal count (`plot::tick_labels`): the largest value's prefix unless that needs more
  than two decimals for the step, then the step's (at most three prefixes finer), so a
  10 µs window at 2.5 ms reads "2500 µs … 2510 µs", not "2.5 ms" everywhere; log axes
  and dB/° label each tick alone. `Scale` (linear or log) does fractions, zoom around a
  point, pan and a minimum width (flat traces still get an axis). `linear_ticks` divides
  rather than multiplies for negative exponents (3 · 0.2 ≠ 0.6) and keeps ticks at the
  range ends (0.7 / 0.1 = 6.999…).
- **Drawing cost:** `decimate` keeps each pixel column's first, min, max and last sample
  in order, plus one sample beyond each edge; the app caches it per x range, width and
  run (a million points draw as a few thousand).
- **The tab** (`Tab::Simulation(id)`, under `push_id(id)` so tabs side by side keep
  their widget state apart): the view (`PlotState`, per analysis, in memory) fits y to
  the visible part while the user hasn't zoomed y; a rerun keeps the zoom when the x
  range is the same. Cursors snap to samples, the hover readout interpolates. Box zoom
  starts at `press_origin` (egui reports drags some pixels late). Right-click opens a
  menu (Clear cursors; a right drag still pans, egui opens menus on clicks only), and the
  hover readout hides while it's open (it covered the menu).
  - The table under the plot is sized to its rows (at most 40 %) until the handle
    between them is dragged: then `SimPanel::table_share` (for every analysis, in memory;
    a double-click resets it). Gotcha: row heights are constant (`plot_ui.rs`), so
    nothing in it may come and go with the cursors: the cursor hint sits in the tool bar.
  - The table's rows are the result's signals (`report::rows`) plus, on top, each
    differential probe's (`report::diff_row`: not a signal of the result by itself), of
    the analysis' probes and the run's (`Finished::probes`), so an unticked one stays
    until a run without it. A header row comes before each signal's steps (hides them
    all). Missing signals carry a reason (`plot::Missing`, `missing_reason`: net gone, not
    simulated, pin not in the model, run again). Right-click on a row removes its probe,
    hovering one highlights its net or pin on the schematic.
  - Colours: `style::trace_color`, an 8-colour categorical palette per theme checked for
    colour-vision deficiency; past 8 they repeat dashed; a probe's colour is its index.
    The tab has the canvas background, the chart `plot_bg`, `plot_grid` and `plot_text`
    from the canvas palette, so MCP's picture matches.

## On the schematic

- **Probe tool** (`SchTool::Probe`, O) is handled by the app (`probe_ui`), which knows
  the target analysis (`SimPanel::probe_analysis`: the panel's if a sweep, else the first
  sweep). `probe_target` takes a wire, label or junction's net, else the nearest pin
  whose body (not its end) is within the tolerance; with Alt the symbol under the
  pointer (`ProbeTarget::Part`, power). The probe toggles on release (one `SetProbes`): a
  press on a net (`SimPanel::probe_drag`) released on another makes `ProbeTarget::Diff`
  (a rubber band shows meanwhile). The tool group (Probe, Run) shows while the Simulation
  panel or a simulation tab is open.
- **Overlay** (`view::sim_overlay::SimOverlay`: probed nets and pins with colours, a
  differential probe's two nets, powered parts' units framed, voltage tags, two-pin
  currents as (symbol, pin the current enters, text), `dim`, the hover): built by
  `SimUi::overlay` (cached on revision, run, probe analysis, hover and theme) and handed
  to `ViewSet::set_sim_overlay`, which redraws each sheet's `SIM_ITEM` on change, with
  the connectivity and on restyle. It shows only while the panel or a simulation tab is
  open, on the schematic's "Simulation" layer (in the layer menu, so its visibility is
  saved; `View::drawing` leaves it out of prints), hover marks on the hover layer.
  `SimPanel::hover` is cleared each frame before the tree draws and set by the Probe tool
  or a hovered table row.
- **Values** come from the panel's operating point, else the last one run; ground gets no
  tag. Voltages use `sim_voltage`, currents (tags and arrows) `sim_current`, both on
  `sim_value_bg`; three significant digits, world-sized. Parts with more than two pins get
  a hover tooltip (pin V, I, power). Tags avoid texts and each other
  (`sim_overlay::Placer`): each tries its candidate spots in order and takes the first
  that overlaps nothing in the view's `SpatialIndex` or the tags placed so far, else the
  least covered (weighted overlap). Currents go first, as they have fewer spots.
  `View::sim_tags` keeps the rects for tests.
- **Switch and potentiometer controls:** a part whose model has a control
  (`SimModel::control`) gets a toggle or slider (`SimOverlay::controls`, added after the
  overlay cache by `SimUi::controls`: the component list is cached per revision; the
  value is the drag's, else the tuner's, else the component's). They are placed first by
  the Placer (below, above, right, left of the first unit); `View::sim_controls` keeps
  their rects and slider tracks for `View::sim_control_at` (nothing while the Simulation
  layer is hidden). `sim_controls_ui` (app.rs) runs in the select branch before
  `Interaction` and takes the pointer over a control, so clicking the symbol still
  selects it: a click toggles, a press starts `SimRunner::control_drag`, which
  `SimRunner::overrides` puts on top of the tuner's (live reruns under `tune::LIVE`), and
  the release writes it with `SimUi::set_control` (one `Update`, forgets a tuned value),
  then reruns. ← / → are taken from the raw events (`consume_key` ignores Shift). A
  wiper is kept to per mille. `tune_run` and `tune_live` fall back to the values'
  operating point when no analysis is shown. The schematic control and the tuner set the
  initial state.

## Agents

- **`simulate`** (`mcp::simulation`) is prepared in `handle` (analysis by name or id,
  else the host's shown one; signals parsed against a fresh netlist: `R1.1`, `I(R1.1)`,
  `OUT`, `V(OUT)`) and run by the host through its `Session`: `start_with` plus extra
  current probes, which `Finished::probes` keeps so the result isn't stale for them, and
  `values` (`parse_values`: `R1`, a DC source's `V1`, `V1.amplitude`, checked against
  `tune::tunable`) as `Overrides`. `check` after each poll answers: done, failed, stopped
  (by the user, another analysis started), or 120 s passed (the server waits 130 s for
  it, other calls 60 s). The app answers from `SimUi::poll`; the headless host blocks in
  a poll loop with its own session (`sim_backend` lets tests fake ngspice, else its
  `engine` settings). Replies round to six significant digits, sweeps' points
  `decimate`d to at most 200. MCP also has `distortion` per transient
  signal and the plot as a `screenshot` (`spectrum` for a transient's).

## Tests

- Netlists and the raw reader (ngspice 47 fixtures in `tests/fixtures`) run everywhere.
  The circuits in `tests/all/ngspice.rs` run on every backend found, which must agree
  (same vectors and values), and skip with a note when none is. Gotcha: the test of
  ngspice exiting reruns the test binary as a child process, which would otherwise spend
  the other tests' library; tests waiting for the library allow for the others' runs.
- `tests/all/bench.rs` builds circuits by labelling pin ends; `session.rs` drives the
  session with a fake backend that waits for a gate. `mcp/tests/all/simulation.rs` uses a
  fake transient backend, and ngspice when it's there.

## Later

- Parameter sweeps show nothing until every step is done (steps don't stream, their
  points would mix): finished steps could appear as they come in, with "3 of 8 steps"
  as the progress.
- A crash inside the in-app library (a segfault, not ngspice's `ControlledExit`) takes
  the app down unless "In a separate process" is on. A long-lived worker could hold the
  library instead and be restarted after a crash, making that the default.
- KiCad simulation import gaps: IBIS (KIBIS), transmission lines, coupled inductors
  (`K`), a potentiometer's `log` taper; the workbook (`.wbk`: plotted signals, cursors)
  and `.probe` / `.save` become no probes; `.control` scripts are dropped; a
  subcircuit's instance parameters aren't passed through a pin-joining wrapper; nested
  DC sweeps keep the first.
- Our own simulation engine in Rust beside ngspice, chosen in Settings: modified nodal
  analysis, Newton–Raphson, trapezoidal/Gear integration, a sparse solver; R, C, L,
  sources, diode, BJT, MOS level 1 first. A port of ngspice isn't realistic (~730k lines
  of C; matching its convergence behaviour and the quirks vendor models rely on is the
  hard part), so ngspice would stay for vendor models and KiCad projects.
- Plot: trace order of the user's choosing (buttons or drag and drop in the readout;
  traces are in name order now), overlays of earlier runs, PNG export from the GUI (MCP's
  screenshot renders it offscreen already), the zoom saved in the workspace; several plot
  panes per analysis (stacked, shared x), saved plot layouts.
- Schematic values: values at the cursor of a sweep (scrubbing), currents of bigger parts
  as tags; a pinned "always" (they only show while the Simulation panel or a simulation
  tab is open).
- Expressions of signals (`V(OUT)/V(IN)`, `abs(I(R1.1))`); complex power for AC.
- Simulation tree: drag to reorder simulations; an agent's run showing its tab (it only
  marks the tree row today).
- Per-unit models for multi-unit parts (a dual op amp as one subcircuit instance per
  unit): a model covers every unit's pins at once today.
- Syntax highlighting in the model text field; an inline analysis for `simulate` (agents
  add one with `AddAnalysis` first).
- Source symbols that show the selected waveform (sine, square, ramp glyph), which needs
  symbols drawn from component data.
- `.include` / `.lib` of external model files (relative to the project), a project model
  library browser, vendor model import (pasting a whole `.lib` with many `.subckt`s and
  picking one).
- Noise, pole-zero, sensitivity, Monte Carlo with part tolerances, temperature sweeps,
  worst case.
- Distortion: THD over a sweep's steps (against the source amplitude: the clipping point;
  against frequency), which needs a measurement per step; a "precise" transient option
  (tighter `reltol`, a max step from the source frequency) instead of `.options` in
  Extra; a known fundamental (the source's) instead of the measured one; spectrum window
  choices (flat top for levels) and averaging; harmonic markers on the spectrum.
- Logic lanes: buses (several logic traces as one lane with a hex value), a threshold
  per probe instead of halfway.
- Digital nets: today the 74HC models bridge to analog at every pin, so every net is
  analog. Nets between digital pins could stay XSPICE digital nodes (faster for big
  logic): sort nets into digital and analog, insert bridges where they meet, and read
  digital nodes back (not in the raw file: the shared library's event callbacks or a VCD
  dump), also through the worker.
- 74HC supply current: the logic models' outputs take their current from GND, not
  through VCC, and there's no quiescent or switching current, so a power analysis shows
  the parts taking none. A B-source current from VCC matching each output's, plus a
  small quiescent current, would fix it.
- Switches: several toggle times, voltage-controlled ones, contact bounce, the toggle
  time in the tuner, sweeps and `simulate`'s `values`, the schematic control showing a
  toggling switch; relays; transformers and coupled inductors (`K` lines), transmission
  lines.
- Sweeps: two parameters (nested), a measurement plotted over the stepped value (the
  −3 dB point against R1), steps of other model parameters or the temperature; the
  Simulation panel's result table shows the first step only.
- Tuner: other model parameter overrides as rows (`TuneParam::Param` carries them; ranges
  are the missing part); agents have no tuner tool (`simulate`'s `values` do the same for
  one run).
- Probes and operating point values on sub-sheet instances once sheets can be reused.
- Board-aware simulation (track resistance, parasitic capacitance from the layout).
- KiCad export of simulation fields (`Sim.*`) and of the setup as directive texts.
