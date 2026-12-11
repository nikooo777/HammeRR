
@vertex
fn vs_main(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return globals.view_proj * vec4<f32>(position, 1.0);
}

@fragment
fn fs_main() -> SurfaceOutput {
    return ordinary_surface(vec4<f32>(1.0, 0.0, 1.0, 1.0));
}
