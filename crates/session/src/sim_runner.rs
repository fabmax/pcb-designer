//! Running simulations of a project: ngspice (found once), the run going on, Run all's
//! queue, which results are out of date, and the tuned values runs use. GUI-free: the
//! Simulation panel shows it, an MCP host without a window drives it the same way.

use std::collections::{HashSet, VecDeque};
use web_time::{Duration, Instant};

use model::*;
use rustc_hash::FxHashMap;
use sim::{Attempt, Level, Outcome};
use view::Document;

/// The simulation runs of one project.
#[derive(Default)]
pub struct SimRunner {
    pub session: sim::Session,
    /// Run all: the simulations still to run, and how the batch went so far.
    queue: VecDeque<Id>,
    batch: Option<Batch>,
    /// The error count of each simulation's last attempt that failed (cleared when it
    /// runs through).
    failed: FxHashMap<Id, usize>,
    /// The stale simulations as last checked, and when (and at which revision) that was.
    stale: HashSet<Id>,
    stale_checked: Option<(Instant, u64)>,
    /// ngspice as found (once; again when the settings change).
    engine: Option<sim::Engine>,
    /// The tuner's slider values (its rows are the setup's).
    pub tuner: sim::tune::Tuner,
    /// A potentiometer's slider dragged on the schematic: the component and the
    /// position. Runs use it until the release writes it into the component.
    pub control_drag: Option<(Id, f64)>,
}

/// How a Run all went so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Batch {
    ran: usize,
    failed: usize,
    /// The simulation it started last (a run going on that it didn't start is replaced).
    started: Option<Id>,
}

/// At most this often the outdated marks are checked (a netlist per simulation).
const STALE_EVERY: Duration = Duration::from_secs(1);

impl SimRunner {
    /// A new project: no results, nothing queued or tuned.
    pub fn clear(&mut self) {
        self.session.clear();
        self.queue.clear();
        self.batch = None;
        self.failed.clear();
        self.stale.clear();
        self.stale_checked = None;
        self.tuner.reset();
    }

    /// Drops Run all's queue (a single run, an agent's run, takes over).
    pub fn drop_queue(&mut self) {
        self.queue.clear();
        self.batch = None;
    }

    /// Whether Run all still has `analysis` to run.
    pub fn is_queued(&self, analysis: Id) -> bool {
        self.queue.contains(&analysis)
    }

    /// The error count of the last attempt of `analysis`, if it failed.
    pub fn failed(&self, analysis: Id) -> Option<usize> {
        self.failed.get(&analysis).copied()
    }

    /// Whether the result of `analysis` is out of date (as of [`check_stale`](Self::check_stale)).
    pub fn is_stale(&self, analysis: Id) -> bool {
        self.stale.contains(&analysis)
    }

    /// Notes that the last attempt of `analysis` failed with `errors` errors.
    pub fn set_failed(&mut self, analysis: Id, errors: usize) {
        self.failed.insert(analysis, errors);
    }

    /// Notes that the result of `analysis` is out of date.
    pub fn set_stale(&mut self, analysis: Id) {
        self.stale.insert(analysis);
    }

    /// The simulator of `analysis`: ngspice as found with `settings` (once).
    pub fn backend(&mut self, a: &Analysis, settings: &sim::EngineSettings) -> Result<sim::SharedBackend, String> {
        self.engine(settings).backend(a)
    }

    /// Looks for ngspice again (the settings changed).
    pub fn forget_ngspice(&mut self) {
        self.engine = None;
    }

    /// ngspice, found once (the library and the executable).
    pub fn engine(&mut self, settings: &sim::EngineSettings) -> &sim::Engine {
        self.engine.get_or_insert_with(|| sim::Engine::find(settings))
    }

    /// Why ngspice can't run (nothing found, a configured path that doesn't work).
    pub fn engine_error(&self) -> Option<String> {
        let e = self.engine.as_ref()?;
        e.error.clone().or_else(|| {
            (e.library.is_none() && e.worker.is_none() && !e.browser).then(|| "ngspice is not available".to_string())
        })
    }

    /// The tuned values that differ from the document's.
    pub fn tuned(&self, project: &Project) -> Vec<(TuneParam, f64)> {
        self.tuner.changed(project, &project.schematic.simulation.tune, None)
    }

    /// The components runs of `a` use: the tuned values put in (but the parameter it
    /// sweeps).
    pub fn overrides(&self, project: &Project, a: &Analysis) -> sim::tune::Overrides {
        let swept = a.step.as_ref().map(|s| &s.param);
        let o = self.tuner.overrides(project, &project.schematic.simulation.tune, swept);
        match self.control_drag {
            Some((component, v)) => {
                let param = TuneParam::Param { component, name: SimControl::Position.param().into() };
                o.try_with(project, &param, v).unwrap_or(o)
            }
            None => o,
        }
    }

    /// Starts `analysis` (a single run: Run all's queue is dropped). Returns an error to
    /// show when ngspice is missing or the netlist has errors.
    pub fn run(&mut self, doc: &mut Document, analysis: Id, engine: &sim::EngineSettings) -> Result<(), String> {
        self.drop_queue();
        self.start(doc, analysis, engine)
    }

    fn start(&mut self, doc: &mut Document, analysis: Id, engine: &sim::EngineSettings) -> Result<(), String> {
        self.engine(engine);
        doc.update_connectivity(false);
        let project = doc.project();
        let Some(a) = project.schematic.simulation.analyses.iter().find(|a| a.id == analysis) else {
            return Err("No such analysis".into());
        };
        let overrides = self.overrides(project, a);
        let backend = self.engine.as_ref().expect("found above").backend(a)?;
        if self.session.start_with(project, doc.connectivity(), a, &[], &overrides, backend) {
            Ok(())
        } else {
            self.failed.insert(a.id, error_count(self.session.attempt()));
            Err(format!("{} not started: {}", a.name, errors_text(self.session.attempt())))
        }
    }

    /// Run all: every simulation in order, one after the other (replacing a Run all
    /// going on). [`next_in_queue`](Self::next_in_queue) starts them.
    pub fn run_all(&mut self, setup: &Simulation) {
        self.queue = setup.analyses.iter().map(|a| a.id).collect();
        self.batch = Some(Batch::default());
    }

    /// Whether a Run all is going on.
    pub fn running_all(&self) -> bool {
        self.batch.is_some()
    }

    /// Stops the run going on, and Run all's queue.
    pub fn stop(&mut self) {
        self.queue.clear();
        self.batch = None;
        self.session.stop();
    }

    /// Per frame, while nothing runs: starts Run all's next simulation (skipping those
    /// that can't start). At the end, the status line: "Ran 4 simulations, 1 failed".
    pub fn next_in_queue(&mut self, doc: &mut Document, engine: &sim::EngineSettings) -> Option<String> {
        let batch = self.batch?;
        if self.session.running().is_some() && batch.started.is_some() {
            return None;
        }
        while let Some(id) = self.queue.pop_front() {
            if !doc.project().schematic.simulation.analyses.iter().any(|a| a.id == id) {
                continue;
            }
            let started = self.start(doc, id, engine);
            let batch = self.batch.as_mut().expect("going on");
            batch.started = Some(id);
            match started {
                Ok(()) => return None,
                Err(_) => {
                    batch.ran += 1;
                    batch.failed += 1;
                }
            }
        }
        let b = self.batch.take()?;
        Some(batch_text(b.ran, b.failed))
    }

    /// Checks which simulations are stale, at most once a second and only after an edit
    /// or a run (a netlist per simulation).
    pub fn check_stale(&mut self, doc: &Document) {
        let now = Instant::now();
        let runs: u64 = doc
            .project()
            .schematic
            .simulation
            .analyses
            .iter()
            .filter_map(|a| self.session.result(a.id).map(|f| f.run))
            .sum();
        let key = doc.revision.wrapping_add(runs.wrapping_mul(0x9e37_79b9));
        if self.stale_checked.is_some_and(|(at, k)| k == key || now - at < STALE_EVERY) {
            return;
        }
        self.stale_checked = Some((now, key));
        let project = doc.project();
        self.stale.clear();
        for a in &project.schematic.simulation.analyses {
            if self.session.result(a.id).is_none() {
                continue;
            }
            let overrides = self.overrides(project, a);
            if self.session.is_stale(project, doc.connectivity(), a, &overrides, doc.revision) {
                self.stale.insert(a.id);
            }
        }
    }

    /// Per frame: collects a finished run: `Ok(sweep)` when it worked (a sweep: it has a
    /// plot), else a status line. Results of analyses that are gone are dropped.
    pub fn poll(&mut self, doc: &Document) -> Option<Result<bool, String>> {
        let setup = &doc.project().schematic.simulation;
        self.session.retain(|id| setup.analyses.iter().any(|a| a.id == id));
        self.tuner.retain(&setup.tune);
        let outcome = self.session.poll()?;
        let attempt = self.session.attempt()?;
        let id = attempt.analysis;
        match &outcome {
            Outcome::Failed(_) => _ = self.failed.insert(id, error_count(Some(attempt))),
            Outcome::Done => {
                self.failed.remove(&id);
                self.stale.remove(&id);
            }
            _ => {}
        }
        if let Some(b) = &mut self.batch
            && b.started == Some(id)
        {
            b.ran += 1;
            b.failed += usize::from(matches!(outcome, Outcome::Failed(_)));
            // Run all says how it went at its end (`next_in_queue`).
            return None;
        }
        match outcome {
            Outcome::Failed(_) => {
                Some(Err(format!("Simulation of {} failed: {}", attempt.name, errors_text(self.session.attempt()))))
            }
            Outcome::Done => {
                let sweep = self.session.result(id).is_some_and(|f| f.result.scale().is_some());
                Some(Ok(sweep))
            }
            _ => None,
        }
    }
}

/// The errors of an attempt, one per line.
pub fn errors_text(attempt: Option<&Attempt>) -> String {
    let errors: Vec<&str> = attempt
        .iter()
        .flat_map(|a| &a.problems)
        .filter(|p| p.level == Level::Error)
        .map(|p| p.message.as_str())
        .collect();
    match errors.as_slice() {
        [] => "unknown error".into(),
        [one] => one.to_string(),
        [first, rest @ ..] => format!("{first} (and {} more)", rest.len()),
    }
}

/// The number of errors of an attempt (at least one: it failed).
pub fn error_count(attempt: Option<&Attempt>) -> usize {
    attempt.map_or(0, |a| a.problems.iter().filter(|p| p.level == Level::Error).count()).max(1)
}

/// Run all's status line: "Ran 4 simulations, 1 failed".
pub fn batch_text(ran: usize, failed: usize) -> String {
    let ran = if ran == 1 { "Ran 1 simulation".to_string() } else { format!("Ran {ran} simulations") };
    if failed == 0 { ran } else { format!("{ran}, {failed} failed") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_all_queues_and_stop_drops_the_queue() {
        let mut runner = SimRunner::default();
        let mut setup = Simulation::default();
        let (a, b) = (Analysis::new("A", AnalysisKind::Op), Analysis::new("B", AnalysisKind::Op));
        setup.analyses = vec![a.clone(), b.clone()];
        runner.run_all(&setup);
        assert!(runner.running_all() && runner.is_queued(a.id) && runner.is_queued(b.id));
        runner.stop();
        assert!(!runner.running_all() && !runner.is_queued(a.id));
        runner.set_failed(a.id, 3);
        runner.set_stale(b.id);
        assert_eq!((runner.failed(a.id), runner.is_stale(b.id)), (Some(3), true));
        runner.clear();
        assert_eq!((runner.failed(a.id), runner.is_stale(b.id)), (None, false));
        assert_eq!(batch_text(4, 1), "Ran 4 simulations, 1 failed");
    }
}
