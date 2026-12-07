//! The simulation setup as project content: undo, validation, files.

use editor_core::{Command, Editor};
use model::*;

fn setup() -> Simulation {
    Simulation {
        analyses: vec![
            Analysis::new("Transient", AnalysisKind::Tran { stop: 1e-3, step: None, start: 0.0, max_step: None }),
            Analysis::new("Bode", AnalysisKind::Ac { start: 10.0, stop: 1e6, points_per_decade: 50 }),
        ],
        supplies: vec![Supply { net: "+5V".into(), voltage: 5.0 }],
        tune: vec![TuneRow {
            param: TuneParam::Source { component: Id::new(), field: "amplitude".into() },
            min: 0.0,
            max: 2.0,
            snap: Snap::None,
        }],
        ..Default::default()
    }
}

#[test]
fn set_simulation_undoes_and_saves() {
    let mut ed = Editor::new(Project::new("t"));
    let setup = setup();
    let changes = ed.execute(Command::SetSimulation { simulation: setup.clone() }).unwrap();
    assert!(changes.simulation_changed());
    assert!(!changes.erc_changed() && !changes.board_setup_changed());
    assert_eq!(ed.project().schematic.simulation, setup);

    let dir = tempfile::tempdir().unwrap();
    io::save_project(ed.project(), dir.path()).unwrap();
    let loaded = io::load_project(dir.path()).unwrap();
    assert_eq!(loaded.schematic.simulation, setup);

    ed.undo().unwrap();
    assert!(ed.project().schematic.simulation.is_default());
    // An empty setup isn't written.
    io::save_project(ed.project(), dir.path()).unwrap();
    let text = std::fs::read_to_string(dir.path().join(io::SCHEMATIC_FILE)).unwrap();
    assert!(!text.contains("simulation"), "{text}");
}

#[test]
fn bad_setups_are_refused() {
    let mut ed = Editor::new(Project::new("t"));
    let refused = |ed: &mut Editor, f: &dyn Fn(&mut Simulation)| {
        let mut s = setup();
        f(&mut s);
        ed.execute(Command::SetSimulation { simulation: s }).unwrap_err().to_string()
    };
    assert!(refused(&mut ed, &|s| s.analyses[1].name = "transient".into()).contains("used twice"));
    assert!(refused(&mut ed, &|s| s.analyses[0].name = " ".into()).contains("needs a name"));
    assert!(
        refused(&mut ed, &|s| s.analyses[0].kind =
            AnalysisKind::Tran { stop: 0.0, step: None, start: 0.0, max_step: None })
        .contains("stop > 0")
    );
    assert!(
        refused(&mut ed, &|s| s.analyses[1].kind = AnalysisKind::Ac { start: 0.0, stop: 1.0, points_per_decade: 10 })
            .contains("0 < start < stop")
    );
    assert!(
        refused(&mut ed, &|s| s.analyses[0].kind =
            AnalysisKind::Dc { source: Id::new(), start: 0.0, stop: 1.0, step: 0.0 })
        .contains("non-zero step")
    );
    let row =
        |min: f64, max: f64| TuneRow { param: TuneParam::Value { component: Id::new() }, min, max, snap: Snap::E24 };
    assert!(refused(&mut ed, &|s| s.tune = vec![row(10.0, 1.0)]).contains("min < max"));
    assert!(refused(&mut ed, &|s| s.tune = vec![row(0.0, 1.0)]).contains("positive"));
    assert!(
        refused(&mut ed, &|s| {
            let r = row(1.0, 10.0);
            s.tune = vec![r.clone(), r];
        })
        .contains("twice")
    );
    assert!(ed.project().schematic.simulation.is_default());
}

/// The granular commands change one thing and leave the rest as it is now.
#[test]
fn granular_commands_change_one_thing() {
    let mut ed = Editor::new(Project::new("t"));
    let setup = setup();
    ed.execute(Command::SetSimulation { simulation: setup.clone() }).unwrap();
    let sim = |ed: &Editor| ed.project().schematic.simulation.clone();
    let (tran, bode) = (setup.analyses[0].id, setup.analyses[1].id);

    // Probes of one analysis; the other and the circuit stay.
    let probes = vec![Probe::voltage("OUT", None)];
    ed.execute(Command::SetProbes { analysis: bode, probes: probes.clone() }).unwrap();
    assert_eq!(sim(&ed).analyses[1].probes, probes);
    assert_eq!(sim(&ed).analyses[0], setup.analyses[0]);
    assert_eq!(sim(&ed).supplies, setup.supplies);

    // An analysis as a whole, added and removed.
    let op = Analysis::new("Operating point", AnalysisKind::Op);
    ed.execute(Command::AddAnalysis { analysis: op.clone() }).unwrap();
    assert_eq!(sim(&ed).analyses.len(), 3);
    let again = Analysis::new("operating POINT", AnalysisKind::Op);
    assert!(ed.execute(Command::AddAnalysis { analysis: again }).is_err(), "a name used twice");
    assert!(ed.execute(Command::AddAnalysis { analysis: op.clone() }).is_err(), "an id used twice");
    ed.execute(Command::SetAnalysis { analysis: Analysis { name: "OP".into(), ..op.clone() } }).unwrap();
    assert_eq!(sim(&ed).analyses[2].name, "OP");
    ed.execute(Command::RemoveAnalysis { id: tran }).unwrap();
    assert!(ed.execute(Command::RemoveAnalysis { id: tran }).is_err());
    assert_eq!(sim(&ed).analyses.len(), 2);
    assert_eq!(sim(&ed).analyses[0].probes, probes, "the probes set before are still there");

    // The circuit settings and the tuner.
    let circuit = SimCircuit { temperature: 85.0, ..sim(&ed).circuit() };
    ed.execute(Command::SetSimCircuit { circuit }).unwrap();
    ed.execute(Command::SetTuneRows { rows: vec![] }).unwrap();
    assert_eq!((sim(&ed).temperature, sim(&ed).tune.len(), sim(&ed).supplies.len()), (85.0, 0, 1));
    ed.undo().unwrap();
    assert_eq!(sim(&ed).tune, setup.tune);
}

/// A setup edited as a copy becomes the commands for what differs.
#[test]
fn setup_edits_are_the_difference() {
    let before = setup();
    assert!(Command::simulation_edits(&before, &before).is_empty());

    let mut after = before.clone();
    after.analyses[0].probes.push(Probe::voltage("OUT", None));
    let edits = Command::simulation_edits(&before, &after);
    assert!(matches!(&edits[..], [Command::SetProbes { analysis, .. }] if *analysis == before.analyses[0].id));

    let mut after = before.clone();
    after.analyses[1].name = "Loop gain".into();
    after.analyses.remove(0);
    after.analyses.push(Analysis::new("OP", AnalysisKind::Op));
    after.temperature = 50.0;
    let edits = Command::simulation_edits(&before, &after);
    let kinds: Vec<&str> = edits
        .iter()
        .map(|c| match c {
            Command::RemoveAnalysis { .. } => "remove",
            Command::SetAnalysis { .. } => "set",
            Command::AddAnalysis { .. } => "add",
            Command::SetSimCircuit { .. } => "circuit",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["remove", "set", "add", "circuit"]);
    // Applied, they give `after`.
    let mut ed = Editor::new(Project::new("t"));
    ed.execute(Command::SetSimulation { simulation: before.clone() }).unwrap();
    for c in edits {
        ed.execute(c).unwrap();
    }
    assert_eq!(ed.project().schematic.simulation, after);

    // Another order needs the whole setup.
    let mut after = before.clone();
    after.analyses.swap(0, 1);
    assert!(matches!(&Command::simulation_edits(&before, &after)[..], [Command::SetSimulation { .. }]));
}

/// Deleting what a setup refers to doesn't lock the setup: a DC sweep whose source is
/// gone stays, and other edits still go through (the netlist reports it when run).
#[test]
fn a_missing_swept_source_does_not_refuse_setup_edits() {
    let mut ed = Editor::new(Project::new("t"));
    let dc = Analysis::new("Sweep", AnalysisKind::Dc { source: Id::new(), start: 0.0, stop: 5.0, step: 0.1 });
    ed.execute(Command::AddAnalysis { analysis: dc }).unwrap();
    ed.execute(Command::AddAnalysis { analysis: Analysis::new("OP", AnalysisKind::Op) }).unwrap();
    assert_eq!(ed.project().schematic.simulation.analyses.len(), 2);
}
