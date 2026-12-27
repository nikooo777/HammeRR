[← Manual](README.md)

# Static props

Compile static scenery models with visibility, collision options and lighting.

## Place and build

1. Use **Place entity** to place `prop_static`.
2. Click **Browse…** beside **World Model**.
3. Choose a compatible static model, then click **Use model**.
4. Set **Position**, **Rotation** and **Skin**.
5. Compile and inspect **Static props**, **Model assets**, **Leaf references** and **Diagnostics**.

![A static barrel beside brush-built crates in the compiled courtyard](images/showcase-native-arch.png)

Use **Not Solid**, **Use Bounding Box** or **Use VPhysics** under **Collisions**, as supported.
VPhysics needs compatible model collision data from a matching `.phy` file.
**Use Bounding Box** encloses the rotated model bounds in a box aligned
with the world axes. Use [Check map…](map-tools.md#spawn-clearance) to find
boxes that block a team spawn.
The **Physics bodies** setting controls compiled brush and terrain bodies separately.

For visibility, the compiler reads the model's `.mdl` and matching `.vvd`.
It includes each open leaf that touches the convex hull of any mesh in the
placed model. Gaps between separate meshes can stay empty. A hollow or curved
mesh can still include empty space inside its hull. Collision settings do
not change this calculation.

## Cast exact emission shadows

Use supported opaque, cutout or translucent prop triangles to attenuate [material emission](material-emission.md#exact-brush-terrain-and-prop-shadows).

1. Leave **Disable Shadows** disabled on the prop.
2. Open **World settings…** and set **Emission file**.
3. Enable **Exact emission visibility**, then click **Apply properties**.
4. Open **Build settings…** and choose **Direct LDR** or **Direct LDR + HDR**. For RGB transmission, enable **Brush texture shadows** and **Colored texture shadows**.
5. Compile.
6. Open **Build results…**. **Emission visibility policy** reads **Exact byte coverage · native and rational integration**. Check **Diagnostics** and the separate conversion and numerical bounds.

Shadows use actual triangles from body 0 and LOD 0 with the selected **Skin**
and compiled pose, including supported referenced props. Materials require plain
opaque **VertexLitGeneric** or supported **Patch** chains. Supported static
cutout or translucent **VertexLitGeneric** and **UnlitGeneric** materials also qualify,
using their prepared scalar/RGB coverage, checked transforms, nearest mip0
clamp/repeat and cutout alpha reference. Their original model
must request texture shadows with `$casttextureshadows`; exact mode reports an
error if that prerequisite is absent. It never turns settings or model flags on.
The actual two-sided mesh triangles cast the shadow. Independent primitive
crossings add byte coverage with saturation per channel; gamma 2.2 RGB conversion
and strict segment endpoints stay unchanged. Exact mode checks the original model
and material inputs. Missing or unsupported materials, zero-area triangles and
uncertified positive-area nonbinary coplanar mask overlaps stop the build.
Existing geometry, work, memory and error limits remain, with no sampled
fallback. The previous BSP stays intact.

The emitting source triangle's original plane selects its kernel automatically:
axial planes keep certified native fragments and analytic integration; oblique
planes use exact rational domains, receiver-horizon clipping and bounded edge
integrals with certified arithmetic and angular enclosures. Original source
geometry, kernel and shadow points stay unchanged. **Build results…** reports
both cell counts, raw rational work and
separate native conversion, rational numerical and combined bounds. The
[source and receiver error limits](material-emission.md#exact-brush-terrain-and-prop-shadows)
apply before source colour and brightness; legacy native arithmetic and final
lighting scaling remain outside those bounds.

**Disable Shadows** removes that prop's shadow geometry. Disabling receiver self
shadows omits only that receiving prop's own triangles. Other props, world and
terrain still block light. Static props cannot emit intrinsic material light.

## Pack static prop assets

1. Enable **Pack static prop assets** in **Build settings…**.
2. Compile.
3. Check **Static-prop assets** and diagnostics in **Build results…**.

Packing includes the checked model companions and supported material dependencies.
Unsupported materials or missing required assets stop publication.
Supported `Patch` materials can inherit through up to eight include edges,
with at most one `$basetexture` `insert` or `replace` block per Patch. Packing retains
every original material and declared texture, including overridden textures.
Deeper edits win within the same edit type; replacements apply after all inserts.

## Bake vertex lighting

Bake a static style-0 base while supported point/spot switching and patterns
remain runtime lighting in the game.

1. Choose **Direct LDR** or **Direct LDR + HDR**.
2. Enable **Bake static-prop vertex lighting**.
3. Choose direct lighting or one to four diffuse bounces.
4. Compile, then inspect **Static-prop vertex lighting** and **Prop vertex lighting bytes**.
5. Use **Run map** to see supported light switching and patterns in the game.

Reflected reception uses the preceding lighting pass from world, terrain and
eligible stationary **Shadows → Yes** root or assembled-child brush models.
The existing zero-to-four bounce depth and independent LDR/HDR channels apply.
VHV stores only the static style-0 base. The game adds supported point/spot
switching and patterns as runtime direct lighting.
Enable [Bounce switchable lights onto models](compile-and-play.md#bounce-switchable-lights-onto-models)
to add reflected light from opaque map surfaces in CS:S. The editor's baked
preview and the stored vertex colors stay static.

Vertex lighting requires a stricter model/material subset than ordinary prop placement.
Unsupported model or material effects stop the build.
Cutout receivers accept the same base texture edits and material keys as packing.
Every hardware vertex keeps its lighting colors; receiver textures are read only
when shadow casting, packing or enabled reflected sources need them.
Use [baked prop inspection](baked-prop-vertices.md) to read the emitted samples.

## Bake prop lightmaps

Use a per-texel lightmap (PPL) for finer shadows on a static prop with widely
spaced vertices. Each requested placement gets its own lightmap and full mip chain.

1. Select the `prop_static`. In **Inspector**, set **Bake lightmap** to **On**.
2. Set **Lightmap width** and **Lightmap height**. Choose a power of two from
   4 through 512 for each dimension, such as 64 × 32.
3. In **Build settings…**, choose **Direct LDR** or **Direct LDR + HDR**.
   Enable **Bake static-prop vertex lighting**.
4. For different LDR and HDR images, enable **Pack static prop assets**.
   All static props in the build must support [packing](#pack-static-prop-assets).
5. Compile. Open **Build → Inspect compiled map → Baked prop vertices…**.
   Check the image size, mip count and packed path for each lightmap.
6. Choose **Run map** to see the lightmaps in CS:S. The editor previews
   vertex colors (VHV) only.

Use static lights and an opaque, single-sided `VertexLitGeneric` model with
one level of detail. Use nonoverlapping UVs in [0, 1] without texture transforms.
Switchable lights, patterns or a lightmap component above `2^2.2` (about 4.59
in linear RGB) stop the build.

### Different LDR and HDR images

CS:S reads one lightmap per compiled prop. For LDR alone or identical encoded
images, HammeRR writes one record. For different images, it packs two skins
in the same BSP. The game draws the skin for the active lighting mode.
The placement has one collision owner and contributes to baked lighting once.

- Use one body part, one variant, one skin and one material with a single
  base texture. Use skin 0. Disable fading and DX level restrictions.
- Each pair needs one extra compiled prop record. Repeated placements share
  the generated model. Each placement must touch 1 to 128 leaves.
- Allow up to 1,024 baked records. For paired builds, the sum of BSP leaves
  and all compiled static prop records must be at most 4,096.

## Reflect light from static props

Use eligible vertex-lit static props as reflected style-0 light sources.

1. Open **Build settings…** and choose **Direct LDR** or **Direct LDR + HDR**.
2. Enable **Bake static-prop vertex lighting**.
3. Enable **Reflect light from static props**.
4. Choose **Direct only** or one to four diffuse bounces under **Indirect light**.
5. Compile, then check **Reflected static-prop sources** in **Build results…**.

Sources use their actual root-LOD triangles, selected skin and UVs, and generated
vertex colors. Source counts include each admitted placed occurrence once.
Maps and vertex receivers use the chosen bounce depth together. Ambient and
details sample final output. LDR and HDR remain independent.

The option defaults off and requires both prerequisites. Turn it off before
disabling vertex lighting or choosing **Fullbright**; invalid changes keep the
previous settings. Eligible sources may have **Disable Shadows** enabled, and
receiver self-shadow choices remain effective.

Only admitted opaque or strict binary-cutout vertex-lighting materials qualify.
Missing source reflectivity, required textures or unsupported material effects
stop the build. A prop with **Disable Vertex lighting** enabled is not a source.
Props reflect only style 0. Intrinsic prop emission, arbitrary model shaders
and animated sources remain unsupported.

## Visibility and lighting options

Set fade distances, fade scale and DX-level range in **Advanced properties**.
Use **Disable Shadows**, **Disable Vertex lighting** and supported self-shadow or normal controls as required.
Keep defaults unless the intended game behavior needs a change.

## Native lighting origin

Set **Lighting Origin** to a named eligible point entity for supported native lighting-origin control.
Referenced assemblies apply their name-fixup rules before resolving that target.
Missing or ambiguous required targets fail explicitly.

## Ignore receiver normals

Use **Ignore surface normal for computing vertex lighting** only for the supported vertex-lighting path.
This changes receiver weighting, not shadow geometry or source normals.

## Props in referenced assemblies

Supported child static props compile with transformed positions, angles, skins and checked names.
Inspect **Instance contents…** before building. Child source files must remain available.

## Limits

- Models must be built as static props, with supported companion files and body 0.
- Static props cannot have a parent or fire outputs. Use a runtime prop for these features.
- Keep one value per prop setting. Keys such as `modelscale` and `ModelScale`
  count as duplicates. Use **Check map…** to find them.
- Static props retain unit scale, white tint and normal render-mode restrictions.
- At least one mesh hull must touch an open world leaf.
- Packing does not change vertex lighting or shadow settings.
- Packed chains must end at `VertexLitGeneric` with one lowercase `$basetexture` path.
  Opaque materials can add `$reflectivity`. Cutouts require `$alphatest 1`.
- Cutouts can add `$nocull` or `$nodecal` (0 or 1), `$model 1` and
  `$alphatestreference` (0 to 1). Zero or no reference uses 0.7.
  The cutoff is the integer part of the reference times 255. The default is 178.
- Other packing parameters and proxies remain unsupported.
- Cutout vertex lighting is experimental.
- Missing or unsupported required data fails rather than substituting another asset.
- Sampled textures must meet the [native texture limits](textures.md#native-texture-files).

<!-- page-nav -->

---

[← Water and slime](water.md) · [Manual](README.md) · [Static-prop shadows →](prop-shadows.md)
