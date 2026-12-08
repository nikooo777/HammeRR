override source_near: f32;
override source_far: f32;

fn source_clip_z(view_depth: f32) -> f32 {
    let far = select(source_far, globals.fog_range.w, globals.fog_range.w > 0.0);
    return (view_depth - source_near) * (far / (far - source_near));
}

fn mix_fog(color: vec3<f32>, fog_color: vec3<f32>, depth: f32) -> vec3<f32> {
    let factor = clamp(depth * globals.fog_range.y - globals.fog_range.x, 0.0, globals.fog_color.a);
    return mix(color, fog_color, factor * factor);
}

fn apply_fog(position: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
    if globals.fog_color.a <= 0.0 { return color; }
    let offset = position - globals.eye.xyz;
    let depth = select(dot(offset, globals.forward.xyz), length(offset), globals.fog_range.z > 0.5);
    return mix_fog(color, globals.fog_color.rgb, depth);
}
