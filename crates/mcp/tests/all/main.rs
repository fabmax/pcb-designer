//! The crate's integration tests, as one binary (each test binary costs link time and a
//! first-launch check on macOS). Add new test files as modules here.

mod checks;
mod end_to_end;
mod examples;
mod gerber_export;
mod kicad_headless;
mod kicad_project;
mod lcsc;
mod library_tools;
mod pins;
mod relay;
mod replies;
mod routing;
mod sheets_clip;
mod simulation;
mod stdio;
mod straighten;
mod summary;
mod texts;
