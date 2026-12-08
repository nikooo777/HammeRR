override refract_amount: f32;

@group(1) @binding(0) var normal_map: texture_2d<f32>;
@group(1) @binding(2) var normal_sampler: sampler;
@group(2) @binding(0) var scene_color: texture_2d<f32>;
@group(2) @binding(1) var scene_sampler: sampler;

struct RefractVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) scene_xyw: vec3<f32>,
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) opacity: f32,
    @location(4) color: vec4<f32>,
) -> RefractVertex {
    let clip = globals.view_proj * vec4<f32>(position, 1.0);
    let numerator = 0.5 * (clip.xy * vec2<f32>(1.0, -1.0) + vec2<f32>(clip.w));
    return RefractVertex(clip, uv, vec4<f32>(color.rgb, opacity), vec3<f32>(numerator, clip.w));
}

@fragment
fn fs_main(in: RefractVertex) -> @location(0) vec4<f32> {
    let normal = textureSample(normal_map, normal_sampler, in.uv);
    let opacity = normal.a * in.color.a;
    let uv = in.scene_xyw.xy / in.scene_xyw.z + (2.0 * normal.xy - 1.0) * (refract_amount * opacity);
    let lo = -1.0 / 1024.0;
    let hi = 1.0 / 512.0;
    let upper_left = textureSampleLevel(scene_color, scene_sampler, uv + vec2<f32>(lo, lo), 0.0).rgb;
    let upper_right = textureSampleLevel(scene_color, scene_sampler, uv + vec2<f32>(hi, lo), 0.0).rgb;
    let lower_left = textureSampleLevel(scene_color, scene_sampler, uv + vec2<f32>(lo, hi), 0.0).rgb;
    let lower_right = textureSampleLevel(scene_color, scene_sampler, uv + vec2<f32>(hi, hi), 0.0).rgb;
    let blurred = (upper_left * 4.0 + (upper_right + lower_left) * 2.0 + lower_right) / 9.0;
    return vec4<f32>(blurred * in.color.rgb, opacity);
}
