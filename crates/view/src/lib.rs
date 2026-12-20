//! Everything between the document model and the GUI toolkit:
//!
//! * [`View`]: draws the schematic or the board into a [`render::Scene`] and keeps it up
//!   to date incrementally from [`editor_core::ChangeSet`]s; spatial index for hit testing.
//! * [`ViewSet`]: the views of a project (its sheets and its board), following an
//!   [`editor_core::DocCore`] (the project, its history and what is derived from it) by
//!   its change log. A window has one; [`Document`] is a core with one set, for tests,
//!   examples and the command line.
//! * [`Interaction`]: selection, hover, box selection, dragging with grid snapping,
//!   rotate/mirror/flip/delete. Independent of egui, so it is unit-testable.

pub mod arrange;
pub mod array;
pub mod bend;
pub mod board3d;
pub mod canvas_tool;
pub mod clipboard;
pub mod demo;
pub mod describe;
pub mod document;
mod draw;
pub mod drawing;
pub mod export;
pub mod findings;
pub mod frame;
pub mod gerber_view;
pub mod grips;
pub mod handles;
pub mod hint;
pub mod image_tool;
pub mod index;
pub mod interaction;
pub mod item;
pub mod library_doc;
pub mod list_nav;
pub mod measure;
pub mod net_labels;
pub mod pcb_tools;
pub mod print;
pub mod probe;
pub mod project_libs;
pub mod props;
pub mod sch_tools;
pub mod sim_overlay;
pub mod step_back;
pub mod straighten_tool;
pub mod style;
pub mod text_edit;
pub mod tool_memory;
pub mod tools;
pub mod tree;
pub mod view;
pub mod view_set;

pub use document::Document;
pub use editor_core::{DocCore, DrcReport};
pub use export::GerberExport;
pub use gerber;
pub use gerber_view::GerberView;
pub use interaction::{Edit, Interaction, KeyAction, PointerInput, SnapKeys, Target};
pub use item::{Elem, Item, ItemTarget, ItemView};
pub use library_doc::LibraryDoc;
pub use view::{HIDDEN_BY_DEFAULT, LayerEntry, View, ViewId, ViewKind};
pub use view_set::{ProjectTarget, ViewSet};
