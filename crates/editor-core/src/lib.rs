//! Editing core: serializable [`Command`]s executed as atomic transactions on a
//! [`model::Project`], with undo/redo and automatic schematic → board sync.
//!
//! Every command records object-level [`Change`]s (before/after snapshots). Undo and redo
//! replay them, and the same change sets tell views what to update.

pub mod art;
pub mod bridge;
pub mod bus;
pub mod clearance;
pub mod clip;
pub mod command;
pub mod connectivity;
pub mod copper;
pub mod doc;
pub mod drc;
pub mod editor;
pub mod elements;
pub mod erc;
pub mod fab;
pub mod fillet;
pub mod history;
pub mod loose_end;
pub mod query;
pub mod route_check;
pub mod router;
mod rubber_band;
mod segment_tidy;
pub mod straighten;
mod sync;
pub mod thin;
pub mod track_band;
pub mod transaction;
mod union_find;
pub mod zones;

pub use command::{Command, SymbolTextPlace};
pub use doc::{DocCore, DrcReport, StraightenOutcome, new_group};
pub use editor::{Batch, BatchError, Editor};
pub use transaction::{Change, ChangeSet};

use model::ObjectId;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CommandError {
    #[error("object not found: {0:?}")]
    NotFound(ObjectId),
    #[error("object already exists: {0:?}")]
    Duplicate(ObjectId),
    #[error("invalid command: {0}")]
    Invalid(String),
    #[error("not allowed: {0}")]
    Forbidden(String),
}
