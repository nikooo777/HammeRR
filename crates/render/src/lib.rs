//! wgpu renderer for Source maps, independent of the editor UI.

pub mod camera;
mod channel;
pub mod color_correction;
pub mod compiled_details;
pub mod compiled_faces;
pub mod fog;
pub mod gpu;
mod grid;
pub mod handles;
pub mod icons;
pub mod lighting;
pub mod materials;
pub use materials::animation::{
    MAX_TIME_SECONDS as MAX_MATERIAL_TIME_SECONDS, checked_time as checked_material_animation_time,
};
pub mod models;
pub mod normal_maps;
pub mod particle_preview;
pub mod presentation;
pub mod reference_images;
pub mod references;
pub mod ropes;
pub mod scene;
pub mod scene_display;
pub mod sky;
pub mod sky3d;

pub use camera::{Camera, Projection};
pub use channel::LightingChannel;
pub use gpu::{
    AreaGuide, BrushGuide, COLOR_FORMAT, ClipGuide, GpuContext, GpuScene, PaintGuide, RenderTarget,
    Renderer, SceneKey, SurfaceView, ViewOptions,
};
pub use materials::{MaterialId, MaterialLibrary};
pub use scene::SceneMesh;
pub use scene_display::{ResolvedSceneDisplay, SceneDisplay};
pub use wgpu;
