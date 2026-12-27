const SUN_KIND: f32 = 2.0;
const FULL_BILLBOARD_TAG: f32 = -2.5;
const VERTICAL_BILLBOARD_TAG: f32 = -3.5;
const FAST_BILLBOARD_TAG: f32 = -4.5;
const BAKED_DETAIL_RECEIVER: u32 = 2u;
const BAKED_RADIANCE_RECEIVER: u32 = 3u;
const UNLIT_PROJECTED_RECEIVER: u32 = 6u;
const TEXTURE_ALPHA: u32 = 1u;
const MODEL_NORMAL_FRAME: u32 = 2u;
const MATERIAL_EMISSION: u32 = 4u;
const MODEL_SURFACE: u32 = 8u;
const BASE_TEXTURE_TRANSFORM: u32 = 128u;
const MODEL_PHONG_FRAME: u32 = 16u;
const DETAIL_LAYER: u32 = 32u;
const ENVIRONMENT_LAYER: u32 = 64u;
const ANIMATED_BASE: u32 = 256u;
const FULL_FACING_MODEL: u32 = 1024u;
const VERTICAL_FACING_MODEL: u32 = 2048u;

@group(1) @binding(4) var normal_texture: texture_2d<f32>;
@group(1) @binding(5) var second_normal_texture: texture_2d<f32>;
@group(1) @binding(7) var environment_cube: texture_cube<f32>;
@group(1) @binding(8) var environment_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) lightmap: vec3<f32>,
    @location(5) smoothing: u32,
    @location(6) opacity: f32,
    @location(7) texture_flags: u32,
    @location(8) tangent: vec4<f32>,
    @location(9) lighting_receiver: u32,
    @location(10) baked_irradiance: vec3<f32>,
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) world_position: vec3<f32>,
    @location(4) lightmap: vec3<f32>,
    @location(5) @interpolate(flat) smoothing: u32,
    @location(6) opacity: f32,
    @location(7) @interpolate(flat) texture_flags: u32,
    @location(8) tangent: vec4<f32>,
    @location(9) @interpolate(flat) lighting_receiver: u32,
    @location(10) authored_irradiance: vec3<f32>,
    @location(11) baked_irradiance: vec3<f32>,
    @location(12) model_bitangent: vec3<f32>,
}

struct AuthoredLighting {
    diffuse: vec3<f32>,
    specular: vec3<f32>,
}

const RAY_BIAS: f32 = 0.03125;
const SCENE_RAY: f32 = 65536.0;

@group(0) @binding(2) var<storage, read> shadow_tree: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> indirect: array<vec4<f32>>;

struct Intersection {
    distance: f32,
    triangle: u32,
}

fn trace(origin: vec3<f32>, direction: vec3<f32>, limit: f32, any_hit: bool) -> Intersection {
    var hit = Intersection(limit, 0u);
    let inverse = select(vec3<f32>(-1.0), vec3<f32>(1.0), direction >= vec3<f32>(0.0))
        / max(abs(direction), vec3<f32>(1e-12));
    let end = u32(shadow_tree[0].w);
    var index = 0u;
    while index < end {
        let low = shadow_tree[index];
        let high = shadow_tree[index + 1u];
        let first = (low.xyz - vec3<f32>(0.002) - origin) * inverse;
        let last = (high.xyz + vec3<f32>(0.002) - origin) * inverse;
        let a = min(first, last);
        let b = max(first, last);
        if max(max(a.x, a.y), max(a.z, 0.0)) > min(min(b.x, b.y), min(b.z, hit.distance)) {
            index = u32(low.w);
            continue;
        }
        index += 2u;
        for (var i = 0u; i < u32(high.w); i += 1u) {
            let triangle = index;
            index += 3u;
            let ab = shadow_tree[triangle + 1u].xyz;
            let ac = shadow_tree[triangle + 2u].xyz;
            let p = cross(direction, ac);
            let det = dot(ab, p);
            if abs(det) < 1e-10 { continue; }
            let offset = origin - shadow_tree[triangle].xyz;
            let u = dot(offset, p) / det;
            if u < -1e-6 || u > 1.000001 { continue; }
            let q = cross(offset, ab);
            let v = dot(direction, q) / det;
            if v < -1e-6 || u + v > 1.000001 { continue; }
            let distance = dot(ac, q) / det;
            if distance > 0.001 && distance < hit.distance {
                hit = Intersection(distance, triangle);
                if any_hit { return hit; }
            }
        }
    }
    return hit;
}

fn sees_sky(hit: Intersection) -> bool {
    return hit.triangle != 0u && shadow_tree[hit.triangle].w < 0.0;
}

fn authored_lighting(
    position: vec3<f32>, normal: vec3<f32>, reflection: vec3<f32>, exponent: f32,
    origin: vec3<f32>, shadowed: bool,
) -> AuthoredLighting {
    var total = AuthoredLighting(vec3<f32>(0.0), vec3<f32>(0.0));
    for (var index = 0u; index < min(u32(globals.lighting_settings.x), 32u); index += 1u) {
        let light = globals.lighting_lights[index];
        var direction: vec3<f32>;
        var weight: f32;
        var ambient = vec3<f32>(0.0);
        if light.coefficients_spot.w == SUN_KIND {
            direction = normalize(light.direction_inner.xyz);
            weight = clamp(dot(normal, direction), 0.0, 1.0);
            if shadowed {
                if weight == 0.0 || !sees_sky(trace(origin, direction, SCENE_RAY, false)) { continue; }
            } else {
                ambient = light.origin_radius.xyz;
            }
        } else {
            let offset = light.origin_radius.xyz - position;
            let scale = max(max(abs(offset.x), abs(offset.y)), abs(offset.z));
            if scale == 0.0 { continue; }
            let distance = scale * length(offset / scale);
            let fade_end = light.outer_exponent_fade.w;
            if distance == 0.0 || (light.origin_radius.w > 0.0 && distance > light.origin_radius.w) || (fade_end > 0.0 && distance >= fade_end) { continue; }
            direction = offset / distance;
            var evaluated = max(distance, 1.0);
            if light.intensity_cap.w > 0.0 { evaluated = min(evaluated, light.intensity_cap.w); }
            let coefficients = light.coefficients_spot.xyz;
            let divisor = coefficients.x + evaluated * coefficients.y + evaluated * evaluated * coefficients.z;
            if !(divisor > 0.0) { continue; }
            var fade = 1.0;
            if fade_end > 0.0 {
                let t = clamp(1.0 - (max(distance, 1.0) - light.outer_exponent_fade.z) / (fade_end - light.outer_exponent_fade.z), 0.0, 1.0);
                fade = t * t * t * (t * (6.0 * t - 15.0) + 10.0);
            }
            var cone = 1.0;
            if light.coefficients_spot.w > 0.0 {
                let angle = clamp(dot(light.direction_inner.xyz, -direction), -1.0, 1.0);
                let inner = light.direction_inner.w;
                let outer = light.outer_exponent_fade.x;
                cone = 0.0;
                if angle > outer {
                    cone = angle;
                    if angle < inner {
                        let fringe = clamp((angle - outer) / (inner - outer), 0.0, 1.0);
                        let cone_exponent = light.outer_exponent_fade.y;
                        if cone_exponent == 0.0 || cone_exponent == 1.0 { cone *= fringe; }
                        else { cone *= pow(fringe, cone_exponent); }
                    }
                }
            }
            weight = clamp(dot(normal, direction), 0.0, 1.0) * cone * fade / divisor;
            if shadowed && weight > 0.0 {
                let to_light = light.origin_radius.xyz - origin;
                let range = length(to_light);
                if range > RAY_BIAS && trace(origin, to_light / range, range, true).triangle != 0u { continue; }
            }
        }
        let direct = light.intensity_cap.xyz * weight;
        total.diffuse += direct + ambient;
        if exponent > 0.0 {
            let lobe = pow(clamp(dot(reflection, direction), 0.0, 1.0), exponent);
            total.specular += direct * lobe;
        }
    }
    return total;
}

struct IndirectSample {
    position: vec4<f32>,
    normal: vec4<f32>,
}
@group(0) @binding(4) var<storage, read> samples: array<IndirectSample>;
@group(0) @binding(5) var<storage, read_write> irradiance: array<vec4<f32>>;

@compute @workgroup_size(64)
fn sample_indirect(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&samples) { return; }
    let sample = samples[id.x];
    let normal = sample.normal.xyz;
    let origin = sample.position.xyz + normal * RAY_BIAS;
    let axis = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(normal.z) > 0.99);
    let u = normalize(cross(axis, normal));
    let v = cross(normal, u);
    var ambient = vec3<f32>(0.0);
    for (var i = 0u; i < u32(globals.lighting_settings.x); i += 1u) {
        if globals.lighting_lights[i].coefficients_spot.w == SUN_KIND {
            ambient = globals.lighting_lights[i].origin_radius.xyz;
        }
    }
    var total = vec3<f32>(0.0);
    for (var i = 0u; i < 16u; i += 1u) {
        let radius2 = (f32(i) + 0.5) / 16.0;
        let angle = f32(i) * 2.39996323;
        let ray = (u * cos(angle) + v * sin(angle)) * sqrt(radius2) + normal * sqrt(1.0 - radius2);
        let hit = trace(origin, ray, SCENE_RAY, false);
        if hit.triangle == 0u { continue; }
        if sees_sky(hit) {
            total += ambient;
            continue;
        }
        let a = shadow_tree[hit.triangle];
        let ab = shadow_tree[hit.triangle + 1u];
        let ac = shadow_tree[hit.triangle + 2u];
        let reflectivity = vec3<f32>(a.w, ab.w, ac.w);
        let facing = normalize(cross(ab.xyz, ac.xyz));
        if dot(facing, ray) >= 0.0 || all(reflectivity == vec3<f32>(0.0)) { continue; }
        let point = origin + ray * hit.distance;
        total += reflectivity * authored_lighting(point, facing, vec3<f32>(0.0), 0.0, point + facing * RAY_BIAS, true).diffuse;
    }
    let dimensions = sample.position.w + sample.normal.w * 2048.0;
    irradiance[id.x] = vec4<f32>(total / 16.0, dimensions);
}

fn indirect_at(in: VertexOut) -> vec3<f32> {
    if globals.lighting_settings.x == 0.0 || in.baked_irradiance.z < 0.0 { return in.authored_irradiance; }
    let start = u32(round(in.baked_irradiance.z)) - 1u;
    let dimensions = u32(indirect[start].w);
    let size = vec2<u32>(dimensions % 2048u, dimensions / 2048u);
    let uv = clamp(in.baked_irradiance.xy, vec2<f32>(0.0), vec2<f32>(size - vec2<u32>(1u)));
    let cell = min(vec2<u32>(uv), size - vec2<u32>(2u));
    let blend = uv - vec2<f32>(cell);
    let lo = start + cell.x + cell.y * size.x;
    let hi = lo + size.x;
    return mix(mix(indirect[lo].rgb, indirect[lo + 1u].rgb, blend.x),
               mix(indirect[hi].rgb, indirect[hi + 1u].rgb, blend.x), blend.y);
}

fn view_direction(position: vec3<f32>) -> vec3<f32> {
    if globals.eye.w > 0.5 {
        let offset = globals.eye.xyz - position;
        let scale = max(max(abs(offset.x), abs(offset.y)), abs(offset.z));
        if scale > 0.0 { return normalize(offset / scale); }
    }
    return -globals.forward.xyz;
}

fn environment_reflection(position: vec3<f32>, surface_normal: vec3<f32>, params: vec4<f32>, enabled: bool) -> vec3<f32> {
    if globals.surface_view.x != 0u || all(params.rgb == vec3<f32>(0.0)) {
        return vec3<f32>(0.0);
    }
    let normal = normalize(select(vec3<f32>(0.0, 0.0, 1.0), surface_normal, enabled));
    let eye = view_direction(position);
    let sampled = textureSample(environment_cube, environment_sampler, reflect(-eye, normal)).rgb;
    let edge = clamp(1.0 - dot(normal, eye), 0.0, 1.0);
    let squared = edge * edge;
    let fresnel = params.w + (1.0 - params.w) * squared * squared * edge;
    return select(vec3<f32>(0.0), sampled * params.rgb * fresnel, enabled);
}

fn authored_radiance(in: VertexOut, normal: vec3<f32>, albedo: vec3<f32>, phong_mask: f32, origin: vec3<f32>) -> vec3<f32> {
    let position = in.world_position;
    let bounce = indirect_at(in);
    let ranges = material.phong_fresnel_boost;
    if phong_mask == 0.0 || ranges.w == 0.0 {
        return albedo * (authored_lighting(position, normal, vec3<f32>(0.0), 0.0, origin, true).diffuse + bounce);
    }
    let eye = view_direction(position);
    let ndotv = dot(normal, eye);
    let reflection = 2.0 * normal * ndotv - eye;
    let lighting = authored_lighting(position, normal, reflection, material.phong_exponent, origin, true);
    let edge = clamp(1.0 - ndotv, 0.0, 1.0);
    let q = edge * edge - 0.5;
    let fresnel = ranges.y + q * select(ranges.x, ranges.z, q >= 0.0);
    return albedo * (lighting.diffuse + bounce) + lighting.specular * (phong_mask * ranges.w * fresnel);
}

fn bump_basis(normal: vec3<f32>, tangent: vec3<f32>, bitangent: vec3<f32>) -> mat3x3<f32> {
    let up = normal * sqrt(1.0 / 3.0);
    let back = tangent * -sqrt(1.0 / 6.0);
    let cross_axis = bitangent * sqrt(1.0 / 2.0);
    return mat3x3<f32>(tangent * sqrt(2.0 / 3.0) + up, back + cross_axis + up, back - cross_axis + up);
}

fn detail_billboard_basis(origin: vec3<f32>, vertical: bool) -> mat2x3<f32> {
    var direction = globals.eye.xyz - origin;
    if vertical { direction.z = 0.0; }
    let horizontal = max(abs(direction.x), abs(direction.y));
    if horizontal == 0.0 {
        return mat2x3<f32>(vec3<f32>(0.0,-1.0,0.0),vec3<f32>(select(1.0,-1.0,direction.z > 0.0),0.0,0.0));
    }
    let yaw_scale = direction.xy / horizontal;
    let yaw_length = length(yaw_scale);
    let yaw = yaw_scale / yaw_length;
    let pitch_scale = vec2<f32>(horizontal, direction.z) / max(horizontal, abs(direction.z));
    let pitch = normalize(vec2<f32>(pitch_scale.x * yaw_length, pitch_scale.y));
    return mat2x3<f32>(vec3<f32>(yaw.y, -yaw.x, 0.0), vec3<f32>(-yaw * pitch.y, pitch.x));
}

@vertex
fn vs_main(v: VertexIn, @builtin(instance_index) instance: u32) -> VertexOut {
    var out: VertexOut;
    var position = v.position;
    var normal = v.normal;
    var tangent = v.tangent;
    var lightmap = v.lightmap;
    let model_facing = v.texture_flags & (FULL_FACING_MODEL | VERTICAL_FACING_MODEL);
    // Fractional negative tags carry detail offsets; ordinary lightmaps use integer scales.
    if model_facing != 0u {
        let axes = detail_billboard_basis(v.lightmap, model_facing == VERTICAL_FACING_MODEL);
        let basis = mat3x3<f32>(cross(axes[1], axes[0]), -axes[0], axes[1]);
        position = v.lightmap + basis * v.position;
        normal = basis * v.normal;
        tangent = vec4<f32>(basis * v.tangent.xyz, v.tangent.w);
        lightmap = vec3<f32>(0.0, 0.0, -1.0);
    } else if v.lightmap.z == FULL_BILLBOARD_TAG || v.lightmap.z == VERTICAL_BILLBOARD_TAG || v.lightmap.z == FAST_BILLBOARD_TAG {
        if v.lightmap.z != FAST_BILLBOARD_TAG || any(globals.eye.xy != v.position.xy) {
            let basis = detail_billboard_basis(v.position, v.lightmap.z != FULL_BILLBOARD_TAG);
            position += basis[0]*v.lightmap.x + basis[1]*v.lightmap.y;
            normal = cross(basis[0],basis[1]);
        }
    }
    out.clip = globals.view_proj * vec4<f32>(position, 1.0);
    out.uv = v.uv;
    out.normal = normal;
    out.color = v.color;
    out.world_position = position;
    out.lightmap = lightmap;
    out.smoothing = v.smoothing;
    out.opacity = v.opacity;
    // Faded detail and model draws pass their native alpha byte in the instance index.
    if instance != 0u {
        out.opacity *= f32(instance) / 255.0;
    }
    out.texture_flags = v.texture_flags;
    out.tangent = tangent;
    out.lighting_receiver = v.lighting_receiver;
    out.baked_irradiance = v.baked_irradiance;
    out.model_bitangent = vec3<f32>(0.0);
    if (v.texture_flags & MODEL_PHONG_FRAME) != 0u {
        out.model_bitangent = normalize(cross(normal, tangent.xyz) * tangent.w);
    }
    out.authored_irradiance = vec3<f32>(0.0);
    if globals.lighting_settings.z > 0.5 && v.lighting_receiver == 1u {
        if globals.lighting_settings.y < 0.5 {
            out.authored_irradiance = authored_lighting(position, normalize(normal), vec3<f32>(0.0), 0.0, position, false).diffuse;
        } else if v.baked_irradiance.z < 0.0 {
            out.authored_irradiance = indirect[u32(v.baked_irradiance.x)].rgb;
        }
    }
    return out;
}

fn surface_diagnostic(in: VertexOut, grid_width: vec2<f32>) -> vec4<f32> {
    if globals.surface_view.x == 3u && in.lightmap.z != 0.0 {
        let shade = select(0.55 + 0.45 * clamp(dot(normalize(in.normal), globals.light_dir.xyz) * 0.5 + 0.5, 0.0, 1.0), 1.0, in.lighting_receiver == BAKED_DETAIL_RECEIVER || (in.lighting_receiver & 15u) == BAKED_RADIANCE_RECEIVER || (in.lighting_receiver & 15u) == 4u);
        return vec4<f32>(vec3<f32>(0.65) * in.color.rgb * shade, 1.0);
    }
    if (globals.surface_view.x == 1u || globals.surface_view.x == 2u) && in.lightmap.z != 0.0 {
        if globals.surface_view.x == 2u {
            let member = (in.smoothing & (1u << globals.surface_view.y)) != 0u;
            let base = select(vec3<f32>(0.065, 0.08, 0.11), vec3<f32>(0.1, 0.7, 0.8), member);
            let shade = 0.65 + 0.35 * abs(dot(normalize(in.normal), globals.light_dir.xyz));
            return vec4<f32>(base * shade, 1.0);
        }
        if in.lightmap.z < 0.0 {
            return vec4<f32>(0.8, 0.02, 0.8, 1.0);
        }
        var base = vec3<f32>(0.12, 0.45, 0.85);
        if in.lightmap.z > 8.0 { base = vec3<f32>(0.08, 0.6, 0.3); }
        if in.lightmap.z > 16.0 { base = vec3<f32>(0.9, 0.48, 0.05); }
        if in.lightmap.z > 32.0 { base = vec3<f32>(0.8, 0.12, 0.07); }
        let distance = abs(fract(in.lightmap.xy - 0.5) - 0.5) / grid_width;
        let line = 1.0 - clamp(min(distance.x, distance.y), 0.0, 1.0);
        let fade = 1.0 - smoothstep(0.5, 1.5, max(grid_width.x, grid_width.y));
        return vec4<f32>(base * (1.0 - 0.65 * line * fade), 1.0);
    }
    return vec4<f32>(0.0);
}

@fragment
fn fs_main(in: VertexOut) -> SurfaceOutput {
    return ordinary_surface(shade_main(in));
}

fn shade_main(in: VertexOut) -> vec4<f32> {
    var base_uv = in.uv;
    if (in.texture_flags & BASE_TEXTURE_TRANSFORM) != 0u {
        base_uv = affine_uv(base_uv, material.base_uv_transform);
    }
    var texel = textureSample(base_texture, texture_sampler, base_uv);
    let reflected = environment_reflection(in.world_position, in.normal, material.environment, (in.texture_flags & ENVIRONMENT_LAYER) != 0u);
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let geometric = cross(dpdx(in.world_position), dpdy(in.world_position));
    let grid_width = max(fwidth(in.lightmap.xy), vec2<f32>(0.00001));
    let surface_overlay = surface_diagnostic(in, grid_width);
    if surface_overlay.a > 0.0 { return surface_overlay; }
    if (in.texture_flags & ANIMATED_BASE) != 0u {
        texel = textureSampleGrad(blend_texture, texture_sampler, in.uv, uv_dx, uv_dy);
    }
    let blend_weight = in.color.a;
    if material.flags.y > 0.5 {
        let second = textureSampleGrad(blend_texture, texture_sampler, in.uv, uv_dx, uv_dy);
        texel = mix(texel, second, blend_weight);
    }
    if material.flags.w > 0.5 {
        texel = vec4<f32>(1.0);
    }
    if material.flags.x > 0.5 && texel.a < 0.5 {
        discard;
    }

    // Fixed directional light like Hammer's 3D view: tops brightest,
    // undersides darkest, walls in between depending on facing.
    let n = normalize(in.normal);
    let alpha = select(1.0, texel.a, material.flags.z > 0.5 || (in.texture_flags & TEXTURE_ALPHA) != 0u) * in.opacity;
    let model_frame = (in.texture_flags & MODEL_NORMAL_FRAME) != 0u;
    var shading_normal = n;
    var phong_mask = 0.0;
    var ssbump = false;
    if globals.surface_view.z != 0u && material.helper.z > 0.5 && (model_frame || abs(in.tangent.w) > 0.5) {
        let scale = material.normal_transform.xy;
        let uv = in.uv * scale + material.normal_transform.zw;
        let normal_dx = uv_dx * scale;
        let normal_dy = uv_dy * scale;
        let sampled = textureSampleGrad(normal_texture, texture_sampler, uv, normal_dx, normal_dy);
        var normal = sampled.xyz * 2.0 - 1.0;
        if material.helper.z > 1.5 {
            let second_normal = textureSampleGrad(
                second_normal_texture, texture_sampler, uv, normal_dx, normal_dy,
            ).xyz * 2.0 - 1.0;
            normal = mix(normal, second_normal, blend_weight);
        }
        var frame_normal = in.normal;
        var tangent = in.tangent.xyz;
        var handedness = in.tangent.w;
        if !model_frame {
            frame_normal = n;
            tangent = normalize(tangent - n * dot(n, tangent));
            handedness = sign(handedness);
        }
        var bitangent: vec3<f32>;
        if model_frame && (in.texture_flags & MODEL_PHONG_FRAME) != 0u && material.phong_exponent > 0.0 {
            bitangent = in.model_bitangent;
            phong_mask = sampled.a;
        } else {
            bitangent = cross(frame_normal, tangent) * handedness;
        }
        let mapped = tangent * normal.x + bitangent * normal.y + frame_normal * normal.z;
        if material.ssbump > 0.5 && !model_frame {
            ssbump = true;
            shading_normal = bump_basis(frame_normal, tangent, bitangent) * sampled.rgb;
        } else if model_frame {
            let squared_length = dot(mapped, mapped);
            var reciprocal_length = 0x1.fffffep+127f;
            if squared_length != 0.0 {
                reciprocal_length = inverseSqrt(squared_length);
            }
            shading_normal = mapped * reciprocal_length;
        } else {
            shading_normal = normalize(mapped);
        }
    }
    var shade = 0.55 + 0.45 * clamp(dot(shading_normal, globals.light_dir.xyz) * 0.5 + 0.5, 0.0, 1.0);
    if globals.surface_view.w != 0u && material.helper.w > 0.5 {
        shade = 0.3 + 0.7 * max(dot(shading_normal, globals.light_dir.xyz), 0.0);
    }
    if ssbump {
        shade = clamp(dot(shading_normal, globals.light_dir.xyz), 0.0, 1.0);
    }
    if in.lighting_receiver == BAKED_DETAIL_RECEIVER || in.lighting_receiver == UNLIT_PROJECTED_RECEIVER { shade = 1.0; }
    let capturing_water = globals.water_capture.y != 0.0;
    var albedo = texel.rgb * select(in.color.rgb, vec3<f32>(1.0), capturing_water);
    if (in.texture_flags & DETAIL_LAYER) != 0u {
        albedo *= detail_gain(in.uv, uv_dx, uv_dy);
    }
    let masked_emission = material.emission.w > 1.5;
    let model_surface = (in.texture_flags & MODEL_SURFACE) != 0u;
    let emission = globals.surface_view.x == 0u && (in.texture_flags & MATERIAL_EMISSION) != 0u
        && material.emission.w > 0.5 && (!masked_emission || (material.emission.w > 2.5) == model_surface);
    let emission_weight = select(1.0, texel.a, masked_emission);
    let emitted = albedo * material.emission.rgb;
    var color = albedo * shade + reflected;
    if globals.lighting_settings.z > 0.5 && in.lighting_receiver == 1u {
        var radiance = albedo * in.authored_irradiance;
        if globals.lighting_settings.y > 0.5 {
            var offset = n;
            if dot(geometric, geometric) > 0.0 {
                offset = normalize(select(geometric, -geometric, dot(geometric, n) < 0.0));
            }
            radiance = authored_radiance(in, shading_normal, albedo, phong_mask, in.world_position + RAY_BIAS * offset);
        }
        if emission { radiance = mix(radiance, emitted, emission_weight); }
        radiance *= globals.lighting_settings.w;
        radiance += reflected * (255.0 * globals.lighting_settings.w);
        color = radiance;
        if globals.scene_display.x < 0.5 { color = radiance / (vec3<f32>(1.0) + radiance); }
    } else if emission {
        color = mix(color, emitted, emission_weight);
    }
    if (in.lighting_receiver & 15u) == BAKED_RADIANCE_RECEIVER {
        if globals.scene_display.x > 0.5 {
            color = texel.rgb * in.color.rgb * detail_hdr_radiance[in.lighting_receiver >> 4u].rgb;
        } else {
            let radiance = texel.rgb * in.color.rgb * in.baked_irradiance;
            color = radiance / (vec3<f32>(1.0) + radiance);
        }
    }
    if globals.water_capture.y < 0.0 {
        if in.world_position.z < globals.water_capture.x {
            discard;
        }
        return vec4<f32>(color, 1.0);
    }
    if globals.water_capture.y > 0.0 {
        if any(in.world_position < globals.water_mins.xyz) || any(in.world_position > globals.water_maxs.xyz) {
            discard;
        }
        let offset = in.world_position - globals.eye.xyz;
        let near = globals.water_capture.z;
        let far = globals.water_capture.w;
        let clip_z = (dot(offset, globals.forward.xyz) - near) * (far / (far - near));
        let submerged = clamp((globals.water_capture.x - in.world_position.z) / -offset.z, 0.0, 1.0);
        let height_fog = clamp(submerged * clip_z * globals.water_capture.y, 0.0, 1.0);
        return vec4<f32>(mix(color, globals.fog_color.rgb, height_fog), height_fog);
    }
    if material.helper.y < 0.5 {
        color = apply_fog(in.world_position, color);
    }
    return vec4<f32>(color, alpha);
}

struct BakedFace {
    dimensions: vec4<u32>,
    map_offsets: vec4<u32>,
}

struct BakedMaterial {
    options: vec4<u32>,
    color: vec4<f32>,
    diffuse_transform: array<array<vec4<f32>, 2>, 2>,
    normal_transform: array<array<vec4<f32>, 2>, 2>,
    environment: vec4<f32>,
}

const BAKED_ALPHA_TEST: u32 = 4u;
const BAKED_TRANSLUCENT: u32 = 8u;
const BAKED_NEAREST_BASE: u32 = 16u;
const BAKED_CLAMP_S: u32 = 32u;
const BAKED_CLAMP_T: u32 = 64u;

@group(1) @binding(6) var<uniform> baked_material: BakedMaterial;
@group(2) @binding(0) var<storage, read> baked_samples: array<vec4<f32>>;
@group(2) @binding(1) var<storage, read> baked_faces: array<BakedFace>;
@group(2) @binding(2) var<uniform> baked_settings: vec4<f32>;

fn affine_uv(uv: vec2<f32>, rows: array<vec4<f32>, 2>) -> vec2<f32> {
    let point = vec3<f32>(uv, 1.0);
    return vec2<f32>(dot(rows[0].xyz, point), dot(rows[1].xyz, point));
}

fn repeat_pixel(pixel: vec2<i32>, dimensions: vec2<i32>) -> vec2<i32> {
    return ((pixel % dimensions) + dimensions) % dimensions;
}

fn baked_texture(image: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let dimensions = vec2<i32>(textureDimensions(image));
    let position = fract(uv) * vec2<f32>(dimensions) - 0.5;
    let first = vec2<i32>(floor(position));
    let fraction = fract(position);
    let a = textureLoad(image, repeat_pixel(first, dimensions), 0);
    let b = textureLoad(image, repeat_pixel(first + vec2<i32>(1, 0), dimensions), 0);
    let c = textureLoad(image, repeat_pixel(first + vec2<i32>(0, 1), dimensions), 0);
    let d = textureLoad(image, repeat_pixel(first + vec2<i32>(1, 1), dimensions), 0);
    return mix(mix(a, b, fraction.x), mix(c, d, fraction.x), fraction.y);
}

fn baked_base(in: VertexOut) -> vec4<f32> {
    let uv = affine_uv(in.uv, baked_material.diffuse_transform[0]);
    if (baked_material.options.w & BAKED_NEAREST_BASE) != 0u {
        let dimensions = vec2<i32>(textureDimensions(base_texture));
        let clamped = vec2<bool>((baked_material.options.w & BAKED_CLAMP_S) != 0u,
            (baked_material.options.w & BAKED_CLAMP_T) != 0u);
        let coordinate = select(fract(uv), clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), clamped);
        let pixel = min(vec2<i32>(floor(coordinate * vec2<f32>(dimensions))), dimensions - vec2<i32>(1));
        return textureLoad(base_texture, pixel, 0);
    }
    return baked_texture(base_texture, uv);
}

fn baked_coverage(alpha: f32) -> f32 {
    if (baked_material.options.w & BAKED_ALPHA_TEST) != 0u && alpha < baked_material.color.a {
        discard;
    }
    return select(1.0, alpha, (baked_material.options.w & BAKED_TRANSLUCENT) != 0u);
}

fn baked_map(face: BakedFace, map: u32, uv: vec2<f32>) -> vec3<f32> {
    let last = face.dimensions.xy - vec2<u32>(1u);
    let position = clamp(uv, vec2<f32>(0.0), vec2<f32>(last));
    let first = vec2<u32>(floor(position));
    let second = min(first + vec2<u32>(1u), last);
    let fraction = fract(position);
    let offset = face.map_offsets[map];
    let a = baked_samples[offset + first.y * face.dimensions.x + first.x].xyz;
    let b = baked_samples[offset + first.y * face.dimensions.x + second.x].xyz;
    let c = baked_samples[offset + second.y * face.dimensions.x + first.x].xyz;
    let d = baked_samples[offset + second.y * face.dimensions.x + second.x].xyz;
    return mix(mix(a, b, fraction.x), mix(c, d, fraction.x), fraction.y);
}

fn baked_weights(in: VertexOut, normal: ptr<function, vec3<f32>>) -> vec3<f32> {
    var sampled = baked_texture(normal_texture, affine_uv(in.uv, baked_material.normal_transform[0])).xyz;
    if baked_material.options.x == 1u && baked_material.options.z != 0u {
        let second = baked_texture(second_normal_texture, affine_uv(in.uv, baked_material.normal_transform[1])).xyz;
        sampled = mix(sampled, second, clamp(in.opacity, 0.0, 1.0));
    }
    if baked_material.options.y == 2u { return sampled; }
    let maximum = max(max(abs(sampled.x), abs(sampled.y)), abs(sampled.z));
    let tangent_normal = normalize(sampled / maximum);
    let n = normalize(in.normal);
    let tangent = normalize(in.tangent.xyz - n * dot(in.tangent.xyz, n));
    let bitangent = cross(n, tangent) * in.tangent.w;
    let mapped = tangent * tangent_normal.x + bitangent * tangent_normal.y + n * tangent_normal.z;
    *normal = mapped;
    let basis = bump_basis(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0));
    let projected = saturate(transpose(basis) * sampled);
    let squared = projected * projected;
    return squared / dot(squared, vec3<f32>(1.0));
}

fn baked_tonemap(diffuse: vec3<f32>, tint: vec3<f32>, light: vec3<f32>, scale: vec3<f32>, weight_scale: f32, reflected: vec3<f32>) -> vec3<f32> {
    if globals.scene_display.x > 0.5 { return diffuse * tint * light * scale * weight_scale + reflected; }
    let logarithm = log2(select(vec3<f32>(1.0), diffuse, diffuse > vec3<f32>(0.0)))
        + log2(select(vec3<f32>(1.0), tint, tint > vec3<f32>(0.0)))
        + log2(select(vec3<f32>(1.0), light, light > vec3<f32>(0.0)))
        + log2(select(vec3<f32>(1.0), scale, scale > vec3<f32>(0.0)))
        + vec3<f32>(log2(select(1.0, weight_scale, weight_scale > 0.0)) + log2(baked_settings.x));
    let positive = vec3<bool>(diffuse.x > 0.0 && tint.x > 0.0 && light.x > 0.0 && scale.x > 0.0 && weight_scale > 0.0,
        diffuse.y > 0.0 && tint.y > 0.0 && light.y > 0.0 && scale.y > 0.0 && weight_scale > 0.0,
        diffuse.z > 0.0 && tint.z > 0.0 && light.z > 0.0 && scale.z > 0.0 && weight_scale > 0.0);
    let small = exp2(-abs(logarithm));
    let denominator = vec3<f32>(1.0) + small;
    let mapped = select(small / denominator, vec3<f32>(1.0) / denominator, logarithm >= vec3<f32>(0.0));
    let base = select(vec3<f32>(0.0), mapped, positive);
    // Reinhard(x + y) from Reinhard(x) keeps large diffuse products in log space.
    let extra = reflected * baked_settings.x * (vec3<f32>(1.0) - base);
    return (base + extra) / (vec3<f32>(1.0) + extra);
}

fn baked_diffuse(in: VertexOut, first: vec4<f32>) -> vec3<f32> {
    var diffuse = first.rgb;
    if baked_material.options.x == 3u {
        diffuse *= baked_texture(blend_texture, affine_uv(in.uv, baked_material.diffuse_transform[1])).rgb;
    }
    if baked_material.options.x == 1u && (baked_material.options.w & 2u) != 0u {
        let second = baked_texture(blend_texture, affine_uv(in.uv, baked_material.diffuse_transform[1]));
        diffuse = mix(first.rgb, second.rgb, clamp(in.opacity, 0.0, 1.0));
    }
    if baked_material.options.x == 2u {
        let detail = baked_texture(blend_texture, affine_uv(in.uv, baked_material.diffuse_transform[1]));
        diffuse = mix(first.rgb, detail.rgb, detail.a);
        if (baked_material.options.w & 1u) != 0u {
            diffuse = clamp(clamp(first.rgb * 2.0, vec3<f32>(0.0), vec3<f32>(1.0)) * detail.a + vec3<f32>(1.0 - detail.a), vec3<f32>(0.0), vec3<f32>(1.0)) * detail.rgb;
        }
    }
    return diffuse;
}

@fragment
fn fs_baked(in: VertexOut) -> SurfaceOutput {
    return ordinary_surface(shade_baked(in));
}

fn shade_baked(in: VertexOut) -> vec4<f32> {
    let surface_overlay = surface_diagnostic(in, max(fwidth(in.lightmap.xy), vec2<f32>(0.00001)));
    let first = baked_base(in);
    var normal = in.normal;
    let diffuse = baked_diffuse(in, first);
    let face = baked_faces[in.lighting_receiver >> 4u];
    var light = baked_map(face, 0u, in.lightmap.xy);
    var scale = vec3<f32>(1.0);
    var weight_scale = 1.0;
    if face.dimensions.z == 4u {
        let a = baked_map(face, 1u, in.lightmap.xy);
        let b = baked_map(face, 2u, in.lightmap.xy);
        let c = baked_map(face, 3u, in.lightmap.xy);
        scale = max(a, max(b, c));
        let weights = baked_weights(in, &normal);
        weight_scale = max(weights.x, max(weights.y, weights.z));
        let divisor = select(vec3<f32>(1.0), scale, scale > vec3<f32>(0.0));
        let normalized_weights = weights / select(1.0, weight_scale, weight_scale > 0.0);
        light = (a / divisor) * normalized_weights.x + (b / divisor) * normalized_weights.y + (c / divisor) * normalized_weights.z;
    }
    let reflected = environment_reflection(in.world_position, normal, baked_material.environment, true);
    if surface_overlay.a > 0.0 { return surface_overlay; }
    let alpha = baked_coverage(first.a);
    let color = baked_tonemap(diffuse, in.color.rgb * baked_material.color.rgb, light, scale, weight_scale, reflected);
    return vec4<f32>(apply_fog(in.world_position, color), alpha);
}

@fragment
fn fs_baked_unlit(in: VertexOut) -> SurfaceOutput {
    return ordinary_surface(shade_baked_unlit(in));
}

fn shade_baked_unlit(in: VertexOut) -> vec4<f32> {
    let reflected = environment_reflection(in.world_position, in.normal, baked_material.environment, true);
    let surface_overlay = surface_diagnostic(in, max(fwidth(in.lightmap.xy), vec2<f32>(0.00001)));
    if surface_overlay.a > 0.0 { return surface_overlay; }
    let first = baked_base(in);
    let alpha = baked_coverage(first.a);
    let diffuse = baked_diffuse(in, first);
    let color = baked_tonemap(diffuse, in.color.rgb * baked_material.color.rgb, vec3<f32>(1.0), vec3<f32>(1.0), 1.0, reflected);
    return vec4<f32>(apply_fog(in.world_position, color), alpha);
}

@fragment
fn fs_baked_vertex(in: VertexOut) -> SurfaceOutput {
    return ordinary_surface(shade_baked_vertex(in));
}

fn shade_baked_vertex(in: VertexOut) -> vec4<f32> {
    let first = baked_base(in);
    let alpha = baked_coverage(first.a);
    if globals.surface_view.x != 0u {
        return vec4<f32>(vec3<f32>(0.65) * in.color.rgb, 1.0);
    }
    let diffuse = baked_diffuse(in, first);
    let color = baked_tonemap(diffuse, in.color.rgb * baked_material.color.rgb, in.baked_irradiance, vec3<f32>(1.0), 1.0, vec3<f32>(0.0));
    return vec4<f32>(apply_fog(in.world_position, color), alpha);
}

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_line(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> LineOut {
    var out: LineOut;
    out.clip = globals.view_proj * vec4<f32>(position, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fs_line(in: LineOut) -> SurfaceOutput {
    return ordinary_surface(in.color);
}
