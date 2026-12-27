[← Manual](README.md)

# Water and slime

Use a world pool for fog, depth and buoyancy. Use a water box for motion.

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

Use an opaque `LightmappedGeneric`, `UnlitGeneric` or scalar `Patch` material.
Slime uses the same material on both sides of each exposed face.

- Set `%compileslime 1`. For one material, set `$bottommaterial` to its
  own name, such as `slime/pool`. Omit `materials/` and `.vmt`.
- To change fog below the surface, use a separate opaque `$bottommaterial`.
  Use `%compilewater 1`, a base texture and explicit fog settings on that
  material. Omit nested bottom references. Try `nature/toxicslime002a_dx70`
  on the pool. CS:S reads fog from its `_beneath` material.
- Keep alpha at one. Disable additive, translucent and vertex-alpha effects.
  Conditional blocks, proxies and animation are unsupported.
- Use the material's own lighting and envmap. Water-shader reflection and
  refraction are unavailable.

## Inspect water material dependencies

1. Select the material in **Browse materials…**.
2. Click **Source…**.
3. Read **Water dependencies** and its state.
4. Inspect compiler materials, runtime materials, files and unsupported settings.
5. Use **Refresh** after changes.

**Supported static inventory** describes supported dependencies. Other states explain incomplete or unsupported inventories.
Inspection does not pack assets.

## Pack static liquid assets

1. For structural pools, use a supported Water shader or opaque slime.
   For water boxes and brush models, use static generic materials.
2. Enable **Pack liquid assets** in **Build settings…**.
3. Compile and inspect **Liquid assets** in **Build results…**.

Each named envmap needs matching LDR and HDR cubemaps. Use VTF 7.4 with
seven stored square faces, the same dimensions and mip count, and frame zero.
Use a supported HDR format for the HDR file. Omit `$envmapframe` or set it to zero.

### Opaque slime

Set `$basetexture`. The compiler packs each source material and its
`$basetexture`, `$bumpmap`, `$detail`, `%tooltexture` and envmap files.
It keeps the originals even when a Patch replaces them.
Edit each key only once in a Patch chain.

- Use single-frame 2D VTFs, version 7.0–7.4, depth 1 and `first_frame 0`.
- For `$detail`, use blend mode 0 (modulate) or 1 (add). Set
  `$detailblendfactor` to 0–1 and `$detailscale` to 1/1024–1024 if needed.
  Omit `$detailframe` or set it to zero. Only `LightmappedGeneric` accepts
  `$detailtint`. SSBump detail textures are unsupported.
- Use `[r g b]` values from 0 to 1 for colors, tint and `$reflectivity`.
  Use finite fog distances and `0` or `1` for fog switches and `%notooltexture`.
  You can keep `$surfaceprop` and `%keywords`.
- Use each UV operation once at most. Keep center, scale, rotation and
  translation values within ±1024.

Missing files and unsupported effects stop the build. The previous BSP stays
intact. Keep assets outside the package mounted in the game.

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

## Push players

1. Select 1 to 16 world water or slime brushes.
2. Open **Map → Create player current…**.
3. Set **Speed (HU/s)** to a whole number from 1 to 128.
4. Set **World yaw (°)** from −360 to 360. Use 0 for +X or 90 for +Y.
5. Click **Create player current**.

One player-only `trigger_push` copies the brush shapes. The push starts
on contact. Its strength does not depend on water depth. Separate triggers can add their speeds.
If you change the pool shape, edit the trigger too. Undo removes the
new trigger and leaves the pool intact.

## Water boxes

1. Draw one axis-aligned box. Apply `tools/toolsnodraw` to all six faces.
2. For visible water, apply `nature/water_movingplane` to the top only.
   Keep the stock assets mounted. Use **Generate reflections** with
   [cubemap samples](reflections.md) for map reflections.
3. Click **Tie to entity…**. Choose `func_water_analog` and click **Tie brushes**.
4. Keep the origin, zero angles and zero flags. For motion, set the
   [properties](entities.md) below. Leave all three motion fields absent
   for stationary water.
5. Compile with **CS:S engine physics**.

| Field | Example | Effect |
| --- | --- | --- |
| `movedir` | `-90 0 0` | Move up. Use pitch, yaw and roll. |
| `movedistance` | `96` | Travel 96 units from closed to open. |
| `speed` | `24` | Move 24 units per second. |
| `StartPosition` | `0.5` | Start halfway. The drawn box is the starting position. The default is 0. |

Give the mover a name. In [Connections…](entities.md#connections), send
`Open`, `Close`, `SetPosition` (0 to 1) or `SetSpeed` (positive).
Use `OnFullyOpen` and `OnFullyClosed` for endpoint actions.
The compiler checks direct inputs and `!activator` through `logic_relay`
triggers. This includes `OnTrigger` saved as a property. Load the game
FGD so the compiler also recognizes game-specific output properties.
Keep scripted inputs within the same limits.

Leave a gap around the complete travel bounds, including other water paths,
brushes and terrain. Each box uses an inline model and its own controller.
World current and damping do not apply. Keep legacy `func_water` stationary
with `spawnpos 0`. Do not send it motion inputs. See [instances](instances.md#include-a-water-box) and
[regional builds](compile-regions.md#include-terrain-and-liquids).

For a custom visible top, use a culled `LightmappedGeneric` or `UnlitGeneric`
pair. Give both materials `%compilewater 1` and a base texture. Set
`$abovewater 1` on the top. Point its `$bottommaterial` to the lower material
with `$abovewater 0`. Use static textures for **Pack liquid assets**.
The moving surface has no world fog or planar refraction.

## Inclined liquids

1. Shape the brush. Tilt the top as needed.
2. For slime, use a single-sided opaque material such as `dev/dev_slime`.
   For water, use a material with `%compilewater 1` and `%compilenodraw 1`
   on a hidden face. Use ordinary materials on visible faces.
3. Click **Tie to entity…**. Choose `func_detail` and click **Tie brushes**.

The player enters liquid inside the brush. Detail brushes do not split
world leaves. They have no pool depth, fog or buoyancy. For a visible
brush model, use `func_brush` with one liquid type and no dry brushes.
Use an opaque generic material without a separate bottom. The model draws
outward faces. It does not make a swimming volume.

## Limits

- Structural world water and slime need a visible horizontal top in the VMF.
  A [compile region](compile-regions.md#include-terrain-and-liquids) can cut
  the sides, floor and ceiling. Set the ceiling above or below the surface.
  A submerged region keeps the original level for fog and buoyancy.
  Use separate or overlapping boxes to cut one pool. Each part needs open
  liquid space. Keep each [overlay or water transition](overlays.md)
  on exposed faces. It can cross a seam but cannot cross a gap.
- A bank can slope in either direction. Apply a Water material with a
  `$bottommaterial`. The wet side uses the lower material. Keep the pool
  top level. CS:S stores one height for world fog and view clipping.
- Keep water and slime in separate brushes. Structural slime uses opaque
  generic materials. Water-shader slime and animated slime are unsupported.
- Connected compatible liquids share depth metadata. Conflicting overlapping liquids fail.
- Other water materials keep their editor appearance and report unavailable preview effects.
- Invalid controls, missing required assets and exceeded geometry budgets fail without replacing the previous BSP.
- Sampled textures must meet the [native texture limits](textures.md#native-texture-files).

<!-- page-nav -->

---

[← Physics](physics.md) · [Manual](README.md) · [Static props →](static-props.md)
