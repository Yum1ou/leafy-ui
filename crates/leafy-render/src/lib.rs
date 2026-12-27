//! `leafy-render` — CPU-side rendering for LeafyUI.
//!
//! This crate owns everything that can be tested without a GPU: the scene and
//! vertex format, the shader sources, the blur chain plan, the glyph atlas and
//! text layout. The compositor backend binds these to GLES; nothing here
//! allocates per frame, and every cache has a hard memory bound with an
//! explicit unload path.

pub mod atlas;
mod backup;
pub mod cursor;
pub mod emoji;
pub mod png;
pub mod scene;
pub mod shaders;
pub mod software;
pub mod text;

pub use atlas::{Atlas, AtlasSlot, GlyphKey, MAX_BLUR};
pub use png::{decode_png, Image};
pub use scene::{smooth_min, BlurPlan, Cmd, Corners, Goo, ImageCmd, Scene, Vertex};
pub use software::Canvas;
pub use text::{blur_coverage, blur_pad, TextEngine, TextError, TextQuad};

// Re-exported so widget crates only need this crate.
pub use leafy_core::color::Color;
pub use leafy_core::glass::Glass;
pub use leafy_core::layout::{Edges, Rect};
pub use leafy_core::theme::Theme;
