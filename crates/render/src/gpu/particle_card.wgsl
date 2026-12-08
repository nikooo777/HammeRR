@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(2) var atlas_sampler: sampler;
@group(2) @binding(0) var scene_depth: texture_depth_2d;

override viewport_near: f32;
override source_depth_range: f32;

const DEPTH_BLEND_SCALE: f32 = 50.0;
const ALPHA_BYTE_MAX: f32 = 255.0;
const ADDITIVE_ALPHA_REFERENCE: f32 = 2.0;
const HDR_ALPHA_TEST_MAX: f32 = 32767.0;
const HDR_ADDITIVE_ALPHA_REFERENCE: f32 = 257.0;

struct CardOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv0: vec2<f32>,
    @location(1) uv1: vec2<f32>,
    @location(2) @interpolate(flat) opacity: f32,
    @location(3) @interpolate(flat) blend: f32,
    @location(4) @interpolate(flat) material_factors: vec2<f32>,
    @location(5) @interpolate(flat) tint: vec3<f32>,
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) uv0: vec2<f32>,
    @location(2) uv1: vec2<f32>,
    @location(3) opacity: f32,
    @location(4) blend: f32,
    @location(5) material_factors: vec2<f32>,
    @location(6) tint: f32,
    @location(7) color: vec4<f32>,
) -> CardOut {
    var out: CardOut;
    out.position = globals.view_proj * vec4<f32>(position, 1.0);
    out.uv0 = uv0;
    out.uv1 = uv1;
    out.opacity = opacity;
    out.blend = blend;
    out.material_factors = material_factors;
    out.tint = pow(color.rgb, vec3<f32>(2.2)) * tint;
    return out;
}

fn source_depth_alpha(view_depth: f32) -> f32 {
    return source_clip_z(view_depth) / source_depth_range;
}

fn scene_view_depth(reverse_z: f32) -> f32 {
    let far = globals.fog_range.w;
    if far > 0.0 {
        return viewport_near * far / (viewport_near + (far - viewport_near) * reverse_z);
    }
    return viewport_near / reverse_z;
}

fn scene_depth_alpha(reverse_z: f32) -> f32 {
    // At an admitted far plane, geometry and clear depth both encode to alpha 1.
    if reverse_z <= 0.0 {
        return 1.0;
    }
    // Depth feathering reaches full opacity at scene alpha 1 in either format.
    let alpha = saturate(source_depth_alpha(scene_view_depth(reverse_z)));
    if globals.scene_display.x > 0.5 {
        return quantizeToF16(alpha);
    }
    return round(alpha * ALPHA_BYTE_MAX) / ALPHA_BYTE_MAX;
}

fn depth_fade(in: CardOut) -> f32 {
    let scene = scene_depth_alpha(textureLoad(scene_depth, vec2<i32>(in.position.xy), 0));
    let card = source_depth_alpha(1.0 / in.position.w);
    let feather = abs(scene - card) * (source_depth_range / DEPTH_BLEND_SCALE);
    return saturate(max(smoothstep(0.75, 1.0, scene), feather));
}

@fragment
fn fs_main(in: CardOut) -> @location(0) vec4<f32> {
    let a = textureSample(atlas, atlas_sampler, in.uv0);
    let b = textureSample(atlas, atlas_sampler, in.uv1);
    let frame = mix(a, b, in.blend);
    let opacity = in.opacity * depth_fade(in);

    let add_self = in.material_factors.x;
    let overbright = in.material_factors.y;
    let alpha = frame.a * opacity;
    let rgb = frame.rgb * overbright * alpha * (1.0 + overbright * add_self * opacity) * in.tint;
    return vec4<f32>(rgb, alpha);
}

@fragment
fn fs_additive(in: CardOut) -> @location(0) vec4<f32> {
    let sampled = textureSample(atlas, atlas_sampler, in.uv0);
    let alpha = sampled.a * (in.opacity * depth_fade(in));
    let hdr = globals.scene_display.x > 0.5;
    let scale = select(ALPHA_BYTE_MAX, HDR_ALPHA_TEST_MAX, hdr);
    let reference = select(ADDITIVE_ALPHA_REFERENCE, HDR_ADDITIVE_ALPHA_REFERENCE, hdr);
    if round(alpha * scale) <= reference {
        discard;
    }
    return vec4<f32>(sampled.rgb * in.material_factors.y * in.tint, alpha);
}
