//! The crate's integration tests, as one binary (each test binary costs link time and a
//! first-launch check on macOS). Add new test files as modules here.

mod arc_tracks;
mod arrange;
mod canvas_tool;
mod clipboard;
mod drag;
mod elem_props;
mod findings;
mod footprint_fields;
mod frames;
mod gerber;
mod grips;
mod interaction;
mod keepouts;
mod layers;
mod loose_ends;
mod net_labels;
mod object_json;
mod part_editor;
mod part_preview;
mod part_tools;
mod pcb_tools;
mod print;
mod probe;
mod props;
mod saved_files;
mod sch_tools;
mod sheets;
mod sim_overlay;
mod straighten;
mod text_edit;
mod theme;
mod view_set;
