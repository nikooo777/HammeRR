[← Manual](README.md)

# Water and slime

Create horizontal world-liquid volumes with native depth, inward surfaces and optional fluid physics.

## Create a pool

1. Draw the water volume inside a sealed room. Keep it as a world brush.
2. In object mode, apply `tools/toolsnodraw` to the brush.
3. Click **Faces** in the toolbar.
4. Apply a water material to the horizontal top face.
5. Open **Build settings…**.
6. Choose **Physics bodies → CS:S engine physics** for floating physics objects.
7. Compile, then inspect **Build results… → Diagnostics**.
8. Play the built map to inspect reflection, refraction and the underwater view.

![A compiled pool with native reflection and refraction](images/showcase-native-water.png)

The material's `$bottommaterial` names its below-water surface material, not the solid pool floor.
A missing declaration reports a one-sided surface. An unreadable named material stops the build.
Use [Water transition](overlays.md#place-a-water-transition) to add a projected material along the pool edge.

| Above water | Below water |
| --- | --- |
| ![Native water reflection and refraction](images/water-native-close.png) | ![The pool viewed underwater](images/water-native-underwater.png) |

## Preview water reflections and refraction

1. Create one rectangular world pool with five `tools/toolsnodraw` sides.
2. Apply a static `Water` material to the top with `%compilewater 1`,
   `$abovewater 1` and `$forceexpensive 1`. Set `$refracttexture` to
   `_rt_WaterRefraction`, `$reflecttexture` to `_rt_WaterReflection` and
   `$refractamount` to the distortion scale. Use `$reflecttint [0 0 0]`
   for refraction alone.
3. Use the same static RGBA or BGRA normal for `$normalmap` and `%tooltexture`.
   Try `nature/water_coast01_normal`. Keep the bump transform at identity.
   Set `$fogenable 1`, fog start and end, and fog RGB with channels 0 or 1.
   Set `$bottommaterial` to a mounted `Water` material with `$abovewater 0`.
4. For planar reflections, use an RGB tint with channels 0 or 1, set
   `$reflectamount` and `$reflectentities 0`, and build an opaque ceiling over
   the room. The ceiling must cover the full mirrored view.
5. Choose **Perspective** and **Textured**. Turn off **Overlays → Tool textures**.
6. Look down into the pool from above. Move the camera to see the water distort
   the submerged and reflected surfaces. Use **Reload material assets** after asset edits.

For a pool in a child map, load the references and enable **Instance contents**.
Use one pool across the parent and its visible references.

The preview uses Legacy display and fixed shading. Submerged geometry requires
plain opaque `LightmappedGeneric` world or `func_detail` brush faces. Planar
reflections use the same surface limits above the water. HDR, underwater views,
animated water, terrain, sky reflections and world fog remain unavailable in
this preview. Compile and play for the wider native effects.

## Create a slime pool

1. Draw the volume inside a sealed room. Keep it as a world brush.
2. Apply `tools/toolsnodraw` to the brush.
3. Click **Faces** in the toolbar.
4. Apply a supported opaque slime material to the horizontal top face.
5. Choose **Physics bodies → CS:S engine physics** in **Build settings…** for floating physics objects.
6. Compile and inspect **Build results… → Diagnostics**.

![A compiled opaque slime volume in CS:S](images/slime-native.png)

The material must declare `%compileslime 1` and name itself in `$bottommaterial`. For example, `slime/pool` requires `$bottommaterial slime/pool`.

Slime keeps its own native contents and uses the same material on both sides of every exposed liquid face.
Static scalar `LightmappedGeneric`, `UnlitGeneric` and scalar `Patch` chains are supported with neutral opacity settings.
Every slime material must explicitly name itself in `$bottommaterial` for native below-view lookup. Use the material name without `materials/`, `.vmt`, extra whitespace or alternate path spelling; letter case may differ. A Patch must name the applied top material, not its include parent.
Keep alpha at one and additive, translucent and vertex-alpha effects off. Conditional, proxy and animated blocks are unsupported.
The material keeps its lighting and opaque envmap effects; Water-shader reflection and refraction are unavailable.
Enable **Pack liquid assets** for the supported static subset described below. Other slime material assets must remain mounted.

## Inspect water material dependencies

1. Select the material in **Browse materials…**.
2. Click **Source…**.
3. Read **Water dependencies** and its state.
4. Inspect compiler materials, runtime materials, files and unsupported settings.
5. Use **Refresh** after changes.

**Supported static inventory** describes supported dependencies. Other states explain incomplete or unsupported inventories.
Inspection does not pack assets.

## Pack static liquid assets

1. Use a supported static Water declaration or opaque slime material and dependencies.
2. Enable **Pack liquid assets** in **Build settings…**.
3. Compile and inspect **Liquid assets** in **Build results…**.

Packing supports a checked static subset, not every animated stock Water shader.
Static envmaps require matching supported LDR and HDR cubemap files. Unsupported dependencies fail explicitly.

Slime packing supports static opaque `LightmappedGeneric`, `UnlitGeneric` and unambiguous scalar `Patch` chains with `%compileslime 1`, an explicit `$basetexture` and the exact native self-bottom declaration. It includes every original material and declared `$basetexture`, `$bumpmap` and `%tooltexture` VTF, including textures overridden by a Patch. These textures must be supported static one-frame 2D VTFs, version 7.0–7.4, with depth one and `first_frame 0`.
Neutral opacity settings, `$surfaceprop`, `%keywords`, static fog/color controls, UV transforms and authored `$reflectivity` are admitted. Fog switches and `%notooltexture` use literal `0` or `1`; fog distances must be finite. Colors and reflectivity use normalized square-bracket RGB triples. UV transforms use the supported center/scale/rotate/translate syntax with finite components within ±1024 and no repeated operations. A named static `$envmap` also packs its original LDR and HDR cube files, including declarations overridden by a Patch. Both cubes require the existing VTF 7.4 layout with seven stored square faces, `first_frame 0` and matching width, height and mip count; the HDR sibling must use the supported HDR format. Effective `$envmapframe` must be absent or zero. Missing cube siblings, other parameters, detail textures, additional material references and effects stop packing. A Patch chain cannot edit the same key in multiple materials. Missing dependencies and unsupported texture layouts stop publication without replacing the previous BSP.

Assets outside the packed closure must remain mounted in the game.

## Generate liquid reflections

1. Use a supported static Water surface or opaque slime material with an explicit `$envmap env_cubemap`.
2. Add `env_cubemap` samples. Use [reflection bindings](reflections.md) for manual face choices; other faces use automatic choices.
3. Open **Build settings…**.
4. Choose **Build lighting → Direct LDR + HDR**.
5. Enable **Generate reflections** and **Pack liquid assets**.
6. Click **Compile**, then inspect the reflection and liquid results in **Build results…**.

The build packs both captured cube channels and the original material dependencies.
Steam must be running. Original inputs must remain unchanged until the build finishes.
Without paired capture, runtime `env_cubemap` liquid packing fails explicitly.
Water bottom and underwater-overlay dependencies must use explicit named static LDR/HDR envmaps throughout their graphs. Runtime dependencies below the applied surface material, omitted Water envmaps and material cycles remain unsupported. Water materials with runtime envmaps require an absent or zero `$envmapframe`; their scalar Patch chains cannot edit a key in multiple materials. The build retains every original declared resource, including textures and named cube pairs overridden by a Patch.

## Set current and damping

1. To set the whole map, open **Map → World settings…**.
   To change one pool, select its world brush and open **Map → Pool settings…**.
2. Set **Liquid current** along world **X**, **Y** and **Z** in units per second.
   The maximum speed is 128. The default is zero.
3. Set **Liquid pressure damping** from 0 to 0.01. The default is 0.01.
4. Click **Apply properties** or **Apply pool settings**.
5. Compile with **CS:S engine physics**.

These settings affect floating physics objects. They do not push players.
Each field inherits its world value until you edit it. Zero is an explicit
value. Click **Remove override** beside a field to inherit it again.

For a pool made of joined brushes with the same liquid, level and surface
material, use the same effective values on each brush. Separate pools can
use different values even if they have the same level and material.

## Stationary invisible water

1. Draw an axis-aligned box in dry open space, separated from other geometry.
2. Apply `tools/toolsnodraw` to every face.
3. Use **Tie to entity…**. Enter `func_water_analog` or the legacy class `func_water`.
4. Click **Tie brushes**.
5. Compile with **CS:S engine physics**.

Use at most two boxes in the build, including [instances](instances.md#include-an-invisible-water-box).
Keep rotation, start position and flags at zero. Use `StartPosition` for
`func_water_analog` and `spawnpos` for `func_water`.
You can include structural water or slime in the same map. Leave a gap
between each invisible box and all other geometry, including pools.
For a [regional build](compile-regions.md), include the pivot. Keep one box.
You can cut the sides and bottom. Keep the original top for buoyancy.
World current and damping apply only to structural pools. Keep at least
one such pool in the build if you set either value. The invisible boxes
use their own native controllers.
Movement, parenting and rendered surfaces are unsupported.

## Limits

- Structural world water and slime need a visible horizontal top in the VMF.
  A [compile region](compile-regions.md#include-terrain-and-liquids) can cut
  the sides, floor and ceiling. Set the ceiling above or below the surface.
  A submerged region keeps the original level for fog and buoyancy.
  Use separate or overlapping boxes to cut one pool. Each part needs open
  liquid space. Keep each [overlay or water transition](overlays.md)
  on exposed faces. It can cross a seam but cannot cross a gap.
- For a sloping bank, keep the top flat and make the pool narrower at the
  bottom. Apply a Water material with a `$bottommaterial` to the bank.
  The dry side uses the applied material. The wet side uses its bottom
  material. This also works on vertical sides and flat bottoms.
- Fog and reflections use the horizontal water level. Sloped upper surfaces
  and detail or model liquids remain unsupported.
- Water-shader slime, non-neutral opacity, conditional/proxy blocks, missing or different slime below-view materials and mixed WATER/SLIME contents in one brush are unsupported.
- Connected compatible liquids share depth metadata. Conflicting overlapping liquids fail.
- Other water materials keep their editor appearance and report unavailable preview effects.
- Invalid controls, missing required assets and exceeded geometry budgets fail without replacing the previous BSP.
- Sampled textures must meet the [native texture limits](textures.md#native-texture-files).

<!-- page-nav -->

---

[← Physics](physics.md) · [Manual](README.md) · [Static props →](static-props.md)
