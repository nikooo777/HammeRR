//! wgpu device setup, pipelines, and drawing.

use std::mem::size_of;
use std::time::Duration;

use source_formats::vtf::{ImageFormat, Vtf};
use wgpu::util::DeviceExt;

use crate::camera::Camera;
use crate::compiled_faces::materials::MaterialLighting;
use crate::materials::{MaterialId, MaterialInfo, MaterialLibrary};
use crate::scene::{Batch, LineVertex, SceneMesh, Vertex};

mod baked_faces;
pub(crate) use baked_faces::GPU_MATERIAL_OVERHEAD;
mod color_correction;
mod detail_radiance;
mod environment;
mod glow;
mod lighting;
mod miniature;
mod particle_card;
mod particle_refract;
mod particles;
mod scene_display;
mod water;

/// The view format the pipelines render into; see [`RenderTarget`].
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const ADDITIVE_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};
const MAX_SCRATCH_TARGETS: usize = 4;
const PARTICLE_FRAMEBUFFER_AXIS: u32 = 1024;
const PARTICLE_FINITE_DEPTH_MIN: f32 = 1.0 / 16_777_216.0;
const READBACK_TIMEOUT: Duration = Duration::from_secs(5);
/// Linear-space clear color; a dark slate like most modern editors.
const CLEAR_COLOR: wgpu::Color = wgpu::Color {
    r: 0.012,
    g: 0.014,
    b: 0.018,
    a: 1.0,
};

fn particle_framebuffer_size((width, height): (u32, u32)) -> (u32, u32) {
    let axis = |extent: u32| 1 << extent.min(PARTICLE_FRAMEBUFFER_AXIS).ilog2();
    (axis(width), axis(height))
}

#[derive(Debug, Clone)]
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// Picks the high-performance adapter and enables BC texture compression
    /// when available, so DXT textures upload without decoding.
    pub fn new() -> Result<Self, String> {
        let descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        let backends = descriptor.backends;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let supports_renderer = |adapter: &wgpu::Adapter| {
            adapter.get_downlevel_capabilities().flags.contains(
                wgpu::DownlevelFlags::VIEW_FORMATS
                    | wgpu::DownlevelFlags::VERTEX_STORAGE
                    | wgpu::DownlevelFlags::COMPUTE_SHADERS,
            ) && adapter.limits().max_storage_buffers_per_shader_stage >= 5
        };
        let adapter = if supports_renderer(&adapter) {
            adapter
        } else {
            let name = adapter.get_info().name;
            pollster::block_on(instance.enumerate_adapters(backends)).into_iter().find(supports_renderer)
                .ok_or_else(|| format!("GPU adapter {name:?} cannot run the map renderer. It needs texture views, compute shaders, vertex storage and five storage buffers per shader stage"))?
        };
        let features = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("map renderer"),
            required_features: features,
            required_limits: adapter.limits(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| format!("could not open GPU device: {e}"))?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }

    fn supports_bc(&self) -> bool {
        self.device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    }
}

/// A colour target that Slint can display. Slint composites in sRGB space,
/// so the texture is plain `Rgba8Unorm` holding sRGB-encoded bytes, written
/// through an sRGB view that does the encoding.
pub struct RenderTarget {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

impl RenderTarget {
    pub fn new(ctx: &GpuContext, width: u32, height: u32) -> Self {
        let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render target"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[COLOR_FORMAT],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(COLOR_FORMAT),
            ..Default::default()
        });
        Self { texture, view }
    }

    pub fn try_new(ctx: &GpuContext, width: u32, height: u32) -> Result<Self, String> {
        scene_display::target_bytes(ctx, (width, height), 4)?;
        scene_display::drain(ctx)?;
        let allocation = ctx.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = ctx.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = Self::new(ctx, width, height);
        let completion = scene_display::drain(ctx);
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!("Presentation target allocation failed: {error}"));
        }
        completion?;
        Ok(target)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.texture.width(), self.texture.height())
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    light_dir: [f32; 4],
    eye: [f32; 4],
    surface_view: [u32; 4],
    fog_color: [f32; 4],
    fog_range: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    sky_params: [f32; 4],
    lighting_settings: [f32; 4],
    scene_display: [f32; 4],
    lighting_lights: [crate::lighting::Light; crate::lighting::MAX_LIGHTS],
    water_capture: [f32; 4],
    water_mins: [f32; 4],
    water_maxs: [f32; 4],
    viewport: [f32; 4],
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceView {
    #[default]
    Textured,
    Flat,
    Wireframe,
    LightmapDensity,
    SmoothingGroups,
}

impl SurfaceView {
    pub const ALL: [Self; 5] = [
        Self::Textured,
        Self::Flat,
        Self::Wireframe,
        Self::LightmapDensity,
        Self::SmoothingGroups,
    ];

    pub fn index(self) -> i32 {
        Self::ALL.iter().position(|mode| *mode == self).unwrap() as i32
    }

    pub fn from_index(index: i32) -> Option<Self> {
        usize::try_from(index)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Textured => "textured",
            Self::Flat => "flat",
            Self::Wireframe => "wireframe",
            Self::LightmapDensity => "lightmap_density",
            Self::SmoothingGroups => "smoothing_groups",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "textured" => Ok(Self::Textured),
            "flat" => Ok(Self::Flat),
            "wireframe" => Ok(Self::Wireframe),
            "lightmap_density" => Ok(Self::LightmapDensity),
            "smoothing_groups" => Ok(Self::SmoothingGroups),
            _ => Err("Surface view must be textured, flat, wireframe, lightmap_density or smoothing_groups".into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipGuide {
    pub normal: glam::Vec3,
    pub distance: f32,
    pub bounds: [glam::Vec3; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaGuide {
    pub corners: [glam::Vec2; 2],
    pub camera: Camera,
    pub aspect: f32,
    pub contained: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintGuide {
    pub center: glam::Vec2,
    pub radius: f32,
    pub size: (u32, u32),
    pub camera: Camera,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushGuide {
    pub center: glam::Vec3,
    pub axis: glam::Vec3,
    pub radius: f32,
}

/// View filters and resource admission options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewOptions {
    pub instance_contents: bool,
    pub lighting_preview: bool,
    pub lighting_channel: crate::LightingChannel,
    pub lighting_sky_ambient: bool,
    pub lighting_quality: crate::lighting::Quality,
    pub lighting_exposure_ev: f32,
    pub material_animation_time: f32,
    pub fx_entity_index: u16,
    pub fx_updates: u8,
    pub fx_jitter: i8,
    pub fx_shape: crate::models::FxShape,
    pub particle_preview: crate::particle_preview::Scope,
    pub particle_time: f32,
    pub normal_maps: bool,
    pub surface_shading: bool,
    pub surface: SurfaceView,
    pub scene_display: crate::SceneDisplay,
    pub smoothing_group: u32,
    pub tool_textures: bool,
    pub sky_preview: bool,
    pub sky3d_preview: bool,
    pub sky_fog_initial_radial_context: map_core::fog::InitialRadialContext,
    pub sky_channel: crate::sky::Channel,
    pub sky_exposure_ev: f32,
    pub rope_preview: bool,
    pub selection_outlines: bool,
    pub selection_tint: bool,
    pub entity_images: bool,
    pub additive_sprite_guides: bool,
    pub entity_model_guides: bool,
    pub authored_models: bool,
    pub sprite_resources: bool,
    pub entity_helpers: bool,
    pub selection_bounds: bool,
    pub fog: Option<crate::fog::ViewFog>,
    pub leak_path: bool,
    pub grid_visible: bool,
    pub grid_size: f32,
    pub grid_elevation: f32,
    pub workplane: Option<map_core::workplane::Grid>,
    pub block_preview: Option<[glam::Vec3; 2]>,
    pub clip_preview: Option<ClipGuide>,
    pub transform_handles: Option<crate::handles::Guide>,
    pub handle_pixel_ratio: f32,
    pub area_preview: Option<AreaGuide>,
    pub paint_preview: Option<PaintGuide>,
    pub brush_preview: Option<BrushGuide>,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            instance_contents: false,
            surface: SurfaceView::Textured,
            scene_display: crate::SceneDisplay::Legacy,
            normal_maps: false,
            surface_shading: false,
            lighting_preview: false,
            lighting_channel: crate::LightingChannel::Ldr,
            lighting_sky_ambient: false,
            lighting_quality: crate::lighting::Quality::Detail,
            lighting_exposure_ev: 0.0,
            material_animation_time: 0.0,
            fx_entity_index: 0,
            fx_updates: 0,
            fx_jitter: 0,
            fx_shape: Default::default(),
            particle_preview: Default::default(),
            particle_time: 0.0,
            smoothing_group: 1,
            tool_textures: true,
            sky_preview: false,
            sky3d_preview: false,
            sky_fog_initial_radial_context: Default::default(),
            sky_channel: crate::sky::Channel::Ldr,
            sky_exposure_ev: 0.0,
            rope_preview: false,
            selection_outlines: true,
            selection_tint: true,
            entity_images: true,
            additive_sprite_guides: false,
            entity_model_guides: true,
            authored_models: true,
            sprite_resources: true,
            entity_helpers: true,
            selection_bounds: false,
            fog: None,
            leak_path: true,
            grid_visible: true,
            grid_size: 16.0,
            grid_elevation: 0.0,
            workplane: None,
            block_preview: None,
            clip_preview: None,
            transform_handles: None,
            handle_pixel_ratio: 1.0,
            area_preview: None,
            paint_preview: None,
            brush_preview: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneKey {
    pub serial: u64,
    pub reference_images_serial: u64,
    pub instance_contents_serial: u64,
    pub rope_preview_serial: u64,
    pub model_animation: (u64, u64),
    fx_shape: (u8, u32, u8),
    pub particle_preview_serial: u64,
    pub particle_model_time: Option<u32>,
    selection_tint: bool,
    sky_channel: Option<crate::sky::Channel>,
    pub instance_sky: crate::sky::Preview,
    entity_images: bool,
    entity_model_guides: bool,
    authored_models: bool,
    sprite_resources: bool,
    entity_helpers: bool,
    selection_bounds: bool,
    rope_selection_bounds: bool,
    textured: bool,
    normal_maps: bool,
    normal_maps_textured: bool,
    lighting_preview: bool,
    lighting_channel: crate::LightingChannel,
    lighting_sky_ambient: bool,
    lighting_textured: bool,
    lighting_quality: crate::lighting::Quality,
    preview_tool_textures: bool,
    additive_sprite_guides: bool,
    instance_contents: bool,
    particles: (crate::particle_preview::Scope, bool),
}

impl ViewOptions {
    pub fn fx_sample(
        &self,
        id: u32,
        camera: &Camera,
        origin: glam::Vec3,
    ) -> source_formats::render_color::FxSample {
        source_formats::render_color::FxSample {
            seconds: self.material_animation_time,
            entity_index: if self.fx_entity_index == 0 {
                id
            } else {
                u32::from(self.fx_entity_index)
            },
            updates: self.fx_updates,
            jitter: self.fx_jitter,
            view_depth: (origin - camera.position).dot(camera.forward()),
        }
    }

    pub fn model_blend(
        &self,
        id: u32,
        appearance: source_formats::render_color::ModelAppearance,
        camera: &Camera,
        origin: glam::Vec3,
    ) -> u8 {
        if self.surface == SurfaceView::Textured {
            appearance.blend(self.fx_sample(id, camera, origin))
        } else {
            u8::MAX
        }
    }

    pub fn particle_surfaces(&self) -> bool {
        self.surface == SurfaceView::Textured
    }

    fn particle_view_error(&self, camera: &Camera) -> Option<String> {
        if camera.projection != crate::Projection::Perspective {
            Some("Particle preview needs a Perspective camera".into())
        } else if self.fog.is_some_and(|fog| fog.water_settings().is_some()) {
            Some("Particle preview is unavailable with underwater fog".into())
        } else if crate::fog::far_z(self.fog, camera)
            .is_some_and(|far| far <= crate::scene::water::NATIVE_NEAR)
        {
            Some(format!(
                "Particle preview needs an authored fog far-Z above the native near plane of {} units",
                crate::scene::water::NATIVE_NEAR
            ))
        } else {
            None
        }
    }

    pub fn particle_preview_issue(&self, camera: &Camera) -> Option<crate::scene::SceneIssue> {
        if self.particle_preview == crate::particle_preview::Scope::Off || !self.particle_surfaces()
        {
            return None;
        }
        self.particle_view_error(camera)
            .map(|message| crate::scene::SceneIssue::Particle {
                entity: None,
                message,
            })
    }

    fn surface_uniforms(&self) -> [u32; 4] {
        [
            match self.surface {
                SurfaceView::Textured => 0,
                SurfaceView::Flat => 3,
                SurfaceView::Wireframe => 4,
                SurfaceView::LightmapDensity => 1,
                SurfaceView::SmoothingGroups => 2,
            },
            self.smoothing_group.clamp(1, 32) - 1,
            u32::from(self.normal_maps && self.surface == SurfaceView::Textured),
            u32::from(self.surface_shading && self.surface == SurfaceView::Textured),
        ]
    }

    pub fn sky_for_camera(&self, camera: &Camera) -> crate::sky::Preview {
        let supported = self.surface == SurfaceView::Textured
            && camera.projection == crate::Projection::Perspective;
        crate::sky::Preview {
            background: self.sky_preview && supported,
            miniature: self.sky3d_preview && supported,
        }
    }

    pub fn scene_key(self, serial: u64) -> SceneKey {
        SceneKey {
            serial,
            reference_images_serial: 0,
            instance_contents_serial: 0,
            rope_preview_serial: 0,
            model_animation: (0, 0),
            fx_shape: if self.surface == SurfaceView::Textured {
                self.fx_shape.key()
            } else {
                Default::default()
            },
            particle_preview_serial: 0,
            particle_model_time: None,
            particles: if self.particle_preview != crate::particle_preview::Scope::Off {
                (self.particle_preview, self.particle_surfaces())
            } else {
                Default::default()
            },
            selection_tint: self.selection_tint,
            sky_channel: self.sky_preview.then_some(self.sky_channel),
            instance_sky: Default::default(),
            entity_images: self.entity_images,
            entity_model_guides: self.entity_model_guides,
            authored_models: self.authored_models,
            sprite_resources: self.sprite_resources,
            entity_helpers: self.entity_helpers,
            selection_bounds: self.selection_bounds,
            rope_selection_bounds: self.selection_bounds && self.rope_preview,
            textured: self.surface == SurfaceView::Textured,
            normal_maps: self.normal_maps,
            normal_maps_textured: self.normal_maps && self.surface == SurfaceView::Textured,
            lighting_preview: self.lighting_preview,
            lighting_channel: self.lighting_channel,
            lighting_sky_ambient: self.lighting_sky_ambient,
            lighting_textured: self.lighting_preview && self.surface == SurfaceView::Textured,
            lighting_quality: self.lighting_quality,
            preview_tool_textures: (self.surface == SurfaceView::Textured
                || self.instance_contents)
                && self.tool_textures,
            additive_sprite_guides: self.additive_sprite_guides,
            instance_contents: self.instance_contents,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct DrawBatch {
    baked_surface: bool,
    reference: bool,
    batch: Batch,
    center: glam::Vec3,
    tool: bool,
    helper: bool,
    sky: bool,
    sky3d_eligible: bool,
    opacity: u8,
}

fn surface_shading_material(info: &MaterialInfo, editor: bool) -> bool {
    !editor && !info.tool && !info.sky && !info.reference
}

fn translucent_order<'a>(
    batches: &'a [DrawBatch],
    camera: &Camera,
) -> std::borrow::Cow<'a, [DrawBatch]> {
    if !batches.iter().any(|draw| draw.batch.model_translucent) {
        return std::borrow::Cow::Borrowed(batches);
    }
    let mut ordered = batches.to_vec();
    sort_back_to_front(&mut ordered, camera, |draw| draw.center);
    std::borrow::Cow::Owned(ordered)
}

fn sort_back_to_front<T>(draws: &mut [T], camera: &Camera, center: impl Fn(&T) -> glam::Vec3) {
    let position = camera.position;
    let forward = camera.forward();
    let depth = |draw: &T| (center(draw) - position).dot(forward);
    draws.sort_by(|a, b| depth(b).total_cmp(&depth(a)));
}

enum DrawOpacity {
    Detail(
        crate::compiled_details::DistanceFade,
        crate::compiled_details::FadePlacement,
    ),
    Model(crate::scene::ModelBlend),
}

struct ModulatedDraw {
    draw: DrawBatch,
    opacity: DrawOpacity,
    translucent: bool,
}

struct SurfaceBatches<'a> {
    opaque_modulated: Vec<DrawBatch>,
    translucent: std::borrow::Cow<'a, [DrawBatch]>,
}

fn surface_batches<'a>(
    scene: &'a GpuScene,
    camera: &Camera,
    options: &ViewOptions,
) -> Result<SurfaceBatches<'a>, String> {
    if scene.modulated.is_empty() {
        return Ok(SurfaceBatches {
            opaque_modulated: Vec::new(),
            translucent: translucent_order(&scene.translucent, camera),
        });
    }
    let textured = options.surface == SurfaceView::Textured;
    let allocation_error = "Frame draw allocation failed";
    let mut opaque_modulated = Vec::new();
    let mut translucent = Vec::new();
    translucent
        .try_reserve_exact(scene.translucent.len())
        .map_err(|_| allocation_error)?;
    translucent.extend_from_slice(&scene.translucent);
    let forward = camera.forward();
    for item in &scene.modulated {
        let mut draw = item.draw;
        match item.opacity {
            DrawOpacity::Detail(fade, placement)
                if textured && camera.projection == crate::Projection::Perspective =>
            {
                draw.opacity = fade.opacity(placement, camera.position, forward);
                draw.center = placement.origin;
            }
            DrawOpacity::Model(blend) => {
                draw.opacity =
                    options.model_blend(blend.entity, blend.appearance, camera, blend.origin);
            }
            _ => {}
        }
        if draw.opacity == 0 {
            continue;
        }
        let batches = if item.translucent || draw.opacity != u8::MAX {
            &mut translucent
        } else {
            &mut opaque_modulated
        };
        batches.try_reserve(1).map_err(|_| allocation_error)?;
        batches.push(draw);
    }
    sort_back_to_front(&mut translucent, camera, |draw| draw.center);
    Ok(SurfaceBatches {
        opaque_modulated,
        translucent: std::borrow::Cow::Owned(translucent),
    })
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct IconVertex {
    center: [f32; 3],
    offset: [f32; 2],
    uv: [f32; 2],
    factor: f32,
    color: [u8; 4],
}
type ImageBindings = std::sync::Arc<[wgpu::BindGroup]>;

struct IconDraw {
    center: glam::Vec3,
    aspect: f32,
    first_vertex: u32,
    bindings: ImageBindings,
    sprite: Option<crate::icons::SpriteAppearance>,
    views: [bool; 4],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImagePass {
    Legacy,
    HdrScene,
    HdrOverlays,
}

/// Geometry uploaded by a [`Renderer`]; draw it with the same renderer.
pub struct GpuScene {
    indirect: Option<lighting::Indirect>,
    water: Option<(crate::scene::water::Pool, Result<WaterSurface, String>)>,
    globals_binding: wgpu::BindGroup,
    modulated: Vec<ModulatedDraw>,
    compiled_detail_hdr: Option<std::sync::Arc<crate::compiled_details::HdrRadiance>>,
    compiled_detail_hdr_ordinals: Vec<u32>,
    _detail_radiance_reservation: Option<detail_radiance::Reservation>,
    detail_hdr_gpu_error: Option<String>,
    detail_hdr_required: bool,
    radiance_bounds: crate::scene_display::SourceRadianceBounds,
    baked_faces: Option<std::sync::Arc<baked_faces::Resources>>,
    baked_face_materials: Vec<Option<std::sync::Arc<baked_faces::MaterialResources>>>,
    _baked_geometry_reservation: Option<std::sync::Arc<baked_faces::Reservation>>,
    detail_billboards: Vec<crate::compiled_details::Billboard>,
    detail_billboard_lines: Option<wgpu::Buffer>,
    detail_model_wires: Option<crate::compiled_details::ModelWires>,
    sky3d: Option<std::sync::Arc<miniature::Miniature>>,
    sky3d_error: Option<String>,
    reference_lines: Option<(wgpu::Buffer, u32)>,
    reference_selection_ranges: Vec<std::ops::Range<u32>>,
    lighting: crate::lighting::Preview,
    icons: Option<wgpu::Buffer>,
    icon_draws: Vec<IconDraw>,
    particles: Vec<particles::Emitter>,
    particle_lighting_work_remaining: usize,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    skybox: Option<wgpu::BindGroup>,
    sky_fog_background_error: Option<String>,
    sky_channel: crate::sky::Channel,
    opaque: Vec<DrawBatch>,
    projected_overlays: Vec<DrawBatch>,
    translucent: Vec<DrawBatch>,
    lines: Option<(wgpu::Buffer, u32)>,
    guide_line_ranges: Vec<std::ops::Range<u32>>,
    leak_lines: Option<(wgpu::Buffer, u32)>,
    wire_lines: Option<(wgpu::Buffer, u32)>,
    tool_wire_lines: Option<(wgpu::Buffer, u32)>,
    rope_wire_lines: Option<(wgpu::Buffer, u32)>,
    rope_lines: Option<(wgpu::Buffer, u32)>,
}

struct WaterSurface {
    top: Batch,
    receivers: Vec<Batch>,
    mirror: Option<crate::scene::water::Mirror>,
    surface: water::Surface,
    fog_color: [f32; 3],
    fog_inverse_range: f32,
}

struct WaterFrame<'a> {
    pool: crate::scene::water::Pool,
    surface: &'a WaterSurface,
    mirror_camera: Option<Camera>,
}

impl GpuScene {
    fn water_for_view(
        &self,
        camera: &Camera,
        view: &ViewOptions,
        size: (u32, u32),
        display: crate::ResolvedSceneDisplay,
    ) -> Result<Option<WaterFrame<'_>>, crate::scene::SceneIssue> {
        use crate::scene::water::{CLIP_BIAS, NATIVE_FAR, NATIVE_NEAR};

        let Some((pool, water)) = &self.water else {
            return Ok(None);
        };
        if view.surface != SurfaceView::Textured {
            return Ok(None);
        }
        let reason = if camera.projection != crate::Projection::Perspective || display.active {
            Some("Water refraction requires a Legacy Perspective Textured view")
        } else if view.tool_textures {
            Some("Turn off Tool textures to preview water refraction")
        } else if view.lighting_preview
            || view.sky_for_camera(camera).miniature
            || view.rope_preview
            || crate::fog::for_color(view.fog, camera, view.surface).is_some()
            || crate::fog::far_z(view.fog, camera).is_some()
        {
            Some(
                "Water refraction requires fixed shading without world fog, rope or 3D sky previews",
            )
        } else {
            let near_half_height = (camera.fov_y_degrees.to_radians() * 0.5).tan() * NATIVE_NEAR;
            let near_half_width = near_half_height * (size.0 as f32 / size.1.max(1) as f32);
            let near_bottom = camera.position.z + camera.forward().z * NATIVE_NEAR
                - camera.up().z.abs() * near_half_height
                - camera.right().z.abs() * near_half_width;
            let low = pool.mins.as_dvec3();
            let high = pool.maxs.as_dvec3() + glam::DVec3::Z * f64::from(CLIP_BIAS);
            let forward = camera.forward().as_dvec3();
            let center = (low + high) * 0.5;
            let half = (high - low) * 0.5;
            let farthest_depth =
                (center - camera.position.as_dvec3()).dot(forward) + half.dot(forward.abs());
            if near_bottom <= pool.maxs.z + NATIVE_NEAR {
                Some("Water refraction requires the camera and near plane above the pool")
            } else if farthest_depth > f64::from(NATIVE_FAR) {
                Some("Water refraction requires the whole pool within the native far plane")
            } else {
                None
            }
        };
        if let Some(reason) = reason {
            return Err(pool.issue(reason));
        }
        let surface = water.as_ref().map_err(|error| pool.issue(error.clone()))?;
        let aspect = size.0 as f32 / size.1.max(1) as f32;
        let mirror_camera = surface
            .mirror
            .as_ref()
            .map(|mirror| mirror.camera(*pool, camera, aspect))
            .transpose()
            .map_err(|error| pool.issue(error))?;
        Ok(Some(WaterFrame {
            pool: *pool,
            surface,
            mirror_camera,
        }))
    }

    pub fn water_preview_issue(
        &self,
        camera: &Camera,
        view: &ViewOptions,
        size: (u32, u32),
        display: crate::ResolvedSceneDisplay,
    ) -> Option<crate::scene::SceneIssue> {
        self.water_for_view(camera, view, size, display).err()
    }
}

fn surface_pipeline_descriptor<'a>(
    label: &'a str,
    layout: &'a wgpu::PipelineLayout,
    shader: &'a wgpu::ShaderModule,
    entry_point: &'a str,
    cull_mode: Option<wgpu::Face>,
    depth_write: bool,
    targets: &'a [Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipelineDescriptor<'a> {
    const ATTRIBUTES: [wgpu::VertexAttribute; 11] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Unorm8x4,
        4 => Float32x3,
        5 => Uint32,
        6 => Float32,
        7 => Uint32,
        8 => Float32x4,
        9 => Uint32,
        10 => Float32x3,
    ];
    const VERTEX_BUFFERS: [Option<wgpu::VertexBufferLayout<'static>>; 1] =
        [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        })];
    wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &VERTEX_BUFFERS,
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            // VMF faces wind clockwise when seen from outside.
            front_face: wgpu::FrontFace::Cw,
            cull_mode,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry_point),
            compilation_options: Default::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    }
}

struct SurfacePipeline {
    color: wgpu::RenderPipeline,
    with_sky_depth: wgpu::RenderPipeline,
}

impl SurfacePipeline {
    fn new(device: &wgpu::Device, descriptor: &wgpu::RenderPipelineDescriptor<'_>) -> Self {
        let color = device.create_render_pipeline(descriptor);
        let mut fragment = descriptor.fragment.clone().unwrap();
        let targets = [
            fragment.targets[0].clone(),
            fragment.targets[0]
                .clone()
                .map(|target| wgpu::ColorTargetState {
                    format: particle_card::SKY_DEPTH_FORMAT,
                    ..target
                }),
        ];
        fragment.targets = &targets;
        let with_sky_depth = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            fragment: Some(fragment),
            ..descriptor.clone()
        });
        Self {
            color,
            with_sky_depth,
        }
    }

    fn select(&self, has_sky_depth: bool) -> &wgpu::RenderPipeline {
        if has_sky_depth {
            &self.with_sky_depth
        } else {
            &self.color
        }
    }
}

struct ScenePipelines {
    sky3d_pipeline: SurfacePipeline,
    sky3d_surface_pipeline: wgpu::RenderPipeline,
    sky3d_translucent_pipeline: wgpu::RenderPipeline,
    sky3d_error_pipeline: SurfacePipeline,
    opaque_pipeline: SurfacePipeline,
    translucent_pipeline: SurfacePipeline,
    baked_surface_pipeline: SurfacePipeline,
    baked_translucent_surface_pipeline: SurfacePipeline,
    unlit_surface_pipeline: SurfacePipeline,
    vertex_surface_pipeline: SurfacePipeline,
    vertex_translucent_surface_pipeline: SurfacePipeline,
    sky_pipeline: SurfacePipeline,
    translucent_particle_pipeline: wgpu::RenderPipeline,
    additive_particle_pipeline: wgpu::RenderPipeline,
    translucent_sprite_pipeline: wgpu::RenderPipeline,
    additive_sprite_pipeline: wgpu::RenderPipeline,
    glow_sprite_pipeline: wgpu::RenderPipeline,
}

pub struct Renderer {
    map_shader: wgpu::ShaderModule,
    indirect_pipeline: Option<wgpu::ComputePipeline>,
    baked_faces: baked_faces::State,
    color_correction: color_correction::State,
    color_correction_preview: Option<crate::color_correction::Preview>,
    last_color_correction_error: Option<String>,
    last_sky3d_error: Option<String>,
    last_particle_preview_issues: Vec<crate::scene::SceneIssue>,
    sky3d: miniature::State,
    globals: wgpu::Buffer,
    globals_layout: wgpu::BindGroupLayout,
    inert_detail_radiance: wgpu::Buffer,
    detail_radiance_allocated: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    legacy_pipelines: ScenePipelines,
    hdr_pipelines: Result<ScenePipelines, String>,
    material_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    icon_sampler: wgpu::Sampler,
    refract_normal_sampler: wgpu::Sampler,
    icon_pipeline: wgpu::RenderPipeline,
    icon_bindings: std::collections::HashMap<u64, ImageBindings>,
    glow_visibility: Option<wgpu::ComputePipeline>,
    reference_image_bindings: std::collections::HashMap<String, wgpu::BindGroup>,
    line_pipeline: wgpu::RenderPipeline,
    sky_depth_line_pipeline: wgpu::RenderPipeline,
    depth_grid_pipeline: wgpu::RenderPipeline,
    sky_layout: wgpu::BindGroupLayout,
    sky_sampler: wgpu::Sampler,
    sky_binding: Option<(u64, wgpu::BindGroup)>,
    /// Bind groups by [`MaterialId`], uploaded on first use.
    materials: Vec<Option<MaterialBinding>>,
    particle_bindings: std::collections::HashMap<(u64, usize), wgpu::BindGroup>,
    particle_vertices: Option<wgpu::Buffer>,
    particle_card_pipeline: Option<particle_card::Pipeline>,
    hdr_particle_card_pipeline: Option<particle_card::Pipeline>,
    particle_card_vertices: Option<wgpu::Buffer>,
    particle_refract: particle_refract::State,
    material_generation: Option<u64>,
    white: wgpu::Texture,
    black_cube: wgpu::TextureView,
    missing: wgpu::Texture,
    targets: scene_display::Targets,
    water: water::State,
    overlay: wgpu::Buffer,
}

struct MaterialBinding {
    ordinary: wgpu::BindGroup,
    animated: Option<(crate::materials::animation::Playback, Vec<wgpu::BindGroup>)>,
}

impl MaterialBinding {
    fn frame(&self, view: &ViewOptions) -> &wgpu::BindGroup {
        if view.surface == SurfaceView::Textured
            && let Some((playback, bindings)) = &self.animated
        {
            return &bindings[playback.binding_index(view.material_animation_time)];
        }
        &self.ordinary
    }
}

struct MaterialTextures {
    base: wgpu::Texture,
    frame: Option<wgpu::Texture>,
}

impl From<wgpu::Texture> for MaterialTextures {
    fn from(base: wgpu::Texture) -> Self {
        Self { base, frame: None }
    }
}

fn scene_shader(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    let source = format!(
        "{}\n{}\n{source}",
        include_str!("globals.wgsl"),
        include_str!("fog.wgsl")
    );
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

impl Renderer {
    pub fn set_color_correction(&mut self, preview: Option<crate::color_correction::Preview>) {
        self.color_correction_preview = preview;
    }

    pub fn last_color_correction_error(&self) -> Option<&str> {
        self.last_color_correction_error.as_deref()
    }
    pub fn last_sky3d_error(&self) -> Option<&str> {
        self.last_sky3d_error.as_deref()
    }

    pub fn last_particle_preview_issues(&self) -> &[crate::scene::SceneIssue] {
        &self.last_particle_preview_issues
    }

    /// Material IDs are local to a library; clear bindings when replacing it.
    pub fn clear_materials(&mut self) {
        self.material_generation = None;
        self.materials.clear();
        self.sky_binding = None;
        self.icon_bindings.clear();
        self.reference_image_bindings.clear();
    }

    pub fn new(ctx: &GpuContext) -> Self {
        let device = &ctx.device;
        let shader = scene_shader(
            device,
            "map shader",
            concat!(
                include_str!("surface_material.wgsl"),
                include_str!("shader.wgsl")
            ),
        );

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                storage_entry(1, wgpu::ShaderStages::FRAGMENT),
                storage_entry(2, wgpu::ShaderStages::VERTEX_FRAGMENT),
                storage_entry(3, wgpu::ShaderStages::VERTEX_FRAGMENT),
            ],
        });
        let inert_detail_radiance = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("unused detail radiance"),
            contents: &[0; 16],
            usage: wgpu::BufferUsages::STORAGE,
        });
        let baked_faces = baked_faces::State::new(device);

        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                uniform_entry(3, wgpu::ShaderStages::FRAGMENT),
                texture_entry(4),
                texture_entry(5),
                environment::cube_entry(),
                environment::sampler_entry(),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("material"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });

        let icon_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FGD icon image edges"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let refract_normal_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Particle refraction normal map"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let sky_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("2D sky"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
                texture_entry(4),
                texture_entry(5),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                uniform_entry(7, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let sky_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("2D sky edges"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let sky_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("2D sky"),
            bind_group_layouts: &[Some(&globals_layout), Some(&sky_layout)],
            immediate_size: 0,
        });
        let sky_shader = scene_shader(device, "sky shader", include_str!("sky.wgsl"));
        let sky3d = miniature::State::new(device, &globals_layout);
        let sky3d_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("3D sky composite"),
            bind_group_layouts: &[Some(&globals_layout), Some(&sky3d.layout)],
            immediate_size: 0,
        });
        let sky3d_shader = scene_shader(device, "3D sky shader", include_str!("sky3d.wgsl"));
        let sky3d_surface_shader = scene_shader(
            device,
            "3D sky surface shader",
            concat!(
                include_str!("surface_material.wgsl"),
                include_str!("sky3d_surface.wgsl")
            ),
        );
        let sky3d_error_shader = scene_shader(
            device,
            "3D sky error shader",
            include_str!("sky3d_error.wgsl"),
        );
        let sky3d_error_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("3D sky unavailable"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("map"),
            bind_group_layouts: &[Some(&globals_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let pipeline = |label,
                        blend,
                        depth_write,
                        layout: &wgpu::PipelineLayout,
                        shader: &wgpu::ShaderModule,
                        format| {
            let targets = [Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })];
            let descriptor = surface_pipeline_descriptor(
                label,
                layout,
                shader,
                "fs_main",
                Some(wgpu::Face::Back),
                depth_write,
                &targets,
            );
            SurfacePipeline::new(device, &descriptor)
        };
        let icon_shader = scene_shader(device, "icon shader", include_str!("icons.wgsl"));
        let icon_pipeline = |label,
                             blend,
                             cull_mode,
                             entry_point,
                             constants: &[(&str, f64)],
                             format,
                             glow: bool| {
            let buffers = [
                Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<IconVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3, 1 => Float32x2, 2 => Float32x2,
                        3 => Float32, 4 => Unorm8x4
                    ],
                }),
                Some(glow::LAYOUT),
            ];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &icon_shader,
                    entry_point: Some(if glow { "vs_glow" } else { "vs_main" }),
                    compilation_options: Default::default(),
                    buffers: &buffers[..if glow { 2 } else { 1 }],
                },
                primitive: wgpu::PrimitiveState {
                    front_face: wgpu::FrontFace::Cw,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(if glow {
                        wgpu::CompareFunction::Always
                    } else {
                        wgpu::CompareFunction::GreaterEqual
                    }),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &icon_shader,
                    entry_point: Some(entry_point),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants,
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let particle_fog_constants = [
            ("source_near", f64::from(crate::scene::water::NATIVE_NEAR)),
            ("source_far", f64::from(crate::scene::water::NATIVE_FAR)),
        ];
        let scene_pipelines = |format| {
            let miniature_pipeline = |label, blend, depth_write| {
                let targets = [Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })];
                device.create_render_pipeline(&surface_pipeline_descriptor(
                    label,
                    &layout,
                    &sky3d_surface_shader,
                    "fs_main",
                    Some(wgpu::Face::Back),
                    depth_write,
                    &targets,
                ))
            };
            let opaque_pipeline = pipeline("opaque", None, true, &layout, &shader, format);
            let sky3d_surface_pipeline = miniature_pipeline("3D sky surfaces", None, true);
            let sky3d_translucent_pipeline = miniature_pipeline(
                "translucent 3D sky surfaces",
                Some(wgpu::BlendState::ALPHA_BLENDING),
                false,
            );
            let sky_pipeline = pipeline(
                "2D sky",
                None,
                true,
                &sky_pipeline_layout,
                &sky_shader,
                format,
            );
            let sky3d_pipeline = pipeline(
                "3D sky composite",
                Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                true,
                &sky3d_layout,
                &sky3d_shader,
                format,
            );
            let sky3d_error_pipeline = pipeline(
                "3D sky unavailable",
                None,
                true,
                &sky3d_error_layout,
                &sky3d_error_shader,
                format,
            );
            let translucent_pipeline = pipeline(
                "translucent",
                Some(wgpu::BlendState::ALPHA_BLENDING),
                false,
                &layout,
                &shader,
                format,
            );
            let baked_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("baked surfaces"),
                bind_group_layouts: &[
                    Some(&globals_layout),
                    Some(&baked_faces.material_layout),
                    Some(&baked_faces.layout),
                ],
                immediate_size: 0,
            });
            let baked_pipeline = |label,
                                  entry_point,
                                  layout: &wgpu::PipelineLayout,
                                  cull_mode,
                                  translucent: bool,
                                  format| {
                let targets = [Some(wgpu::ColorTargetState {
                    format,
                    blend: translucent.then_some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })];
                let descriptor = surface_pipeline_descriptor(
                    label,
                    layout,
                    &shader,
                    entry_point,
                    cull_mode,
                    !translucent,
                    &targets,
                );
                SurfacePipeline::new(device, &descriptor)
            };
            let baked_surface_pipeline = baked_pipeline(
                "baked surfaces",
                "fs_baked",
                &baked_layout,
                Some(wgpu::Face::Back),
                false,
                format,
            );
            let baked_translucent_surface_pipeline = baked_pipeline(
                "translucent baked surfaces",
                "fs_baked",
                &baked_layout,
                Some(wgpu::Face::Back),
                true,
                format,
            );
            let unlit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("compiled unlit surfaces"),
                bind_group_layouts: &[
                    Some(&globals_layout),
                    Some(&baked_faces.material_layout),
                    Some(&baked_faces.settings_layout),
                ],
                immediate_size: 0,
            });
            let unlit_surface_pipeline = baked_pipeline(
                "compiled unlit surfaces",
                "fs_baked_unlit",
                &unlit_layout,
                Some(wgpu::Face::Back),
                false,
                format,
            );
            let vertex_pipeline = |label, translucent| {
                baked_pipeline(
                    label,
                    "fs_baked_vertex",
                    &unlit_layout,
                    None,
                    translucent,
                    format,
                )
            };
            let vertex_surface_pipeline = vertex_pipeline("compiled prop vertex surfaces", false);
            let vertex_translucent_surface_pipeline =
                vertex_pipeline("translucent compiled prop vertex surfaces", true);

            let translucent_particle_pipeline = icon_pipeline(
                "Oriented translucent particles",
                wgpu::BlendState::ALPHA_BLENDING,
                Some(wgpu::Face::Back),
                "fs_translucent_particle",
                &particle_fog_constants,
                format,
                false,
            );
            let additive_particle_pipeline = icon_pipeline(
                "Oriented additive particles",
                ADDITIVE_BLEND,
                None,
                "fs_additive_particle",
                &particle_fog_constants,
                format,
                false,
            );
            let translucent_sprite_pipeline = icon_pipeline(
                "Authored translucent Sprite guides",
                wgpu::BlendState::ALPHA_BLENDING,
                None,
                "fs_sprite",
                &[],
                format,
                false,
            );
            let additive_sprite_pipeline = icon_pipeline(
                "Authored additive Sprite guides",
                ADDITIVE_BLEND,
                None,
                "fs_sprite",
                &[],
                format,
                false,
            );

            let glow_sprite_pipeline = icon_pipeline(
                "Sprite glow",
                ADDITIVE_BLEND,
                None,
                "fs_sprite",
                &[],
                format,
                true,
            );

            ScenePipelines {
                sky3d_pipeline,
                sky3d_surface_pipeline,
                sky3d_translucent_pipeline,
                sky3d_error_pipeline,
                opaque_pipeline,
                translucent_pipeline,
                baked_surface_pipeline,
                baked_translucent_surface_pipeline,
                unlit_surface_pipeline,
                vertex_surface_pipeline,
                vertex_translucent_surface_pipeline,
                sky_pipeline,
                translucent_particle_pipeline,
                additive_particle_pipeline,
                translucent_sprite_pipeline,
                additive_sprite_pipeline,
                glow_sprite_pipeline,
            }
        };
        let legacy_pipelines = scene_pipelines(COLOR_FORMAT);
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let hdr_pipelines = scene_pipelines(scene_display::HDR_FORMAT);
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        let hdr_pipelines = match validation.or(internal).or(allocation) {
            Some(error) => Err(format!("HDR scene pipeline preparation failed: {error}")),
            None => Ok(hdr_pipelines),
        };

        let icon_pipeline = icon_pipeline(
            "FGD editor icons",
            wgpu::BlendState::ALPHA_BLENDING,
            None,
            "fs_main",
            &[],
            COLOR_FORMAT,
            false,
        );

        let line_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lines"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let mut line_descriptor = wgpu::RenderPipelineDescriptor {
            label: Some("lines"),
            layout: Some(&line_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_line"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<LineVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            // Selection outlines stay visible through other geometry.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_line"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        };
        let SurfacePipeline {
            color: line_pipeline,
            with_sky_depth: sky_depth_line_pipeline,
        } = SurfacePipeline::new(device, &line_descriptor);
        line_descriptor.label = Some("Depth-tested perspective grid");
        line_descriptor
            .depth_stencil
            .as_mut()
            .unwrap()
            .depth_compare = Some(wgpu::CompareFunction::GreaterEqual);
        let depth_grid_pipeline = device.create_render_pipeline(&line_descriptor);

        Self {
            map_shader: shader,
            indirect_pipeline: None,
            baked_faces,
            color_correction: color_correction::State::default(),
            color_correction_preview: None,
            last_color_correction_error: None,
            last_sky3d_error: None,
            last_particle_preview_issues: Vec::new(),
            sky3d,
            globals,
            globals_layout,
            inert_detail_radiance,
            detail_radiance_allocated: std::sync::Arc::default(),
            legacy_pipelines,
            hdr_pipelines,
            material_layout,
            sampler,
            icon_sampler,
            refract_normal_sampler,
            icon_pipeline,
            icon_bindings: std::collections::HashMap::new(),
            glow_visibility: None,
            reference_image_bindings: std::collections::HashMap::new(),
            line_pipeline,
            sky_depth_line_pipeline,
            depth_grid_pipeline,
            sky_layout,
            sky_sampler,
            sky_binding: None,
            materials: Vec::new(),
            particle_bindings: Default::default(),
            particle_vertices: None,
            particle_card_pipeline: None,
            hdr_particle_card_pipeline: None,
            particle_card_vertices: None,
            particle_refract: Default::default(),
            material_generation: None,
            white: solid_texture(ctx, [255, 255, 255, 255]),
            black_cube: environment::empty(ctx),
            missing: checkerboard_texture(ctx),
            targets: scene_display::Targets::default(),
            water: water::State::default(),
            overlay: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("spatial overlays"),
                size: 65_536,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        }
    }

    pub fn upload_replacing(
        &mut self,
        ctx: &GpuContext,
        previous: Option<GpuScene>,
        mesh: &SceneMesh,
        library: &MaterialLibrary,
    ) -> Result<GpuScene, String> {
        let reuse = previous
            .as_ref()
            .and_then(|scene| scene.sky3d.as_ref())
            .zip(mesh.sky3d.as_ref())
            .is_some_and(|(gpu, scene)| gpu.matches_scene(scene));
        if !reuse {
            drop(previous);
            return self.upload(ctx, mesh, library);
        }
        self.upload(ctx, mesh, library)
    }

    pub fn upload(
        &mut self,
        ctx: &GpuContext,
        mesh: &SceneMesh,
        library: &MaterialLibrary,
    ) -> Result<GpuScene, String> {
        let transport = mesh
            .transport
            .as_ref()
            .filter(|source| !source.samples.is_empty());
        if mesh.lighting.report.active
            && mesh.lighting.report.quality == crate::lighting::Quality::Detail
            && !mesh.lighting.lights.is_empty()
            && mesh.transport.is_none()
        {
            return Err("Prepare Detail lighting before uploading this scene".into());
        }
        if let Some(source) = transport {
            lighting::Indirect::validate(ctx, source)?;
        }
        self.baked_faces.validate(ctx, mesh)?;
        let baked_geometry_reservation = self.baked_faces.reserve_geometry(ctx, mesh)?;
        let baked_faces = mesh
            .baked_faces
            .as_ref()
            .map(|source| self.baked_faces.upload(ctx, source))
            .transpose()?;
        let baked_face_materials = mesh
            .baked_face_materials
            .iter()
            .map(|source| {
                source
                    .as_ref()
                    .map(|source| {
                        let channel = mesh
                            .baked_faces
                            .as_ref()
                            .ok_or("Missing baked lighting channel")?
                            .channel;
                        self.baked_faces.upload_material(
                            ctx,
                            source,
                            channel,
                            &self.black_cube,
                            &self.sky_sampler,
                        )
                    })
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        let detail_preparation = self.prepare_detail_hdr(ctx, mesh);
        let (detail_radiance, detail_radiance_reservation, mut detail_hdr_gpu_error) =
            match detail_preparation {
                Ok((buffer, reservation)) => (buffer, Some(reservation), None),
                Err(error) => (None, None, Some(error)),
            };
        let mut compiled_detail_hdr_ordinals = Vec::new();
        match compiled_detail_hdr_ordinals
            .try_reserve_exact(mesh.compiled_detail_hdr_ordinals.len())
        {
            Ok(()) => {
                compiled_detail_hdr_ordinals.extend_from_slice(&mesh.compiled_detail_hdr_ordinals)
            }
            Err(error) => {
                detail_hdr_gpu_error = Some(format!(
                    "Detail HDR draw metadata allocation failed: {error}"
                ))
            }
        }
        let radiance_bounds = crate::scene_display::SourceRadianceBounds::from_scene(mesh, library);
        let allocation = ctx.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = ctx.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let indirect = transport.map(|source| self.upload_transport(ctx, source));
        let globals_binding = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Scene globals and lighting"),
            layout: &self.globals_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: detail_radiance
                        .as_ref()
                        .unwrap_or(&self.inert_detail_radiance)
                        .as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: indirect
                        .as_ref()
                        .map_or(&self.inert_detail_radiance, |data| &data.nodes)
                        .as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: indirect
                        .as_ref()
                        .map_or(&self.inert_detail_radiance, |data| &data.irradiance)
                        .as_entire_binding(),
                },
            ],
        });
        if self.material_generation != Some(library.upload_generation()) {
            self.clear_materials();
            self.material_generation = Some(library.upload_generation());
        }
        let device = &ctx.device;
        let buffer = |label, contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        // Zero-sized buffers can't be bound, so empty maps get a dummy one.
        fn non_empty(bytes: &[u8]) -> &[u8] {
            if bytes.is_empty() { &[0; 16] } else { bytes }
        }
        let vertices = buffer(
            "map vertices",
            non_empty(bytemuck::cast_slice(&mesh.vertices)),
            wgpu::BufferUsages::VERTEX,
        );
        let indices = buffer(
            "map indices",
            non_empty(bytemuck::cast_slice(&mesh.indices)),
            wgpu::BufferUsages::INDEX,
        );
        let lines = (!mesh.lines.is_empty()).then(|| {
            let lines = buffer(
                "selection lines",
                bytemuck::cast_slice(&mesh.lines),
                wgpu::BufferUsages::VERTEX,
            );
            (lines, mesh.lines.len() as u32)
        });
        let leak_lines = (!mesh.leak_lines.is_empty()).then(|| {
            let lines = buffer(
                "leak path",
                bytemuck::cast_slice(&mesh.leak_lines),
                wgpu::BufferUsages::VERTEX,
            );
            (lines, mesh.leak_lines.len() as u32)
        });

        let (mut opaque, mut projected_overlays, mut translucent) =
            (Vec::new(), Vec::new(), Vec::new());
        let mut modulated = Vec::new();
        if let Some(fade) = &mesh.compiled_detail_fade
            && fade
                .first_batch
                .checked_add(fade.placements.len())
                .is_none_or(|end| end > mesh.batches.len())
        {
            return Err("Compiled detail fade placements exceed the draw range".into());
        }
        let detail_count = mesh
            .compiled_detail_fade
            .as_ref()
            .map_or(0, |fade| fade.placements.len());
        modulated
            .try_reserve_exact(detail_count + mesh.model_blends.len())
            .map_err(|_| "Modulated GPU draw allocation failed")?;
        let wire_buffer = |label, lines: &[LineVertex], usage| {
            (!lines.is_empty()).then(|| {
                (
                    buffer(label, bytemuck::cast_slice(lines), usage),
                    lines.len() as u32,
                )
            })
        };
        let detail_model_wires = crate::compiled_details::ModelWires::prepare(mesh)?;
        let vertex_usage = wgpu::BufferUsages::VERTEX;
        let wire_usage = if detail_model_wires.is_some() {
            vertex_usage | wgpu::BufferUsages::COPY_DST
        } else {
            vertex_usage
        };
        let reference_lines = wire_buffer(
            "instance reference edges",
            &mesh.reference_lines,
            vertex_usage,
        );
        let wire_lines = wire_buffer("brush wireframes", &mesh.wire_lines, wire_usage);
        let tool_wire_lines =
            wire_buffer("tool brush wireframes", &mesh.tool_wire_lines, vertex_usage);
        let rope_wire_lines = wire_buffer("rope wireframes", &mesh.rope_wire_lines, vertex_usage);
        let rope_lines = wire_buffer("rope selection", &mesh.rope_lines, vertex_usage);
        for (batch_index, &batch) in mesh.batches.iter().enumerate() {
            let baked_surface = mesh.baked_face_batches.contains(&batch_index);
            let projected = mesh.projected_overlay_batches.contains(&batch_index);
            if !baked_surface {
                self.ensure_material(ctx, library, batch.material, projected)?;
            }
            let info = (!baked_surface).then(|| library.get(batch.material));
            let range =
                batch.first_index as usize..batch.first_index as usize + batch.index_count as usize;
            let (mins, maxs) = mesh.indices[range]
                .iter()
                .map(|&index| {
                    crate::compiled_details::draw_sort_position(&mesh.vertices[index as usize])
                })
                .fold((glam::Vec3::MAX, glam::Vec3::MIN), |(mins, maxs), point| {
                    (mins.min(point), maxs.max(point))
                });
            let draw = DrawBatch {
                baked_surface,
                reference: info.is_some_and(|info| info.reference),
                batch,
                center: (mins + maxs) * 0.5,
                tool: info.is_some_and(|info| info.tool),
                sky: info.is_some_and(|info| info.sky),
                sky3d_eligible: info.is_some_and(|info| info.sky3d_eligible),
                helper: !baked_surface && batch.material == MaterialLibrary::EDITOR,
                opacity: u8::MAX,
            };
            let translucent_material =
                info.is_some_and(|info| info.translucent) || batch.model_translucent;
            let opacity = mesh
                .compiled_detail_fade
                .as_ref()
                .and_then(|fade| {
                    let index = batch_index.checked_sub(fade.first_batch)?;
                    Some(DrawOpacity::Detail(fade.fade, *fade.placements.get(index)?))
                })
                .or_else(|| {
                    mesh.model_blends
                        .get(&batch_index)
                        .copied()
                        .map(DrawOpacity::Model)
                });
            if projected {
                projected_overlays.push(draw);
            } else if let Some(opacity) = opacity {
                modulated.push(ModulatedDraw {
                    draw,
                    opacity,
                    translucent: translucent_material,
                });
            } else if translucent_material {
                translucent.push(draw);
            } else {
                opaque.push(draw);
            }
        }
        let sky = mesh.skybox.as_ref().filter(|sky| sky.ready());
        if self.sky_binding.as_ref().map(|(id, _)| *id) != sky.map(|sky| sky.payload_id) {
            self.sky_binding = None;
        }
        let skybox = match (sky, &self.sky_binding) {
            (_, Some((_, binding))) => Some(binding.clone()),
            (Some(sky), None) => Some(self.sky_bind_group(ctx, sky).ok_or_else(|| {
                format!(
                    "Could not upload the {} sky {}",
                    sky.channel.name(),
                    sky.name
                )
            })?),
            (None, None) => None,
        };
        let mut icon_vertices = Vec::new();
        let mut icon_draws = Vec::new();
        for instance in mesh.icons.iter().take(crate::icons::MAX_INSTANCES) {
            let material = instance.asset.material.as_ref().ok_or_else(|| {
                format!("Image {} lost its material", instance.asset.report.material)
            })?;
            let id = instance.asset.id;
            if !self.icon_bindings.contains_key(&id) {
                if self.icon_bindings.len() >= crate::icons::MAX_ASSETS {
                    self.icon_bindings.clear();
                }
                let bindings = (0..instance.asset.report.frames)
                    .map(|index| {
                        let base = upload_base_frame(ctx, material, index)?;
                        self.material_bind_group_with_base(
                            ctx,
                            material,
                            false,
                            &self.icon_sampler,
                            base.into(),
                            None,
                        )
                    })
                    .collect::<Result<ImageBindings, String>>()?;
                self.icon_bindings.insert(id, bindings);
            }
            let half = instance.world_size.map(|size| size * 0.5);
            let factor = instance
                .sprite
                .filter(|sprite| !matches!(sprite.blend, crate::icons::Blend::Glow { .. }))
                .and_then(|sprite| sprite.hdr_color_scale)
                .unwrap_or(1.0);
            let color = instance
                .sprite
                .map_or([255; 4], crate::icons::SpriteAppearance::modulation);
            let first_vertex = icon_vertices.len() as u32;
            for (offset, uv) in [
                ([-half[0], half[1]], [0.0, 0.0]),
                ([-half[0], -half[1]], [0.0, 1.0]),
                ([half[0], -half[1]], [1.0, 1.0]),
                ([-half[0], half[1]], [0.0, 0.0]),
                ([half[0], -half[1]], [1.0, 1.0]),
                ([half[0], half[1]], [1.0, 0.0]),
            ] {
                icon_vertices.push(IconVertex {
                    center: instance.center,
                    offset,
                    uv,
                    factor,
                    color,
                });
            }
            icon_draws.push(IconDraw {
                center: instance.center.into(),
                aspect: instance.asset.report.width as f32 / instance.asset.report.height as f32,
                first_vertex,
                bindings: self.icon_bindings[&id].clone(),
                sprite: instance.sprite,
                views: [true; 4],
            });
        }
        self.reference_image_bindings.retain(|identity, _| {
            mesh.reference_images
                .iter()
                .any(|plane| plane.asset.sha256 == *identity)
        });
        for plane in &mesh.reference_images {
            let identity = &plane.asset.sha256;
            if !self.reference_image_bindings.contains_key(identity) {
                let image = &plane.asset.image;
                let texture = texture_2d(
                    ctx,
                    "Reference image",
                    (image.width, image.height),
                    1,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                );
                write_mip(
                    ctx,
                    &texture,
                    0,
                    &image.pixels,
                    image.width * 4,
                    image.height,
                    (image.width, image.height),
                );
                let material = MaterialInfo::untextured("Reference image");
                let binding = self.material_bind_group_with_base(
                    ctx,
                    &material,
                    true,
                    &self.icon_sampler,
                    texture.into(),
                    None,
                )?;
                self.reference_image_bindings
                    .insert(identity.clone(), binding);
            }
            let first_vertex = icon_vertices.len() as u32;
            for (corner, mut uv) in [
                (0, [0.0, 0.0]),
                (1, [0.0, 1.0]),
                (2, [1.0, 1.0]),
                (0, [0.0, 0.0]),
                (2, [1.0, 1.0]),
                (3, [1.0, 0.0]),
            ] {
                for (coordinate, flip) in uv.iter_mut().zip(plane.flip) {
                    if flip {
                        *coordinate = 1.0 - *coordinate;
                    }
                }
                icon_vertices.push(IconVertex {
                    center: plane.corners[corner],
                    offset: [0.0; 2],
                    uv,
                    factor: plane.opacity,
                    color: [255; 4],
                });
            }
            icon_draws.push(IconDraw {
                center: plane.center.into(),
                aspect: plane.asset.image.width as f32 / plane.asset.image.height as f32,
                first_vertex,
                bindings: [self.reference_image_bindings[identity].clone()].into(),
                sprite: None,
                views: plane.views,
            });
        }
        self.particle_bindings
            .retain(|(id, _), _| mesh.particles.iter().any(|emitter| emitter.asset.id == *id));
        let mut particles = Vec::with_capacity(mesh.particles.len());
        for emitter in &mesh.particles {
            let bindings = emitter
                .asset
                .appearances()
                .iter()
                .enumerate()
                .map(|(index, appearance)| {
                    self.particle_binding(ctx, (emitter.asset.id, index), appearance)
                })
                .collect::<Result<Vec<_>, _>>()?;
            particles.push(particles::Emitter {
                source: emitter.clone(),
                bindings,
            });
        }
        let icons = (!icon_vertices.is_empty()).then(|| {
            ctx.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("FGD icon instances"),
                    contents: bytemuck::cast_slice(&icon_vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        let (sky3d, sky3d_error) = match mesh.sky3d.as_ref() {
            Some(scene) => match self.upload_sky3d(ctx, scene) {
                Ok(scene) => (Some(scene), None),
                Err(error) => (None, Some(error)),
            },
            None => (None, None),
        };
        let detail_billboard_lines = (!mesh.detail_billboards.is_empty()).then(|| {
            ctx.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("compiled detail billboard edges"),
                size: (mesh.detail_billboards.len() * 8 * size_of::<LineVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let water = mesh.water.as_ref().map(|captures| {
            (
                captures.pool,
                self.prepare_water(ctx, mesh, library, captures),
            )
        });
        let scene = GpuScene {
            indirect,
            water,
            globals_binding,
            modulated,
            compiled_detail_hdr: mesh.compiled_detail_hdr.clone(),
            compiled_detail_hdr_ordinals,
            _detail_radiance_reservation: detail_radiance_reservation,
            detail_hdr_gpu_error,
            detail_hdr_required: !mesh.compiled_detail_hdr_ordinals.is_empty(),
            radiance_bounds,
            baked_faces,
            baked_face_materials,
            _baked_geometry_reservation: baked_geometry_reservation,
            detail_billboards: mesh.detail_billboards.clone(),
            detail_billboard_lines,
            detail_model_wires,
            sky3d,
            sky3d_error,
            reference_lines,
            reference_selection_ranges: mesh.reference_selection_ranges.clone(),
            lighting: mesh.lighting.clone(),
            icons,
            icon_draws,
            particles,
            particle_lighting_work_remaining: mesh.particle_lighting_work_remaining,
            skybox,
            sky_fog_background_error: mesh
                .skybox
                .as_ref()
                .and_then(|sky| sky.fog_compatibility().err()),
            sky_channel: mesh
                .skybox
                .as_ref()
                .map_or(crate::sky::Channel::Ldr, |sky| sky.channel),
            vertices,
            indices,
            opaque,
            projected_overlays,
            translucent,
            lines,
            guide_line_ranges: mesh.guide_line_ranges(),
            leak_lines,
            wire_lines,
            tool_wire_lines,
            rope_wire_lines,
            rope_lines,
        };
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!("Scene GPU preparation failed: {error}"));
        }
        self.sky_binding = sky
            .zip(scene.skybox.clone())
            .map(|(sky, binding)| (sky.payload_id, binding));
        Ok(scene)
    }

    fn prepare_water(
        &mut self,
        ctx: &GpuContext,
        mesh: &SceneMesh,
        library: &MaterialLibrary,
        captures: &crate::scene::water::Captures,
    ) -> Result<WaterSurface, String> {
        let pool = captures.pool;
        let mut tops = mesh
            .batches
            .iter()
            .copied()
            .filter(|batch| batch.material == pool.material);
        let top = tops
            .next()
            .filter(|batch| batch.index_count == 6 && !batch.rope && !batch.model_translucent)
            .ok_or("Water refraction requires the original pool top geometry")?;
        if tops.next().is_some()
            || mesh.baked_faces.is_some()
            || !mesh.detail_parts.is_empty()
            || !mesh.detail_billboards.is_empty()
            || !mesh.detail_model_wire_ranges.is_empty()
        {
            return Err(
                "Water refraction requires one authored pool top without baked surfaces or compiled details".into(),
            );
        }
        let asset = library
            .get(pool.material)
            .water
            .ready()
            .ok_or("Water refraction material was not retained")?;
        let surface = self
            .water
            .prepare_surface(ctx, &self.globals_layout, asset)?;
        Ok(WaterSurface {
            top,
            receivers: captures.refraction.clone(),
            mirror: captures.reflection.clone(),
            surface,
            fog_color: asset.fog_color,
            fog_inverse_range: asset.fog_inverse_range,
        })
    }

    fn prepare_detail_hdr(
        &self,
        ctx: &GpuContext,
        mesh: &SceneMesh,
    ) -> Result<(Option<wgpu::Buffer>, detail_radiance::Reservation), String> {
        let table_bytes = mesh
            .compiled_detail_hdr
            .as_ref()
            .map(|table| table.gpu_bytes())
            .transpose()?
            .unwrap_or(0);
        let limits = ctx.device.limits();
        if table_bytes as u64 > limits.max_buffer_size
            || table_bytes as u64 > limits.max_storage_buffer_binding_size
            || limits.max_storage_buffers_per_shader_stage < 5
            || limits.max_bindings_per_bind_group < 4
        {
            return Err("Detail HDR table or shared bindings exceed GPU device limits".into());
        }
        scene_display::drain(ctx)?;
        let reservation = detail_radiance::Reservation::new(
            &self.detail_radiance_allocated,
            table_bytes,
            mesh.compiled_detail_hdr_ordinals.len(),
        )?;
        let allocation = ctx.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = ctx.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let buffer = mesh
            .compiled_detail_hdr
            .as_ref()
            .filter(|table| !table.entries().is_empty())
            .map(|table| {
                ctx.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("raw detail HDR radiance"),
                        contents: bytemuck::cast_slice(table.entries()),
                        usage: wgpu::BufferUsages::STORAGE,
                    })
            });
        let completion = scene_display::drain(ctx);
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!("Detail HDR GPU preparation failed: {error}"));
        }
        completion?;
        Ok((buffer, reservation))
    }

    fn sky_bind_group(
        &self,
        ctx: &GpuContext,
        skybox: &crate::sky::Skybox,
    ) -> Option<wgpu::BindGroup> {
        let mut hdr_textures = std::collections::HashMap::new();
        let textures = skybox
            .faces
            .iter()
            .map(|face| {
                if skybox.channel == crate::sky::Channel::Ldr {
                    return upload_vtf(ctx, face.texture.as_ref()?);
                }
                let path = face.texture_path.as_ref()?;
                if let Some(texture) = hdr_textures.get(path) {
                    return Some(wgpu::Texture::clone(texture));
                }
                let texture = upload_hdr_vtf(ctx, face.image()?)?;
                hdr_textures.insert(path.clone(), texture.clone());
                Some(texture)
            })
            .collect::<Option<Vec<_>>>()?;
        let views = textures
            .iter()
            .map(|texture| texture.create_view(&Default::default()))
            .collect::<Vec<_>>();
        let mut entries = views
            .iter()
            .enumerate()
            .map(|(binding, view)| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: wgpu::BindingResource::TextureView(view),
            })
            .collect::<Vec<_>>();
        entries.push(wgpu::BindGroupEntry {
            binding: 6,
            resource: wgpu::BindingResource::Sampler(&self.sky_sampler),
        });
        let transforms = skybox.faces.each_ref().map(|face| face.transform);
        let params = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("sky texture transforms"),
                contents: bytemuck::cast_slice(&transforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        entries.push(wgpu::BindGroupEntry {
            binding: 7,
            resource: params.as_entire_binding(),
        });
        Some(ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(&skybox.name),
            layout: &self.sky_layout,
            entries: &entries,
        }))
    }

    fn ensure_material(
        &mut self,
        ctx: &GpuContext,
        library: &MaterialLibrary,
        id: MaterialId,
        projected: bool,
    ) -> Result<(), String> {
        if self.materials.len() <= id {
            self.materials.resize_with(id + 1, || None);
        }
        if self.materials[id].is_none() {
            let info = library.get(id);
            let editor = id == MaterialLibrary::EDITOR;
            let binding = if projected {
                let base = info
                    .base
                    .as_ref()
                    .and_then(|image| upload_vtf(ctx, image))
                    .ok_or_else(|| {
                        format!("Overlay material {} could not be uploaded", info.name)
                    })?;
                let ordinary = self.material_bind_group_with_base(
                    ctx,
                    info,
                    false,
                    &self.sampler,
                    base.into(),
                    None,
                )?;
                MaterialBinding {
                    ordinary,
                    animated: None,
                }
            } else if let Some(playback) = info.animation.ready() {
                self.animated_material(ctx, info, playback)?
            } else {
                let ordinary =
                    self.material_bind_group_with_sampler(ctx, info, editor, &self.sampler)?;
                MaterialBinding {
                    ordinary,
                    animated: None,
                }
            };
            self.materials[id] = Some(binding);
        }
        Ok(())
    }

    fn animated_material(
        &self,
        ctx: &GpuContext,
        info: &MaterialInfo,
        playback: crate::materials::animation::Playback,
    ) -> Result<MaterialBinding, String> {
        let base = upload_base_frame(ctx, info, 0)?;
        let ordinary = self.material_bind_group_with_base(
            ctx,
            info,
            false,
            &self.sampler,
            base.clone().into(),
            None,
        )?;
        let mut bindings = Vec::with_capacity(playback.frames().len());
        for index in playback.frames() {
            if index == 0 {
                bindings.push(ordinary.clone());
                continue;
            }
            let frame = upload_base_frame(ctx, info, index)?;
            bindings.push(self.material_bind_group_with_base(
                ctx,
                info,
                false,
                &self.sampler,
                MaterialTextures {
                    base: base.clone(),
                    frame: Some(frame),
                },
                None,
            )?);
        }
        Ok(MaterialBinding {
            ordinary,
            animated: Some((playback, bindings)),
        })
    }

    fn material_bind_group_with_sampler(
        &self,
        ctx: &GpuContext,
        info: &MaterialInfo,
        editor: bool,
        sampler: &wgpu::Sampler,
    ) -> Result<wgpu::BindGroup, String> {
        let (white, missing) = (&self.white, &self.missing);
        let untextured = info.base.is_none() && !info.missing;
        let base = match &info.base {
            Some(vtf) => upload_vtf(ctx, vtf).unwrap_or_else(|| missing.clone()),
            None if untextured => white.clone(),
            None => missing.clone(),
        };
        self.material_bind_group_with_base(ctx, info, editor, sampler, base.into(), None)
    }

    fn particle_binding(
        &mut self,
        ctx: &GpuContext,
        key: (u64, usize),
        appearance: &crate::particle_preview::Appearance,
    ) -> Result<wgpu::BindGroup, String> {
        if let Some(binding) = self.particle_bindings.get(&key) {
            return Ok(binding.clone());
        }
        let material = &appearance.material;
        let texture = material
            .base
            .as_ref()
            .and_then(|texture| upload_vtf_color_space(ctx, texture, !appearance.refractive))
            .ok_or_else(|| format!("Could not upload particle material {}", material.name))?;
        let sampler = if appearance.refractive {
            &self.refract_normal_sampler
        } else if appearance.clamp_edges {
            &self.icon_sampler
        } else {
            &self.sampler
        };
        let binding = self.material_bind_group_with_base(
            ctx,
            material,
            false,
            sampler,
            texture.into(),
            None,
        )?;
        self.particle_bindings.insert(key, binding.clone());
        Ok(binding)
    }

    fn material_bind_group_with_base(
        &self,
        ctx: &GpuContext,
        info: &MaterialInfo,
        editor: bool,
        sampler: &wgpu::Sampler,
        textures: MaterialTextures,
        alpha_reference: Option<f32>,
    ) -> Result<wgpu::BindGroup, String> {
        let MaterialTextures { base, frame } = textures;
        let white = &self.white;
        let untextured = info.base.is_none() && !info.missing;
        let detail = info.detail.ready();
        let secondary = if let Some(frame) = frame {
            frame
        } else if let Some(detail) = detail {
            upload_vtf_color_space(ctx, &detail.texture, false)
                .ok_or_else(|| format!("Detail layer for {} could not be uploaded", info.name))?
        } else if let Some(blend) = &info.blend {
            upload_vtf(ctx, blend)
                .ok_or_else(|| format!("Blend layer for {} could not be uploaded", info.name))?
        } else {
            base.clone()
        };
        let flag = |on: bool| if on { 1.0f32 } else { 0.0 };
        let normal_asset = info.normal.as_ref().filter(|asset| asset.image.is_some());
        let second_normal = normal_asset.and_then(|asset| asset.secondary_image.as_ref());
        let normal_layers = flag(normal_asset.is_some()) + flag(second_normal.is_some());
        let ssbump = flag(normal_asset.is_some_and(|asset| {
            asset.report.encoding == Some(crate::normal_maps::Encoding::SsBump)
        }));
        let transform = normal_asset.map_or(crate::materials::uv::IDENTITY_AXIS, |asset| {
            asset.report.transform
        });
        let emission = info.emission.as_ref().map_or([0.0; 4], |emission| {
            let [r, g, b] = emission.tint;
            let mode = if emission.base_alpha {
                2.0 + flag(info.emission_model_only)
            } else {
                1.0
            };
            [r, g, b, mode]
        });
        let base_uv_transform = crate::materials::uv::gpu_rows(
            info.base_transform
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map_or(crate::materials::uv::IDENTITY, |transform| transform.rows),
        );
        let phong = info
            .model_phong
            .filter(|_| normal_asset.is_some())
            .map_or([[0.0; 4]; 2], |phong| phong.uniform());
        let (detail_tint, detail_factor, detail_scale) =
            detail.map_or(([1.0; 3], 0.0, 1.0), |asset| {
                let parameters = &asset.parameters;
                (parameters.tint, parameters.factor, parameters.scale)
            });
        let environment = info.environment.ready();
        let cube_view = if let Some(asset) = environment {
            environment::upload(ctx, &asset.texture)
                .map_err(|error| format!("{}: {error}", info.name))?
        } else {
            self.black_cube.clone()
        };
        let params = [
            [
                flag(info.alpha_test),
                flag(info.blend.is_some()),
                flag(info.translucent),
                flag(untextured),
            ],
            [
                alpha_reference.unwrap_or(0.5),
                flag(editor || info.sky || info.reference),
                normal_layers,
                flag(surface_shading_material(info, editor)),
            ],
            transform,
            emission,
            base_uv_transform[0],
            base_uv_transform[1],
            phong[0],
            phong[1],
            [
                detail_tint[0],
                detail_tint[1],
                detail_tint[2],
                detail_factor,
            ],
            [detail_scale, ssbump, 0.0, 0.0],
            environment.map_or([0.0; 4], |asset| asset.uniform()),
        ];
        let params = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(&info.name),
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let base_view = base.create_view(&Default::default());
        let secondary_view = secondary.create_view(&Default::default());
        let normal_textures = [
            normal_asset.and_then(|asset| asset.image.as_ref()),
            second_normal,
        ]
        .map(|image| image.map(|image| upload_normal(ctx, image)));
        let [normal_view, second_normal_view] = normal_textures.each_ref().map(|texture| {
            texture
                .as_ref()
                .unwrap_or(white)
                .create_view(&Default::default())
        });
        Ok(ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(&info.name),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&base_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&secondary_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&second_normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&cube_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.sky_sampler),
                },
            ],
        }))
    }

    /// Draws the scene into `target`, which must be `COLOR_FORMAT`.
    pub fn render(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) -> Result<(), String> {
        let display = options.scene_display.resolve(camera, options.surface)?;
        self.render_resolved(ctx, scene, camera, options, target, size, display)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_resolved(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        target: &wgpu::TextureView,
        size: (u32, u32),
        display: crate::ResolvedSceneDisplay,
    ) -> Result<(), String> {
        if options.scene_display.resolve(camera, options.surface)? != display {
            return Err("Scene display context does not match the prepared view".into());
        }
        let mut correction = std::mem::take(&mut self.color_correction);
        self.last_color_correction_error = None;
        self.last_particle_preview_issues.clear();
        let result = if let Some(preview) = &self.color_correction_preview {
            match correction.prepare(ctx, preview, size) {
                Ok(()) => self
                    .render_scene(
                        ctx,
                        scene,
                        camera,
                        options,
                        correction.target(),
                        size,
                        display,
                    )
                    .and_then(|()| match correction.draw(ctx, target) {
                        Ok(()) => Ok(()),
                        Err(error) if display.active => Err(error),
                        Err(error) => {
                            self.last_color_correction_error = Some(error);
                            self.render_scene(ctx, scene, camera, options, target, size, display)
                        }
                    }),
                Err(error) if display.active => Err(error),
                Err(error) => {
                    self.last_color_correction_error = Some(error);
                    self.render_scene(ctx, scene, camera, options, target, size, display)
                }
            }
        } else {
            match correction.disable(ctx) {
                Err(error) if display.active => Err(error),
                result => {
                    self.last_color_correction_error = result.err();
                    self.render_scene(ctx, scene, camera, options, target, size, display)
                }
            }
        };
        self.color_correction = correction;
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scene(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        target: &wgpu::TextureView,
        size: (u32, u32),
        display: crate::ResolvedSceneDisplay,
    ) -> Result<(), String> {
        let hdr = display.active;
        if options.lighting_preview
            && options.surface == SurfaceView::Textured
            && scene.lighting.report.active
            && options.lighting_quality != scene.lighting.report.quality
        {
            return Err("Lighting quality changed. Rebuild the scene before drawing.".into());
        }
        if hdr {
            self.hdr_pipelines.as_ref().map_err(Clone::clone)?;
            self.targets.admit_frame(ctx, size)?;
            if scene.detail_hdr_required
                && let Some(error) = &scene.detail_hdr_gpu_error
            {
                return Err(error.clone());
            }
            if !scene.compiled_detail_hdr_ordinals.is_empty() {
                scene
                    .compiled_detail_hdr
                    .as_ref()
                    .ok_or("HDR frame requires the retained raw compiled-detail radiance table")?
                    .validate_drawn(&scene.compiled_detail_hdr_ordinals)?;
            }
            if options.sky_for_camera(camera).background
                && (scene.skybox.is_none() || scene.sky_channel != options.sky_channel)
            {
                return Err(
                    "HDR scene sky preview requires the requested ready sky content channel".into(),
                );
            }
        }
        let show_particles = options.particle_preview != crate::particle_preview::Scope::Off
            && options.particle_surfaces()
            && options.particle_view_error(camera).is_none();
        let allocation = ctx.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = ctx.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let particles::Prepared {
            draws: particle_draws,
            issues,
        } = if show_particles {
            particles::prepare(
                ctx,
                &scene.particles,
                camera,
                options.particle_time,
                scene.particle_lighting_work_remaining,
                &mut self.particle_vertices,
                &mut self.particle_card_vertices,
            )?
        } else {
            particles::Prepared::default()
        };
        self.last_particle_preview_issues = issues;
        if hdr {
            let additive_reserve = particle_draws
                .iter()
                .filter(|draw| {
                    matches!(
                        draw.pipeline,
                        particles::Pipeline::Unlit(crate::particle_preview::Blend::Additive)
                            | particles::Pipeline::SpriteCard(particle_card::CardBlend::Additive)
                    )
                })
                .map(|draw| f64::from((draw.vertices.end - draw.vertices.start) / 6))
                .sum();
            scene
                .radiance_bounds
                .validate_frame(options, camera, additive_reserve)?;
        }
        let has_cards = particle_draws
            .iter()
            .any(|draw| matches!(draw.pipeline, particles::Pipeline::SpriteCard(_)));
        let first_refract = particle_draws
            .iter()
            .position(|draw| draw.pipeline == particles::Pipeline::Refract);
        let hdr_target = hdr.then(|| self.targets.hdr(ctx, size)).transpose()?;
        let scene_target = hdr_target.as_ref().unwrap_or(target);
        if first_refract.is_some() {
            self.particle_refract.prepare(
                ctx,
                &self.globals_layout,
                &self.material_layout,
                scene_target.texture(),
                size,
            )?;
        }
        let aspect = size.0 as f32 / size.1.max(1) as f32;
        let light = glam::Vec3::new(0.35, 0.55, 0.75).normalize();
        let fog = crate::fog::for_color(options.fog, camera, options.surface);
        let (fog_color, fog_range) = fog
            .map(|fog| crate::fog::uniforms(fog, camera))
            .unwrap_or(([0.0; 4], [0.0; 4]));
        let far_z = crate::fog::far_z(options.fog, camera);
        // Keep clear depth distinct from geometry exactly on an authored far plane.
        let depth_min = if has_cards && far_z.is_some() {
            PARTICLE_FINITE_DEPTH_MIN
        } else {
            0.0
        };
        let mut lighting_lights = [crate::lighting::Light::default(); crate::lighting::MAX_LIGHTS];
        let lighting_active = options.lighting_preview
            && options.surface == SurfaceView::Textured
            && scene.lighting.report.active
            && scene.lighting.lights.len() <= crate::lighting::MAX_LIGHTS;
        if lighting_active {
            scene
                .lighting
                .write_lights(&mut lighting_lights, options.material_animation_time)?;
        }
        let globals = Globals {
            lighting_settings: [
                scene.lighting.lights.len() as f32,
                if options.lighting_quality == crate::lighting::Quality::Fast {
                    0.0
                } else {
                    1.0
                },
                if lighting_active { 1.0 } else { 0.0 },
                if hdr {
                    1.0 / 255.0
                } else {
                    2f32.powf(options.lighting_exposure_ev) / 255.0
                },
            ],
            lighting_lights,
            water_capture: [0.0; 4],
            water_mins: [0.0; 4],
            water_maxs: [0.0; 4],
            viewport: [size.0 as f32, size.1 as f32, depth_min, 0.0],
            scene_display: [if hdr { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
            view_proj: camera
                .view_projection_with_far(aspect, far_z)
                .to_cols_array_2d(),
            light_dir: light.extend(0.0).to_array(),
            eye: camera
                .position
                .extend(if camera.projection == crate::Projection::Perspective {
                    1.0
                } else {
                    0.0
                })
                .to_array(),
            fog_color,
            fog_range,
            forward: camera.forward().extend(0.0).to_array(),
            right: camera.right().extend(0.0).to_array(),
            up: camera.up().extend(0.0).to_array(),
            sky_params: [
                if options.sky_channel == crate::sky::Channel::Hdr {
                    1.0
                } else {
                    0.0
                },
                2f32.powf(options.sky_exposure_ev),
                0.0,
                0.0,
            ],
            surface_view: options.surface_uniforms(),
        };
        let glow = glow::Frame::prepare(scene, camera, options, &globals, hdr)?;
        let depth = self.targets.depth(ctx, size, has_cards || glow.is_some())?;
        ctx.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let (overlay, grid_count) = crate::grid::overlay_lines(camera, size, options);
        if !overlay.is_empty() {
            ctx.queue
                .write_buffer(&self.overlay, 0, bytemuck::cast_slice(&overlay));
        }

        if options.surface == SurfaceView::Wireframe
            && let Some(wires) = &scene.detail_model_wires
            && let Some((buffer, _)) = &scene.wire_lines
        {
            let lines = wires.project(camera.position)?;
            ctx.queue
                .write_buffer(buffer, wires.byte_offset(), bytemuck::cast_slice(&lines));
        }
        if options.surface == SurfaceView::Wireframe
            && let Some(buffer) = &scene.detail_billboard_lines
        {
            let mut lines = Vec::with_capacity(scene.detail_billboards.len() * 8);
            for billboard in &scene.detail_billboards {
                let quad = billboard.quad(camera.position);
                for (a, b) in [(0, 1), (1, 2), (2, 3), (3, 0)] {
                    lines.extend([a, b].map(|index| LineVertex {
                        position: quad[index].to_array(),
                        color: [90, 125, 150, 255],
                    }));
                }
            }
            ctx.queue
                .write_buffer(buffer, 0, bytemuck::cast_slice(&lines));
        }
        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("map") });
        let indirect_update = if lighting_active && let Some(indirect) = &scene.indirect {
            let pipeline = self
                .indirect_pipeline
                .as_ref()
                .ok_or("Missing indirect lighting pipeline")?;
            indirect.encode(&mut encoder, pipeline, &lighting_lights)?
        } else {
            None
        };
        let mut sky3d_error = scene.sky3d_render_error(camera, options);
        let sky = options.sky_for_camera(camera);
        let sky3d_target = if sky.miniature && sky3d_error.is_none() {
            match self.render_sky3d(
                ctx,
                scene,
                (camera, options.sky_fog_initial_radial_context),
                &globals,
                size,
                &mut encoder,
            ) {
                Ok(binding) => Some(binding),
                Err(error) => {
                    sky3d_error = Some(error);
                    None
                }
            }
        } else {
            None
        };
        let sky_depth = (has_cards
            && (sky3d_target.is_some()
                || (sky.background
                    && scene.skybox.is_some()
                    && scene.sky_channel == options.sky_channel)))
            .then(|| self.targets.sky_depth(ctx, size))
            .transpose()?;
        let card = if has_cards {
            let cache = if hdr {
                &mut self.hdr_particle_card_pipeline
            } else {
                &mut self.particle_card_pipeline
            };
            if cache.is_none() {
                *cache = Some(particle_card::Pipeline::new(
                    ctx,
                    &self.globals_layout,
                    &self.material_layout,
                    hdr,
                )?);
            }
            Some(
                cache
                    .as_mut()
                    .unwrap()
                    .prepare_depth(ctx, &depth, sky_depth.as_ref(), size)?,
            )
        } else {
            None
        };
        let water = scene
            .water_for_view(camera, options, size, display)
            .ok()
            .flatten();
        let water_draw = if let Some(frame) = water {
            self.capture_water(ctx, scene, camera, aspect, &globals, &frame, &mut encoder)?;
            Some((
                self.water
                    .draw(ctx, &frame.surface.surface, size, sky_depth.is_some())?,
                frame.surface.top,
            ))
        } else {
            None
        };
        let card_binding = if hdr {
            self.hdr_particle_card_pipeline.as_ref()
        } else {
            self.particle_card_pipeline.as_ref()
        }
        .zip(card.as_ref().map(particle_card::DepthFrame::binding));
        let pipelines = if hdr {
            self.hdr_pipelines.as_ref().unwrap()
        } else {
            &self.legacy_pipelines
        };
        let image_pass = if hdr {
            ImagePass::HdrScene
        } else {
            ImagePass::Legacy
        };
        let surface_batches = surface_batches(scene, camera, options)?;
        let deferred_start = if card_binding.is_some() {
            0
        } else {
            first_refract.unwrap_or(particle_draws.len())
        };
        let mut deferred = &particle_draws[deferred_start..];
        let set_viewport = |pass: &mut wgpu::RenderPass<'_>| {
            if depth_min > 0.0 {
                pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, depth_min, 1.0);
            }
        };
        {
            let attachments = [
                Some(wgpu::RenderPassColorAttachment {
                    view: scene_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(CLEAR_COLOR),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                sky_depth
                    .as_ref()
                    .map(|view| wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
            ];
            let has_sky_depth = sky_depth.is_some();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("map"),
                color_attachments: &attachments[..if has_sky_depth { 2 } else { 1 }],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: if hdr || !deferred.is_empty() || glow.is_some() {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            set_viewport(&mut pass);
            pass.set_bind_group(0, &scene.globals_binding, &[]);
            if grid_count > 0 && !hdr && first_refract.is_none() {
                pass.set_pipeline(if has_sky_depth {
                    &self.sky_depth_line_pipeline
                } else {
                    &self.line_pipeline
                });
                pass.set_vertex_buffer(0, self.overlay.slice(..));
                pass.draw(0..grid_count as u32, 0..1);
            }
            self.draw_surfaces(
                &mut pass,
                scene,
                &surface_batches,
                camera,
                options,
                pipelines,
                sky3d_target.as_ref(),
                sky3d_error.is_some(),
                hdr.then_some(false),
                water_draw.as_ref(),
                has_sky_depth,
            );
            self.draw_particles(
                &mut pass,
                &particle_draws[..deferred_start],
                pipelines,
                None,
            )?;
            if deferred.is_empty() && glow.is_none() {
                self.draw_images(&mut pass, scene, camera, options, pipelines, image_pass);
                if !hdr {
                    self.draw_overlays(&mut pass, scene, options, overlay.len(), grid_count);
                }
            }
        }
        if let Some(card) = &card {
            card.capture(&mut encoder, &scene.globals_binding);
        }
        let glow_buffer = glow
            .map(|frame| frame.count(&ctx.device, &mut encoder, &mut self.glow_visibility, &depth))
            .transpose()?;
        let target_texture = scene_target.texture();
        let refraction = first_refract
            .map(|_| self.particle_refract.frame(&ctx.device, target_texture))
            .transpose()?;
        let mut draw_images = glow_buffer.is_some();
        while !deferred.is_empty() || draw_images {
            draw_images = false;
            let refractor = if let Some((first, following)) = deferred.split_first()
                && first.pipeline == particles::Pipeline::Refract
            {
                let frame = refraction
                    .as_ref()
                    .ok_or("Particle color snapshot is unavailable")?;
                let vertices = self
                    .particle_vertices
                    .as_ref()
                    .ok_or("Particle vertices are unavailable")?;
                frame.capture(&mut encoder, target_texture);
                deferred = following;
                Some((frame, vertices, first))
            } else {
                None
            };
            let next = deferred
                .iter()
                .position(|draw| draw.pipeline == particles::Pipeline::Refract)
                .unwrap_or(deferred.len());
            let (ordinary, remaining) = deferred.split_at(next);
            deferred = remaining;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Particles and sprite guides"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: scene_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            set_viewport(&mut pass);
            pass.set_bind_group(0, &scene.globals_binding, &[]);
            if let Some((frame, vertices, draw)) = refractor {
                frame.draw(&mut pass, vertices, draw);
            }
            self.draw_particles(&mut pass, ordinary, pipelines, card_binding)?;
            if deferred.is_empty() {
                if !hdr && first_refract.is_some() && grid_count > 0 {
                    pass.set_pipeline(&self.depth_grid_pipeline);
                    pass.set_vertex_buffer(0, self.overlay.slice(..));
                    pass.draw(0..grid_count as u32, 0..1);
                }
                if let Some(glow) = &glow_buffer {
                    pass.set_vertex_buffer(1, glow.slice(..));
                }
                self.draw_images(&mut pass, scene, camera, options, pipelines, image_pass);
                if !hdr {
                    self.draw_overlays(&mut pass, scene, options, overlay.len(), grid_count);
                }
            }
        }
        if hdr && sky3d_error.is_none() {
            self.targets.present(
                ctx,
                &mut encoder,
                target,
                2_f32.powf(display.exposure_ev.unwrap_or(0.0)),
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("HDR display-space editor overlays"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            set_viewport(&mut pass);
            pass.set_bind_group(0, &scene.globals_binding, &[]);
            if grid_count > 0 {
                pass.set_pipeline(&self.line_pipeline);
                pass.set_vertex_buffer(0, self.overlay.slice(..));
                pass.draw(0..grid_count as u32, 0..1);
            }
            self.draw_surfaces(
                &mut pass,
                scene,
                &surface_batches,
                camera,
                options,
                &self.legacy_pipelines,
                None,
                false,
                Some(true),
                None,
                false,
            );
            self.draw_images(
                &mut pass,
                scene,
                camera,
                options,
                pipelines,
                ImagePass::HdrOverlays,
            );
            self.draw_overlays(&mut pass, scene, options, overlay.len(), grid_count);
        }
        let submission = ctx.queue.submit([encoder.finish()]);
        let completion = if hdr {
            ctx.device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(READBACK_TIMEOUT),
                })
                .map(|_| ())
                .map_err(|error| format!("HDR scene submission failed: {error}"))
        } else {
            Ok(())
        };
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        self.last_sky3d_error = sky3d_error;
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!("Scene GPU frame failed: {error}"));
        }
        completion?;
        if let Some(mut previous) = indirect_update {
            *previous = Some(lighting_lights);
        }
        if hdr && let Some(error) = &self.last_sky3d_error {
            return Err(error.clone());
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_water(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        aspect: f32,
        globals: &Globals,
        frame: &WaterFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), String> {
        use crate::scene::water::{CLIP_BIAS, NATIVE_FAR, NATIVE_NEAR};

        let pool = frame.pool;
        let water = frame.surface;
        let clip_maxs = pool.maxs + glam::Vec3::Z * CLIP_BIAS;
        let [r, g, b] = water.fog_color;
        let capture = Globals {
            view_proj: camera
                .view_projection_clips(aspect, NATIVE_NEAR, Some(NATIVE_FAR))
                .to_cols_array_2d(),
            fog_color: [r, g, b, 1.0],
            fog_range: [0.0; 4],
            water_capture: [
                clip_maxs.z,
                water.fog_inverse_range,
                NATIVE_NEAR,
                NATIVE_FAR,
            ],
            water_mins: pool.mins.extend(0.0).to_array(),
            water_maxs: clip_maxs.extend(0.0).to_array(),
            ..*globals
        };
        self.water_capture_pass(
            ctx,
            scene,
            encoder,
            water::CaptureKind::Refraction,
            &capture,
            &water.receivers,
        )?;
        if let Some(mirror) = &water.mirror {
            let camera = frame
                .mirror_camera
                .ok_or("Water reflection lost its mirrored view")?;
            let reflection = Globals {
                view_proj: camera
                    .view_projection_clips(aspect, NATIVE_NEAR, Some(NATIVE_FAR))
                    .to_cols_array_2d(),
                eye: camera.position.extend(1.0).to_array(),
                forward: camera.forward().extend(0.0).to_array(),
                right: camera.right().extend(0.0).to_array(),
                up: camera.up().extend(0.0).to_array(),
                fog_range: [0.0; 4],
                water_capture: [pool.maxs.z - CLIP_BIAS, -1.0, NATIVE_NEAR, NATIVE_FAR],
                ..*globals
            };
            self.water_capture_pass(
                ctx,
                scene,
                encoder,
                water::CaptureKind::Reflection,
                &reflection,
                &mirror.batches,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn water_capture_pass(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        encoder: &mut wgpu::CommandEncoder,
        kind: water::CaptureKind,
        capture: &Globals,
        batches: &[Batch],
    ) -> Result<(), String> {
        let (label, load) = match kind {
            water::CaptureKind::Refraction => {
                let [r, g, b, a] = capture.fog_color.map(f64::from);
                (
                    "Water refraction capture",
                    wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                )
            }
            water::CaptureKind::Reflection => ("Water reflection capture", wgpu::LoadOp::Load),
        };
        let target = self.water.capture(ctx, kind)?;
        let uniform = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::bytes_of(capture),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.globals_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.inert_detail_radiance.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.inert_detail_radiance.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.inert_detail_radiance.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: target.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.legacy_pipelines.opaque_pipeline.color);
        pass.set_bind_group(0, &bind, &[]);
        pass.set_vertex_buffer(0, scene.vertices.slice(..));
        pass.set_index_buffer(scene.indices.slice(..), wgpu::IndexFormat::Uint32);
        for batch in batches {
            let material = self
                .materials
                .get(batch.material)
                .and_then(Option::as_ref)
                .ok_or("Water capture lost a qualified brush material binding")?;
            pass.set_bind_group(1, &material.ordinary, &[]);
            pass.draw_indexed(
                batch.first_index..batch.first_index + batch.index_count,
                0,
                0..1,
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_surfaces<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        scene: &'pass GpuScene,
        surface_batches: &SurfaceBatches<'_>,
        camera: &Camera,
        options: &ViewOptions,
        pipelines: &'pass ScenePipelines,
        sky3d_target: Option<&'pass wgpu::BindGroup>,
        sky3d_error: bool,
        helper_only: Option<bool>,
        water_draw: Option<&(water::Draw<'_>, Batch)>,
        has_sky_depth: bool,
    ) {
        pass.set_vertex_buffer(0, scene.vertices.slice(..));
        pass.set_index_buffer(scene.indices.slice(..), wgpu::IndexFormat::Uint32);
        let sky = options.sky_for_camera(camera);
        let projected_overlays = if options.surface == SurfaceView::Textured {
            scene.projected_overlays.as_slice()
        } else {
            &[]
        };
        for (pipeline, batches) in [
            (&pipelines.opaque_pipeline, scene.opaque.as_slice()),
            (
                &pipelines.opaque_pipeline,
                surface_batches.opaque_modulated.as_slice(),
            ),
            (&pipelines.translucent_pipeline, projected_overlays),
            (
                &pipelines.translucent_pipeline,
                surface_batches.translucent.as_ref(),
            ),
        ] {
            for draw in batches {
                if helper_only.is_some_and(|helper| draw.helper != helper) {
                    continue;
                }
                if draw.reference && !options.instance_contents {
                    continue;
                }
                if draw.batch.rope && !options.rope_preview {
                    continue;
                }
                if options.surface == SurfaceView::Wireframe && !draw.helper {
                    continue;
                }
                let surface_sky = sky.for_surface(draw.sky, draw.sky3d_eligible);
                if !options.tool_textures && draw.tool && !surface_sky.active() {
                    continue;
                }
                if let Some((water, top)) = water_draw
                    && draw.batch == *top
                {
                    water.run(
                        pass,
                        &scene.globals_binding,
                        top.first_index..top.first_index + top.index_count,
                    );
                    continue;
                }
                if draw.baked_surface {
                    let lighting = scene
                        .baked_faces
                        .as_ref()
                        .expect("validated baked surface lighting");
                    let material = scene.baked_face_materials[draw.batch.material]
                        .as_ref()
                        .expect("validated baked surface material");
                    let pipeline = match material.lighting {
                        MaterialLighting::Unlit => &pipelines.unlit_surface_pipeline,
                        MaterialLighting::Lightmap { .. } if draw.batch.model_translucent => {
                            &pipelines.baked_translucent_surface_pipeline
                        }
                        MaterialLighting::Lightmap { .. } => &pipelines.baked_surface_pipeline,
                        MaterialLighting::Vertex if draw.batch.model_translucent => {
                            &pipelines.vertex_translucent_surface_pipeline
                        }
                        MaterialLighting::Vertex => &pipelines.vertex_surface_pipeline,
                    };
                    pass.set_pipeline(pipeline.select(has_sky_depth));
                    pass.set_bind_group(1, &material.binding, &[]);
                    let lighting = match material.lighting {
                        MaterialLighting::Unlit | MaterialLighting::Vertex => {
                            &lighting.settings_binding
                        }
                        MaterialLighting::Lightmap { .. } => lighting
                            .lighting_binding
                            .as_ref()
                            .expect("validated baked surface samples"),
                    };
                    pass.set_bind_group(2, lighting, &[]);
                    let batch = draw.batch;
                    pass.draw_indexed(
                        batch.first_index..batch.first_index + batch.index_count,
                        0,
                        0..1,
                    );
                    continue;
                }
                let Some(Some(material)) = self.materials.get(draw.batch.material) else {
                    continue;
                };
                let material = material.frame(options);
                if surface_sky.miniature && sky3d_error {
                    pass.set_pipeline(pipelines.sky3d_error_pipeline.select(has_sky_depth));
                    let batch = draw.batch;
                    pass.draw_indexed(
                        batch.first_index..batch.first_index + batch.index_count,
                        0,
                        0..1,
                    );
                    continue;
                }
                if surface_sky.background
                    && scene.sky_channel == options.sky_channel
                    && let Some(skybox) = &scene.skybox
                {
                    pass.set_pipeline(pipelines.sky_pipeline.select(has_sky_depth));
                    pass.set_bind_group(1, skybox, &[]);
                    let batch = draw.batch;
                    pass.draw_indexed(
                        batch.first_index..batch.first_index + batch.index_count,
                        0,
                        0..1,
                    );
                } else {
                    let pipeline = if options.surface == SurfaceView::Textured || draw.helper {
                        pipeline
                    } else {
                        &pipelines.opaque_pipeline
                    };
                    pass.set_pipeline(pipeline.select(has_sky_depth));
                    pass.set_bind_group(1, material, &[]);
                    let batch = draw.batch;
                    let instance = if draw.opacity == u8::MAX {
                        0
                    } else {
                        u32::from(draw.opacity)
                    };
                    pass.draw_indexed(
                        batch.first_index..batch.first_index + batch.index_count,
                        0,
                        instance..instance + 1,
                    );
                }
                if surface_sky.miniature
                    && let Some(binding) = sky3d_target
                {
                    pass.set_pipeline(pipelines.sky3d_pipeline.select(has_sky_depth));
                    pass.set_bind_group(1, binding, &[]);
                } else {
                    continue;
                }
                let batch = draw.batch;
                pass.draw_indexed(
                    batch.first_index..batch.first_index + batch.index_count,
                    0,
                    0..1,
                );
            }
        }
    }

    fn draw_particles<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        draws: &[particles::Draw<'pass>],
        pipelines: &'pass ScenePipelines,
        card: Option<(&'pass particle_card::Pipeline, &'pass wgpu::BindGroup)>,
    ) -> Result<(), String> {
        for draw in draws {
            let (pipeline, vertices) = match draw.pipeline {
                particles::Pipeline::Unlit(blend) => (
                    match blend {
                        crate::particle_preview::Blend::Alpha => {
                            &pipelines.translucent_particle_pipeline
                        }
                        crate::particle_preview::Blend::Additive => {
                            &pipelines.additive_particle_pipeline
                        }
                    },
                    self.particle_vertices.as_ref(),
                ),
                particles::Pipeline::SpriteCard(blend) => {
                    let (pipeline, depth) =
                        card.ok_or("SpriteCard pipeline or depth is unavailable")?;
                    pass.set_bind_group(2, depth, &[]);
                    (pipeline.render(blend), self.particle_card_vertices.as_ref())
                }
                particles::Pipeline::Refract => {
                    return Err(
                        "Particle refraction requires a current scene color snapshot".into(),
                    );
                }
            };
            let vertices = vertices.ok_or("Particle vertices are unavailable")?;
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_bind_group(1, draw.binding, &[]);
            pass.draw(draw.vertices.clone(), 0..1);
        }
        Ok(())
    }

    fn draw_images<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        scene: &'pass GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        pipelines: &'pass ScenePipelines,
        phase: ImagePass,
    ) {
        let Some(icons) = &scene.icons else {
            return;
        };
        let view = match camera.projection {
            crate::Projection::Top => 0,
            crate::Projection::Front => 1,
            crate::Projection::Side => 2,
            crate::Projection::Perspective => 3,
        };
        let mut draws = Vec::new();
        for (index, draw) in scene
            .icon_draws
            .iter()
            .enumerate()
            .filter(|(_, draw)| draw.views[view])
        {
            let frame = draw
                .sprite
                .filter(|sprite| {
                    camera.projection == crate::Projection::Perspective
                        || !matches!(sprite.blend, crate::icons::Blend::Glow { .. })
                })
                .and_then(|sprite| {
                    sprite.frame(options, camera, draw.center, phase != ImagePass::Legacy)
                });
            if frame.is_some_and(|frame| frame.suppression_reason().is_some())
                || phase == ImagePass::HdrScene && frame.is_none()
                || phase == ImagePass::HdrOverlays && frame.is_some()
            {
                continue;
            }
            draws.push((draw, frame, index));
        }
        sort_back_to_front(&mut draws, camera, |(draw, _, _)| draw.center);
        pass.set_vertex_buffer(0, icons.slice(..));
        let mut previous = None;
        for (draw, frame, draw_index) in draws {
            let blend = frame.map(|frame| frame.blend);
            if previous != Some(blend) {
                pass.set_pipeline(match blend {
                    None => &self.icon_pipeline,
                    Some(crate::icons::Blend::Alpha) => &pipelines.translucent_sprite_pipeline,
                    Some(crate::icons::Blend::Additive) => &pipelines.additive_sprite_pipeline,
                    Some(crate::icons::Blend::Glow { .. }) => &pipelines.glow_sprite_pipeline,
                });
                previous = Some(blend);
            }
            let index = frame.map_or(0, |frame| usize::from(frame.index));
            pass.set_bind_group(1, &draw.bindings[index], &[]);
            let instance = if matches!(blend, Some(crate::icons::Blend::Glow { .. })) {
                draw_index as u32
            } else {
                0
            };
            pass.draw(
                draw.first_vertex..draw.first_vertex + 6,
                instance..instance + 1,
            );
        }
    }

    fn draw_overlays<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        scene: &'pass GpuScene,
        options: &ViewOptions,
        overlay_count: usize,
        grid_count: usize,
    ) {
        if options.surface == SurfaceView::Wireframe {
            if let Some(lines) = &scene.detail_billboard_lines {
                pass.set_pipeline(&self.line_pipeline);
                pass.set_vertex_buffer(0, lines.slice(..));
                pass.draw(0..(scene.detail_billboards.len() * 8) as u32, 0..1);
            }
            for lines in [&scene.wire_lines, &scene.tool_wire_lines]
                .into_iter()
                .take(if options.tool_textures { 2 } else { 1 })
                .flatten()
            {
                pass.set_pipeline(&self.line_pipeline);
                pass.set_vertex_buffer(0, lines.0.slice(..));
                pass.draw(0..lines.1, 0..1);
            }
            if options.rope_preview
                && let Some((lines, count)) = &scene.rope_wire_lines
            {
                pass.set_pipeline(&self.line_pipeline);
                pass.set_vertex_buffer(0, lines.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }
        if options.instance_contents
            && let Some((lines, count)) = &scene.reference_lines
        {
            pass.set_pipeline(&self.line_pipeline);
            pass.set_vertex_buffer(0, lines.slice(..));
            if options.surface == SurfaceView::Wireframe {
                pass.draw(0..*count, 0..1);
            } else if options.selection_outlines {
                for range in &scene.reference_selection_ranges {
                    pass.draw(range.clone(), 0..1);
                }
            }
        }
        if let Some((lines, count)) = &scene.lines {
            pass.set_pipeline(&self.line_pipeline);
            pass.set_vertex_buffer(0, lines.slice(..));
            if options.selection_outlines {
                pass.draw(0..*count, 0..1);
            } else {
                for range in &scene.guide_line_ranges {
                    pass.draw(range.clone(), 0..1);
                }
            }
        }
        if options.rope_preview
            && options.selection_outlines
            && let Some((lines, count)) = &scene.rope_lines
        {
            pass.set_pipeline(&self.line_pipeline);
            pass.set_vertex_buffer(0, lines.slice(..));
            pass.draw(0..*count, 0..1);
        }
        if overlay_count > grid_count {
            pass.set_pipeline(&self.line_pipeline);
            pass.set_vertex_buffer(0, self.overlay.slice(..));
            pass.draw(grid_count as u32..overlay_count as u32, 0..1);
        }
        if options.leak_path
            && let Some((lines, count)) = &scene.leak_lines
        {
            pass.set_pipeline(&self.line_pipeline);
            pass.set_vertex_buffer(0, lines.slice(..));
            pass.draw(0..*count, 0..1);
        }
    }

    pub fn render_to_rgba_checked(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        let display = options.scene_display.resolve(camera, options.surface)?;
        self.render_to_rgba_checked_resolved(ctx, scene, camera, options, width, height, display)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_to_rgba_checked_resolved(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        width: u32,
        height: u32,
        display: crate::ResolvedSceneDisplay,
    ) -> Result<Vec<u8>, String> {
        if self.color_correction_preview.is_some() {
            crate::color_correction::target_bytes((width, height))?;
        }
        self.last_sky3d_error = None;
        if let Some(error) = scene.sky3d_render_error(camera, options) {
            self.last_sky3d_error = Some(error.clone());
            return Err(error);
        }
        if options.sky_for_camera(camera).miniature {
            let preparation = crate::sky3d::target_size_for_display(
                (width, height),
                self.sky3d.allocated_bytes(),
                display.active,
            )
            .and_then(|_| {
                scene.sky3d.as_ref().map_or(Ok(()), |scene| {
                    scene
                        .camera_projection(camera, width as f32 / height.max(1) as f32)
                        .map(|_| ())
                })
            })
            .and_then(|_| self.sky3d.prepare_render(ctx));
            if let Err(error) = preparation {
                self.last_sky3d_error = Some(error.clone());
                return Err(error);
            }
        }
        let pixels =
            self.render_to_rgba_resolved(ctx, scene, camera, options, width, height, display)?;
        if let Some(error) = &self.last_color_correction_error {
            return Err(error.clone());
        }
        match &self.last_sky3d_error {
            Some(error) => Err(error.clone()),
            None => Ok(pixels),
        }
    }

    /// Renders offscreen and reads the image back as tightly packed RGBA8.
    pub fn render_to_rgba(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, String> {
        let display = options.scene_display.resolve(camera, options.surface)?;
        self.render_to_rgba_resolved(ctx, scene, camera, options, width, height, display)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_to_rgba_resolved(
        &mut self,
        ctx: &GpuContext,
        scene: &GpuScene,
        camera: &Camera,
        options: &ViewOptions,
        width: u32,
        height: u32,
        display: crate::ResolvedSceneDisplay,
    ) -> Result<Vec<u8>, String> {
        let limits = ctx.device.limits();
        if width == 0
            || height == 0
            || width > limits.max_texture_dimension_2d
            || height > limits.max_texture_dimension_2d
        {
            return Err(format!(
                "GPU capture dimensions require 1..{} pixels per axis",
                limits.max_texture_dimension_2d
            ));
        }
        let row = width
            .checked_mul(4)
            .ok_or("GPU capture row size overflowed")?;
        let padded_row = row
            .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .ok_or("GPU capture padded row size overflowed")?;
        let buffer_size = u64::from(padded_row)
            .checked_mul(u64::from(height))
            .filter(|bytes| {
                *bytes <= limits.max_buffer_size && *bytes <= scene_display::MAX_READBACK_BYTES
            })
            .ok_or("GPU capture readback exceeds the device or 80 MiB byte limit")?;
        let output_size = usize::try_from(u64::from(row) * u64::from(height))
            .map_err(|_| "GPU capture output size exceeds addressable memory")?;
        let target = RenderTarget::try_new(ctx, width, height)?;
        self.render_resolved(
            ctx,
            scene,
            camera,
            options,
            &target.view,
            (width, height),
            display,
        )?;
        let texture = target.texture;

        let allocation = ctx.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = ctx.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = ctx.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        let submission = ctx.queue.submit([encoder.finish()]);
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = validation.or(internal).or(allocation) {
            return Err(format!("GPU capture allocation/copy failed: {error}"));
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        let result = (|| {
            ctx.device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(READBACK_TIMEOUT),
                })
                .map_err(|error| format!("GPU capture wait failed: {error}"))?;
            receiver
                .try_recv()
                .map_err(|error| format!("GPU capture mapping did not complete: {error}"))?
                .map_err(|error| format!("GPU capture mapping failed: {error}"))?;
            let mapped = buffer
                .get_mapped_range(..)
                .map_err(|error| format!("GPU capture mapped bytes are unavailable: {error}"))?;
            let mut pixels = Vec::new();
            pixels
                .try_reserve_exact(output_size)
                .map_err(|error| format!("GPU capture output allocation failed: {error}"))?;
            for row_bytes in mapped.chunks_exact(padded_row as usize) {
                pixels.extend_from_slice(&row_bytes[..row as usize]);
            }
            Ok(pixels)
        })();
        buffer.unmap();
        result
    }
}

fn storage_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(16),
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_2d(
    ctx: &GpuContext,
    label: &str,
    size: (u32, u32),
    mips: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    ctx.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn write_mip(
    ctx: &GpuContext,
    texture: &wgpu::Texture,
    mip: u32,
    data: &[u8],
    bytes_per_row: u32,
    rows: u32,
    extent: (u32, u32),
) {
    ctx.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: mip,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(rows),
        },
        wgpu::Extent3d {
            width: extent.0,
            height: extent.1,
            depth_or_array_layers: 1,
        },
    );
}

fn upload_hdr_vtf(ctx: &GpuContext, vtf: &Vtf) -> Option<wgpu::Texture> {
    let texture = texture_2d(
        ctx,
        "linear HDR sky",
        (vtf.width, vtf.height),
        u32::from(vtf.mip_count),
        wgpu::TextureFormat::Rgba16Float,
    );
    for mip in 0..vtf.mip_count {
        let bytes = crate::sky::hdr_mip_bytes(vtf, mip).ok()?;
        let (width, height) = vtf.mip_size(mip);
        write_mip(
            ctx,
            &texture,
            mip.into(),
            &bytes,
            width * 8,
            height,
            (width, height),
        );
    }
    Some(texture)
}

/// Uploads every mip of a VTF's first frame. DXT data goes up as-is when
/// the device supports BC; other formats are decoded to RGBA8.
fn upload_vtf(ctx: &GpuContext, vtf: &Vtf) -> Option<wgpu::Texture> {
    upload_vtf_color_space(ctx, vtf, true)
}

fn upload_vtf_color_space(ctx: &GpuContext, vtf: &Vtf, srgb: bool) -> Option<wgpu::Texture> {
    upload_vtf_frame(ctx, vtf, srgb, 0)
}

fn upload_base_frame(
    ctx: &GpuContext,
    info: &MaterialInfo,
    index: u16,
) -> Result<wgpu::Texture, String> {
    let image = info
        .base
        .as_ref()
        .ok_or_else(|| format!("{} lost its base frames", info.name))?;
    upload_vtf_frame(ctx, image, true, index)
        .ok_or_else(|| format!("{}: Could not upload base frame {index}", info.name))
}

fn upload_vtf_frame(ctx: &GpuContext, vtf: &Vtf, srgb: bool, frame: u16) -> Option<wgpu::Texture> {
    use wgpu::TextureFormat::*;

    let block_format = match vtf.format {
        ImageFormat::Dxt1 | ImageFormat::Dxt1OneBitAlpha => {
            Some((Bc1RgbaUnorm, Bc1RgbaUnormSrgb, 8))
        }
        ImageFormat::Dxt3 => Some((Bc2RgbaUnorm, Bc2RgbaUnormSrgb, 16)),
        ImageFormat::Dxt5 => Some((Bc3RgbaUnorm, Bc3RgbaUnormSrgb, 16)),
        _ => None,
    }
    .filter(|_| ctx.supports_bc() && vtf.width.is_multiple_of(4) && vtf.height.is_multiple_of(4));
    let mips = u32::from(vtf.mip_count);
    let size = (vtf.width, vtf.height);

    if let Some((linear, gamma, block_bytes)) = block_format {
        let format = if srgb { gamma } else { linear };
        let texture = texture_2d(ctx, "vtf", size, mips, format);
        for mip in 0..vtf.mip_count {
            let data = vtf.image_data(mip, frame, 0).ok()?;
            let (w, h) = vtf.mip_size(mip);
            let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
            write_mip(
                ctx,
                &texture,
                mip.into(),
                data,
                bw * block_bytes,
                bh,
                (bw * 4, bh * 4),
            );
        }
        return Some(texture);
    }

    let format = if srgb { Rgba8UnormSrgb } else { Rgba8Unorm };
    let texture = texture_2d(ctx, "vtf", size, mips, format);
    for mip in 0..vtf.mip_count {
        let image = vtf.decode_rgba8(mip, frame, 0).ok()?;
        write_mip(
            ctx,
            &texture,
            mip.into(),
            &image.pixels,
            image.width * 4,
            image.height,
            (image.width, image.height),
        );
    }
    Some(texture)
}

fn upload_normal(ctx: &GpuContext, image: &crate::normal_maps::Image) -> wgpu::Texture {
    let [width, height] = image.dimensions();
    let (format, stride) = match image {
        crate::normal_maps::Image::Byte(_) => (wgpu::TextureFormat::Rgba8Unorm, 4),
        crate::normal_maps::Image::Half { .. } => (wgpu::TextureFormat::Rgba16Float, 8),
    };
    let texture = texture_2d(ctx, "brush normal map", (width, height), 1, format);
    write_mip(
        ctx,
        &texture,
        0,
        image.pixels(),
        width * stride,
        height,
        (width, height),
    );
    texture
}

fn solid_texture(ctx: &GpuContext, rgba: [u8; 4]) -> wgpu::Texture {
    let texture = texture_2d(ctx, "solid", (1, 1), 1, wgpu::TextureFormat::Rgba8UnormSrgb);
    write_mip(ctx, &texture, 0, &rgba, 4, 1, (1, 1));
    texture
}

/// The engine's missing-texture pattern: purple and black squares.
fn checkerboard_texture(ctx: &GpuContext) -> wgpu::Texture {
    const SIZE: u32 = 64;
    let pixels: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|i| {
            let (x, y) = (i % SIZE / 32, i / SIZE / 32);
            if (x + y) % 2 == 0 {
                [255, 0, 255, 255]
            } else {
                [0, 0, 0, 255]
            }
        })
        .collect();
    let texture = texture_2d(
        ctx,
        "missing",
        (SIZE, SIZE),
        1,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );
    write_mip(ctx, &texture, 0, &pixels, SIZE * 4, SIZE, (SIZE, SIZE));
    texture
}
