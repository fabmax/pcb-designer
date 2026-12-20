//! GPU canvas renderer for the schematic and PCB editors.
//!
//! The CPU side ([`Scene`]) holds instanced primitives grouped into render layers and
//! tracks what changed. The GPU side ([`gpu::Renderer`], [`gpu::GpuScene`]) uploads only
//! the dirty parts and draws every primitive as an instanced quad that is shaded with a
//! signed distance function. Edges are therefore exact at every zoom level and panning or
//! zooming only touches a single uniform.

pub mod board3d;
pub mod camera;
pub mod gpu;
pub mod offscreen;
pub mod orbit;
pub mod primitive;
pub mod scene;
pub mod tess;

pub use board3d::{BoardLook, BoardScene};
pub use camera::Camera;
/// The canvas font (its own crate: what needs glyphs without a GPU uses it directly).
pub use font;
pub use orbit::OrbitCamera;
pub use primitive::{Color, Instance};
pub use scene::{ItemId, LayerDraw, LayerId, Scene, SceneUpload};
