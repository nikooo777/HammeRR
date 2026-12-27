// x: alpha test, y: two-layer blend, z: translucent, w: untextured.
struct MaterialParams {
    flags: vec4<f32>,
    helper: vec4<f32>,
    normal_transform: vec4<f32>,
    emission: vec4<f32>,
    base_uv_transform: array<vec4<f32>, 2>,
    phong_fresnel_boost: vec4<f32>,
    phong_exponent: f32,
    detail_tint_factor: vec4<f32>,
    detail_scale: f32,
    ssbump: f32,
    environment: vec4<f32>,
}

@group(1) @binding(0) var base_texture: texture_2d<f32>;
@group(1) @binding(1) var blend_texture: texture_2d<f32>;
@group(1) @binding(2) var texture_sampler: sampler;
@group(1) @binding(3) var<uniform> material: MaterialParams;

fn detail_gain(uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>) -> vec3<f32> {
    let scale = material.detail_scale;
    let detail_rgb = textureSampleGrad(
        blend_texture, texture_sampler, uv * scale, uv_dx * scale, uv_dy * scale,
    ).rgb;
    let tinted_detail = detail_rgb * material.detail_tint_factor.rgb;
    return vec3<f32>(1.0) + (2.0 * tinted_detail - vec3<f32>(1.0)) * material.detail_tint_factor.a;
}
