//! What one open project is, without a GUI: between the editing core and the shells (the
//! app's windows, the MCP host without one). It grows by taking over what the shells
//! each held a copy of; see PLAN.md, "Session (`session`)".

pub mod sim_runner;

pub use sim_runner::SimRunner;
