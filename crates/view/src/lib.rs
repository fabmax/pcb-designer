//! Everything between the document model and the GUI toolkit:
//!
//! * [`View`]: draws the schematic or the board into a [`render::Scene`] and keeps it up
//!   to date incrementally from [`editor_core::ChangeSet`]s; spatial index for hit testing.
//! * [`Document`]: an [`editor_core::DocCore`] (the project, its history and what is
//!   derived from it) with a [`ViewSet`] that follows it.
//! * [`Interaction`]: selection, hover, box selection, dragging with grid snapping,
//!   rotate/mirror/flip/delete. Independent of egui, so it is unit-testable.

pub mod array;
pub mod bend;
pub mod clipboard;
pub mod demo;
pub mod describe;
pub mod document;
mod draw;
pub mod drawing;
pub mod findings;
pub mod frame;
pub mod gerber_view;
pub mod handles;
pub mod hint;
pub mod image_tool;
pub mod index;
pub mod interaction;
pub mod item;
pub mod library_doc;
pub mod list_nav;
pub mod measure;
pub mod multi;
pub mod net_labels;
pub mod pcb_tools;
pub mod print;
pub mod probe;
pub mod project_libs;
pub mod sch_tools;
pub mod sim_overlay;
pub mod style;
pub mod text_edit;
pub mod tool_memory;
pub mod tools;
pub mod tree;
pub mod view;

pub use document::{Document, DrcReport, GerberExport, ProjectTarget, ViewSet};
pub use gerber;
pub use gerber_view::GerberView;
pub use interaction::{Edit, Interaction, KeyAction, PointerInput, SnapKeys, Target};
pub use item::{Elem, Item, ItemTarget, ItemView};
pub use library_doc::LibraryDoc;
pub use view::{HIDDEN_BY_DEFAULT, LayerEntry, View, ViewId, ViewKind};
