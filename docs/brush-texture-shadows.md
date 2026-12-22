[← Manual](README.md)

# Brush texture shadows

Use base-texture alpha to shape or soften baked shadows from brushes and terrain.

1. Apply a supported alpha-tested or translucent `LightmappedGeneric` material to a world brush, `func_detail` brush or terrain sheet.
2. Set receiving-face [lightmap spacing](textures.md#face-lighting) small enough to resolve the pattern.
3. Open **Build settings…** and choose **Direct LDR** or **Direct LDR + HDR**.
4. Enable **Brush texture shadows**.
5. Compile and inspect **Diagnostics** in **Build results…**.
6. Open **Build → Inspect compiled map → Baked surfaces…**, click **Prepare**, then **Show** to inspect compiled receivers and texture opacity.
7. Click **Play built map** to inspect the shadow in the game.

| Setting off | Setting on |
| --- | --- |
| ![A grate casts an opaque baked shadow](images/brush-cutout-shadow-off.png) | ![Light passes through the same grate to form a patterned shadow](images/brush-cutout-shadow-on.png) |

Both views use the same brush geometry and texture.
The setting changes lighting. Geometry, sealing, visibility and collision stay unchanged.

## Material opacity

Use a static base texture with one of these material forms:

| Form | Required values | Baked blocking |
| --- | --- | --- |
| Cutout | `$alphatest 1`, `$translucent 0`, `$alpha 1` | Each sampled texel either blocks or passes light at the checked alpha-test cutoff. |
| Partial transparency | `$translucent 1`, `$alphatest 0`, `$alpha 1` | Each sampled alpha byte contributes coverage from clear (0) to fully blocking (255). |

Omitted `$translucent` and `$alphatest` default to zero; omitted `$alpha` defaults to one.
The same checked base-texture transform and clamp/repeat addressing apply to both forms.
Cutouts use the checked CS:S 8-bit alpha reference. An omitted or zero
`$alphatestreference` uses 0.7; explicit values must be finite from 0 to 1.
Terrain uses its base-grid texture coordinates. Painted terrain blend values do not control opacity.

Coverage adds across brush, terrain, brush-model and requested prop casters, up to full blocking.
For example, two crossings with alpha 64 and 128 leave 63/255 visibility.
A brush's separate entry and exit faces each contribute coverage, so two half-opaque faces can block completely.
With **Colored texture shadows** off, the texture's RGB does not tint transmitted light.

Planar face boundaries use [covered lightmap cells](compile-and-play.md#lightmap-boundary-sampling)
before origin clearance. Boundary samples use the covered area's centroid;
valid empty padding uses a clipped cell centered at the nearest face point.
Fully covered interior samples keep their grid points.

Surface samples stop their origin offset before nearby caster geometry.
This keeps thin gaps and close layers in the shadow path, even at transparent texels.
The same clearance check applies at rounded brush corners and overlapping
coplanar surfaces. Planar contacts try the native normal first, then can check
bounded directions outward from the source, based on real blocking planes,
within the same 0.5-unit radius and geometry checks. Separate layers still block
rays. Invalid sampling geometry or an exhausted origin search stops the build.

The setting applies to direct lights and styles, sun and sky, diffuse bounces,
ambient probes, detail and static-prop vertex lighting, and material-emission transport.
Enable **Bake static-prop vertex lighting** when those vertex receivers are needed.

## Colored texture shadows

Tint baked light through the supported translucent material's base RGB.

1. Apply the supported partial-transparency material described above.
2. Open **Build settings…** and choose **Direct LDR** or **Direct LDR + HDR**.
3. Enable **Brush texture shadows**, then **Colored texture shadows**.
4. Compile, then inspect the receiver lighting in **Baked surfaces…** or **Play built map**.

| Scalar shadows | Colored shadows |
| --- | --- |
| ![Red and blue translucent terrain casts gray shadows](images/texture-shadows-scalar.png) | ![The same terrain casts red and blue baked shadows](images/texture-shadows-colored.png) |

The option defaults off. It uses the same texture coordinates and adds coverage
separately for red, green and blue. White preserves scalar coverage; clear texels
stay clear, fully opaque texels stay opaque, and binary cutouts remain binary.
RGB uses the existing gamma 2.2 conversion and prepared nearest mip0 coverage.
The existing model requests and direct/indirect receiver scopes still apply.

## Cast from a stationary root brush model

1. Select an eligible unnamed, unparented `func_brush` in the current map.
2. Enable **Advanced properties** and set its finite **Origin (X Y Z)**.
3. Set **Shadows** to **Yes**.
4. Open **Build settings…**, choose **Direct LDR** or **Direct LDR + HDR**, and enable **Brush texture shadows**.
5. Compile and inspect **Diagnostics** in **Build results…**.

The compiler applies the same cutout or partial-transparency sampler at the model's admitted stationary initial pose to world and other-model receivers. Eligible requested models also [reflect their baked maps](compile-and-play.md#bounced-light), including admitted opaque, cutout, fractional and colored forms.

## Cast from a stationary child brush model

1. Open the child VMF as a normal map and select an eligible unnamed, unparented `func_brush`.
2. Enable **Advanced properties**, set its finite **Origin (X Y Z)**, and set **Shadows** to **Yes**. An existing supported origin brush may supply the effective pivot instead.
3. Apply a supported cutout or translucent material and save the child.
4. Open the parent map, open **Build settings…**, choose **Direct LDR** or **Direct LDR + HDR**, and enable **Brush texture shadows**.
5. Compile and inspect **Diagnostics** in **Build results…**.

Compilation consumes the effective origin and lowers the child's admitted initial pose before applying containing reference transforms. Each occurrence casts through its own transformed geometry and attached texture coordinates. The parent reference preview remains unavailable for child models.
Eligible **Shadows → Yes** child models also supply reflected light from their assembled baked maps.

## Shade another brush in the same child model

1. Open the child VMF and select the textured shadow brush and its receiving brushes.
2. Click **Tie to entity…**, choose `func_brush`, then click **Tie brushes**.
3. Use an eligible unnamed, unparented model with a finite origin or supported origin brush, and save the child.
4. In the parent map, open **Build settings…**, choose **Direct LDR** or **Direct LDR + HDR**, and enable **Brush texture shadows**.
5. Compile and inspect **Diagnostics** in **Build results…**.

Texture opacity affects only lit receivers in the same model when the global Shadows field is absent or zero. Only an eligible **Shadows → Yes** request extends casting into world or other-model lighting. Malformed Shadows values reject. The parent reference preview remains unavailable.

## Exact emission shadows

1. Set **Emission file** in **World settings…**.
2. Enable **Exact emission visibility**, then click **Apply properties**.
3. Keep **Brush texture shadows** enabled in **Build settings…** and compile in **Direct LDR** or **Direct LDR + HDR**.

Supported cutout, scalar and RGB fractional coverage shapes exact finite-area
emission shadows from world, detail, terrain and eligible stationary brush
models. Enable **Colored texture shadows** for RGB transmission. In **Build
details…**, **Emission visibility policy** reads **Exact byte coverage · native
axial / rational oblique integration**.

Each original source triangle plane selects the kernel automatically. Axial
planes keep certified native fragments and the analytic kernel; oblique planes
use exact rational domains and receiver-horizon clipping with bounded edge
integrals and certified arithmetic and angular enclosures. Original geometry,
kernel and shadow points stay unchanged.

Independent crossings add byte coverage with saturation per channel. Hull entry
and exit contribute separately; exactly tied projected events within one hull
use componentwise maximum. The shared prepared sampler, material transforms,
nearest mip0 clamp/repeat and strict segment endpoints remain unchanged.
Terrain uses its actual two-sided triangles and native shared-feature ownership;
unrelated coincident sheets remain independent. Masks do not create collision holes.

Uncertified positive-area nonbinary coplanar mask overlaps and shared native
terrain-edge events in coplanar shadow charts stop the build without sampled fallback.
Existing geometry certificates and work, memory and error caps remain.
See [material emission](material-emission.md#exact-brush-terrain-and-prop-shadows) for the full scope.

## Limits

- World and `func_detail` brush and terrain surfaces are supported. Terrain sheets do not seal the map or become runtime brush-model terrain.
- The bake samples mip 0 with nearest filtering. Game rendering can filter the texture differently.
- **Baked surfaces…** displays these plain alpha materials with mip-0 nearest sampling and their checked cutoff or fractional alpha. Translucent display sorts whole batches by depth; intersecting surfaces can sort differently from the game.
- Without an explicit eligible **Shadows → Yes** request, root and child brush-model texture shadows stay within that model's own lit receivers. A model without an applicable baked receiver scope fails.
- Reflected brush-model sources require that same eligible stationary request. Moving, parented and unrequested brush models do not become reflected sources. Admitted VHV static props use the separate [Reflect light from static props](static-props.md#reflect-light-from-static-props) setting; other MDL source families remain unsupported.
- Requested root and child texture-shadow models require **Brush texture shadows** in a lit mode. Fullbright and unsupported materials fail explicitly, including source-material errors outside the compile region.
- **Colored texture shadows** requires a lit mode and **Brush texture shadows**. Invalid combinations reject. Disable it before disabling **Brush texture shadows** or switching to **Fullbright**.
- Colored transport uses HammeRR's additive RGB coverage policy, without native VRAD or physical absorption parity. Tied corner planes can conservatively combine their channel coverage.
- Colored shadows require ordinary LDR color textures. Normal-map, HDR, procedural and render-target textures are unsupported.
- Only the supported plain `LightmappedGeneric` forms above are admitted. Authored `$alpha` values other than one, additive effects, vertex opacity, blend shaders and special compile contents are unsupported.
- Materials need a base texture, frame zero and checked transform values. Animated textures, proxies, conditional blocks and other unsupported parameters reject. The VTF must have one frame, face and depth slice.
- The original material and its scalar Patch include/edit chain must be unambiguous. Duplicate fields or Patch sections, unquoted conditional selectors and animated blocks stop the build before alpha decoding.
- Unsupported materials, transforms or required assets stop the build.

See [static-prop mesh shadows](prop-shadows.md) for model casters.

<!-- page-nav -->

---

[← Static-prop shadows](prop-shadows.md) · [Manual](README.md) · [HDR exposure →](hdr-exposure.md)
