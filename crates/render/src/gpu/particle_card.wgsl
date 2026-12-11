@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(2) var atlas_sampler: sampler;
@group(1) @binding(3) var source_depth: texture_depth_2d;
@group(1) @binding(4) var source_sky_depth: texture_2d<f32>;
@group(2) @binding(1) var scene_alpha: texture_2d<f32>;
@group(2) @binding(2) var scene_alpha_sampler: sampler;

override viewport_near: f32;
override source_depth_range: f32;

const CLEAR_DEPTH_ALPHA: f32 = 1.0;
const HDR_SKY_DEPTH_ALPHA: f32 = 65504.0;
const ALPHA_BYTE_MAX: f32 = 255.0;
const ALPHA_REFERENCE: f32 = 2.0;
const HDR_ALPHA_TEST_MAX: f32 = 32767.0;
const HDR_ALPHA_REFERENCE: f32 = 257.0;

struct CardOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv0: vec2<f32>,
    @location(1) uv1: vec2<f32>,
    @location(2) @interpolate(flat) opacity: f32,
    @location(3) @interpolate(flat) blend: f32,
    @location(4) @interpolate(flat) material_factors: vec3<f32>,
    @location(5) @interpolate(flat) tint: vec3<f32>,
    @location(6) secondary_uv0: vec2<f32>,
    @location(7) secondary_uv1: vec2<f32>,
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) uv0: vec2<f32>,
    @location(2) uv1: vec2<f32>,
    @location(3) opacity: f32,
    @location(4) blend: f32,
    @location(5) material_factors: vec3<f32>,
    @location(6) tint: f32,
    @location(7) color: vec4<f32>,
    @location(8) secondary_uv0: vec2<f32>,
    @location(9) secondary_uv1: vec2<f32>,
) -> CardOut {
    var out: CardOut;
    out.position = globals.view_proj * vec4<f32>(position, 1.0);
    out.uv0 = uv0;
    out.uv1 = uv1;
    out.opacity = opacity;
    out.blend = blend;
    out.material_factors = material_factors;
    out.tint = pow(color.rgb, vec3<f32>(2.2)) * tint;
    out.secondary_uv0 = secondary_uv0;
    out.secondary_uv1 = secondary_uv1;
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

fn encoded_depth_alpha(reverse_z: f32) -> f32 {
    if reverse_z <= 0.0 {
        return CLEAR_DEPTH_ALPHA;
    }
    let depth_min = globals.viewport.z;
    let view_depth = scene_view_depth(max(reverse_z - depth_min, 0.0) / (1.0 - depth_min));
    let alpha = source_depth_alpha(view_depth);
    if globals.scene_display.x > 0.5 {
        if globals.fog_range.w <= 0.0 && view_depth > source_far {
            return CLEAR_DEPTH_ALPHA;
        }
        return quantizeToF16(max(0.0, alpha));
    }
    return round(saturate(alpha) * ALPHA_BYTE_MAX) / ALPHA_BYTE_MAX;
}

struct DepthCopyOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_copy_depth(@builtin(vertex_index) vertex: u32) -> DepthCopyOut {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    let position = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    return DepthCopyOut(position, uv);
}

fn encoded_source_pixel(pixel: vec2<i32>, last: vec2<i32>) -> f32 {
    let source_pixel = clamp(pixel, vec2<i32>(0), last);
    let sky_last = vec2<i32>(textureDimensions(source_sky_depth)) - 1;
    if textureLoad(source_sky_depth, min(source_pixel, sky_last), 0).r > 0.0 {
        return select(CLEAR_DEPTH_ALPHA, HDR_SKY_DEPTH_ALPHA, globals.scene_display.x > 0.5);
    }
    return encoded_depth_alpha(textureLoad(source_depth, source_pixel, 0));
}

@fragment
fn fs_copy_depth(in: DepthCopyOut) -> @location(0) f32 {
    let size = vec2<i32>(textureDimensions(source_depth));
    let pixel = in.uv * vec2<f32>(size) - 0.5;
    let base = vec2<i32>(floor(pixel));
    let weight = fract(pixel);
    let last = size - 1;
    let upper = mix(encoded_source_pixel(base, last), encoded_source_pixel(base + vec2<i32>(1, 0), last), weight.x);
    let lower = mix(encoded_source_pixel(base + vec2<i32>(0, 1), last), encoded_source_pixel(base + vec2<i32>(1, 1), last), weight.x);
    return mix(upper, lower, weight.y);
}

fn depth_fade(position: vec4<f32>, depth_scale: f32) -> f32 {
    let uv = particle_screen_copy_uv(position.xy);
    let scene = textureSampleLevel(scene_alpha, scene_alpha_sampler, uv, 0.0).r;
    let card = source_depth_alpha(1.0 / position.w);
    let feather = abs(scene - card) * (source_depth_range / depth_scale);
    return saturate(max(smoothstep(0.75, 1.0, scene), feather));
}

fn passes_alpha_test(alpha: f32) -> bool {
    let hdr = globals.scene_display.x > 0.5;
    let scale = select(ALPHA_BYTE_MAX, HDR_ALPHA_TEST_MAX, hdr);
    let reference = select(ALPHA_REFERENCE, HDR_ALPHA_REFERENCE, hdr);
    return round(alpha * scale) > reference;
}

@fragment
fn fs_main(in: CardOut) -> @location(0) vec4<f32> {
    let a = textureSample(atlas, atlas_sampler, in.uv0);
    let b = textureSample(atlas, atlas_sampler, in.uv1);
    let frame = mix(a, b, in.blend);
    let opacity = in.opacity * depth_fade(in.position, in.material_factors.z);

    let add_self = in.material_factors.x;
    let overbright = in.material_factors.y;
    let alpha = frame.a * opacity;
    if add_self == 0.0 && !passes_alpha_test(alpha) {
        discard;
    }
    let rgb = frame.rgb * overbright * alpha * (1.0 + overbright * add_self * opacity) * in.tint;
    return vec4<f32>(rgb, alpha);
}

@fragment
fn fs_additive(in: CardOut) -> @location(0) vec4<f32> {
    let sampled = textureSample(atlas, atlas_sampler, in.uv0);
    let alpha = sampled.a * (in.opacity * depth_fade(in.position, in.material_factors.z));
    if !passes_alpha_test(alpha) {
        discard;
    }
    return vec4<f32>(sampled.rgb * in.material_factors.y * in.tint, alpha);
}


@fragment
fn fs_dual_alpha(in: CardOut) -> @location(0) vec4<f32> {
    let primary_a = textureSample(atlas, atlas_sampler, in.uv0).a;
    let primary_b = textureSample(atlas, atlas_sampler, in.uv1).a;
    let secondary_a = textureSample(atlas, atlas_sampler, in.secondary_uv0).rgb;
    let secondary_b = textureSample(atlas, atlas_sampler, in.secondary_uv1).rgb;
    let alpha = mix(primary_a, primary_b, in.blend)
        * (in.opacity * depth_fade(in.position, in.material_factors.z));
    if !passes_alpha_test(alpha) {
        discard;
    }
    // The native secondary max-luminance branch compares using the primary blend phase.
    let luminance = vec3<f32>(0.3, 0.59, 0.11);
    let first = dot(luminance, secondary_a * (1.0 - in.blend));
    let second = dot(luminance, secondary_b * in.blend);
    let rgb = select(secondary_b, secondary_a, first > second);
    return vec4<f32>(rgb * in.material_factors.y * in.tint, alpha);
}
