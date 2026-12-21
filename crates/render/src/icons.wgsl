@group(1) @binding(0) var icon: texture_2d<f32>;
@group(1) @binding(2) var icon_sampler: sampler;
struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) factor: f32,
    @location(2) @interpolate(flat) tint: vec4<f32>,
    @location(3) world_position: vec3<f32>,
}
struct ImageVertex {
    @location(0) center: vec3<f32>,
    @location(1) offset: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) factor: f32,
    @location(4) color: vec4<f32>,
}

fn billboard(vertex: ImageVertex) -> VertexOut {
    var out: VertexOut;
    let position = vertex.center + globals.right.xyz * vertex.offset.x + globals.up.xyz * vertex.offset.y;
    out.position = globals.view_proj * vec4<f32>(position, 1.0);
    out.uv = vertex.uv;
    out.factor = vertex.factor;
    out.tint = vec4<f32>(pow(vertex.color.rgb, vec3<f32>(2.2)), vertex.color.a);
    out.world_position = position;
    return out;
}

@vertex fn vs_main(vertex: ImageVertex) -> VertexOut {
    return billboard(vertex);
}

@vertex fn vs_glow(vertex: ImageVertex, @location(5) factors: vec4f, @location(6) counts: vec2u) -> VertexOut {
    var v = vertex;
    let fraction = f32(counts.y) / f32(max(counts.x, 1u));
    let brightness = factors.x * select(fraction, 1.0, fraction >= 0.95);
    v.offset *= select(0.0, factors.y, brightness > 0.0);
    v.factor = factors.z;
    v.color = vec4f(trunc(round(v.color.rgb * 255.0) * brightness) / 255.0, v.color.a);
    return billboard(v);
}

fn sample_fogged_particle(in: VertexOut, fog_color: vec3<f32>) -> vec4<f32> {
    let sampled = textureSample(icon, icon_sampler, in.uv) * vec4<f32>(in.tint.rgb, in.factor);
    if globals.fog_color.a <= 0.0 {
        return sampled;
    }
    let axial = source_clip_z(1.0 / in.position.w);
    let radial = length(in.world_position - globals.eye.xyz);
    let depth = select(axial, radial, globals.fog_range.z > 0.5);
    return vec4<f32>(mix_fog(sampled.rgb, fog_color, depth), sampled.a);
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let sampled = textureSample(icon, icon_sampler, in.uv);
    return vec4<f32>(sampled.rgb, sampled.a * in.factor);
}

@fragment fn fs_sprite(in: VertexOut) -> @location(0) vec4<f32> {
    let sampled = textureSample(icon, icon_sampler, in.uv) * in.tint;
    let hdr_scale = select(1.0, in.factor, globals.scene_display.x > 0.5);
    return vec4<f32>(sampled.rgb * hdr_scale, sampled.a);
}

@fragment fn fs_translucent_particle(in: VertexOut) -> @location(0) vec4<f32> {
    return sample_fogged_particle(in, globals.fog_color.rgb);
}

@fragment fn fs_additive_particle(in: VertexOut) -> @location(0) vec4<f32> {
    return sample_fogged_particle(in, vec3<f32>(0.0));
}
