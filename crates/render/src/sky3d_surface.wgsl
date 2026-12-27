struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world_position: vec3<f32>,
    @location(3) blend_alpha: f32,
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(6) blend_alpha: f32,
) -> VertexOut {
    var out: VertexOut;
    out.clip = globals.view_proj * vec4<f32>(position, 1.0);
    out.normal = normal;
    out.uv = uv;
    out.world_position = position;
    out.blend_alpha = blend_alpha;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(base_texture, texture_sampler, in.uv);
    var color = texel.rgb;
    if material.flags.y > 0.5 {
        let second = textureSample(blend_texture, texture_sampler, in.uv);
        color = mix(color, second.rgb, in.blend_alpha);
    } else if material.detail_tint_factor.a > 0.0 {
        color *= detail_gain(in.uv, dpdx(in.uv), dpdy(in.uv));
    }
    if material.flags.x > 0.5 && texel.a < material.helper.x {
        discard;
    }
    let diffuse = 0.55 + 0.45 * clamp(dot(normalize(in.normal), globals.light_dir.xyz) * 0.5 + 0.5, 0.0, 1.0);
    let shade = select(diffuse, 1.0, material.helper.y > 0.5);
    let alpha = select(1.0, texel.a, material.flags.z > 0.5);
    return vec4<f32>(apply_fog(in.world_position, color * shade), alpha);
}
