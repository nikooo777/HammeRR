struct Proxy {
    factors: vec4f,
    possible: atomic<u32>,
    visible: atomic<u32>,
    threshold: vec2f,
    origin: vec2u,
    extent: vec2u,
}

@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var<storage, read_write> proxies: array<Proxy>;

@compute @workgroup_size(128)
fn count_samples(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let extent = proxies[id.y].extent;
    let total = extent.x * extent.y;
    if id.x >= total { return; }
    let threshold = proxies[id.y].threshold;
    let origin = proxies[id.y].origin;
    var counts = vec2u(0);
    for (var i = id.x; i < total; i += groups.x * 128u) {
        let pixel = origin + vec2u(i % extent.x, i / extent.x);
        let d = textureLoad(depth, pixel, 0);
        counts += select(vec2u(0), vec2u(1), threshold >= vec2f(d));
    }
    atomicAdd(&proxies[id.y].possible, counts.x);
    atomicAdd(&proxies[id.y].visible, counts.y);
}
