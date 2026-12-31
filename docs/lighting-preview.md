[← Manual](README.md)

# Authored lighting preview

Compare LDR and HDR point, spot and sun lighting before a build.
For child lights, [refresh and enable Instance contents](instance-contents.md#show-surfaces-and-lights).
Visible placements share the parent light limits.

1. Use **Place entity** to add `light`, `light_spot` or `light_environment`.
2. Set the light color, brightness and direction.
3. Choose **Textured** in the viewport header, then open **Overlays**.
4. Under **Lighting**, enable **Map lights**.
5. Set **Channel** to **LDR** or **HDR**. The default is **LDR**.
6. Enable **Include sky ambient** to include light from the sky.
7. Set **Quality** to **Detail** for shadows, one diffuse bounce and normal maps.
8. In Legacy display, set **Exposure EV** from −8 to 8. For HDR scene display,
   use **Fog preview… → Scene display → Scene exposure EV**, then click
   **Apply scene display**.
9. Under **Surfaces**, set **Material time** in seconds to sample light patterns.

| LDR | HDR |
| --- | --- |
| ![Warm light on the left and blue on the right](images/authored-lighting-ldr.png) | ![HDR overrides put blue on the left and warm light on the right](images/authored-lighting-hdr.png) |

**Fast** lights vertices. Light can pass through walls or miss small surfaces.
**Detail** casts hard shadows from opaque surfaces. Sun and sky rays must
hit a sky face first. A gap to the void gives no sky light.

![A pillar and a crate cast hard shadows beside a green doorway](images/lighting-shadows.png)

HDR uses the compiler's `_lightHDR`, `_ambientHDR`, `_lightscaleHDR` and `_AmbientScaleHDR` rules.
Absent HDR colors and supported negative-RGB sentinels inherit the compiler's corresponding values; HDR gains still apply.
The selected channel remains visible when the preview is off.

In Legacy display, **Exposure EV** scales linear lighting before the editor's
Reinhard tone map; **Sky EV** controls the sky separately.
In an active HDR pane, **Scene exposure EV** controls all enabled scene
contributors after linear fog and translucency. The component exposure controls
show **Legacy EV** and retain their inactive values for Legacy panes.
The note gives the active HDR exposure and its **Scene display** controls.
Orthographic and diagnostic panes keep their component exposures, even when
another pane uses HDR.
**Channel** and **Sky channel** still select their content independently.
These preview settings are temporary and do not edit the map or saved preview defaults.
Use **Reload material assets** after changing materials.

## Render in CS:S

Use the game to see the compiled lighting, sky, reflections and tone mapping.

> [!NOTE]
> This command needs Linux, a signed-in Steam client and the
> [native capture runtime](reflections.md). It starts a private CS:S client.
> It does not install the BSP in the game.

1. Provide a clear Terrorist spawn. Compile with **Direct LDR** or **Direct LDR + HDR**.
   For the BSP name before `.bsp`, use 1–80 lowercase ASCII letters, digits,
   underscores or hyphens. Do not start with a hyphen.
2. Choose **Perspective**. Put the camera in open space.
3. Under **Overlays → Lighting**, set **Channel** to a baked channel.
4. Choose **Build → Render in CS:S…**. Click **Render**.
5. Keep the map, camera, content and channel unchanged until the image appears.
   Click **Close** to cancel.

| LDR in CS:S | HDR in CS:S |
| --- | --- |
| ![An orange lamp lights the pillar beside a view into a 3D sky](images/native-camera-ldr.png) | ![The lamp uses its blue HDR setting in the same view](images/native-camera-hdr.png) |

The 1280 × 720 image shows the game after startup. It does not use the
editor exposure, material clock or preview switches. CS:S rounds the
horizontal field of view to whole degrees at 4:3. Keep the vertical angle
of view at or below 73.74° and pitch within ±89°.
Maps with scripts, console commands or packed configuration files can block rendering.

## Live preview limits

- Detail estimates sky light and one diffuse bounce with 16 rays per sample.
  It samples flat faces on a 32-unit grid and terrain and models at vertices.
  The limits are 262,144 shadow triangles and 524,288 samples.
- Detail omits soft shadows, transparent and cutout shadows, entity shadow
  flags, miniature sky geometry and light cast by glowing materials.
- Supported [material glow](material-emission.md#preview-surface-glow) remains visible on the source surface.
- Malformed requested HDR fields exclude that light with its entity ID and reason; they do not select LDR. Literal ambient fields are ignored when **Include sky ambient** is off.
- Unresolved light-value parameters exclude that light in either channel, including HDR and ambient tokens when **Include sky ambient** is off. Other valid lamps remain available.
- Use up to 32 visible lights, including one sun.
- A prepared `light_environment` can have up to 4,096 properties, including outputs.
- If a spotlight cone collapses at BSP precision, widen it or increase the
  difference between the inner and outer angles.
- Point and spot lights use their initial switch state and sample patterns
  at 10 Hz. Use Normal for the sun. The editor does not run game inputs
  or move lights with parents.
- Supported opaque brush faces, terrain and authored model meshes receive either channel.
- Two-base terrain needs both exact declared static single-frame 2D color textures in RGB888, BGR888, RGBA8888, BGRA8888 or DXT1/3/5 format, with repeat sampling. `%tooltexture` cannot replace either base.
- Single- and two-base terrain support [normal-map preview](normal-maps.md) in **Detail** quality. Enable **Normal maps** for bumped two-base materials.
- Supported [static detail layers and base transforms](textures.md#preview-static-material-layers) act before lighting. Other material transforms, proxies, transparency and alpha tests remain unavailable.
- Supported [model highlights](normal-maps.md#preview-model-highlights) use direct lights in **Detail**. Sky ambient adds diffuse light only.
- Excluded receivers keep their ordinary display and report a reason.
- Exceeding the light or radiance budget disables the preview with an error.
- The live preview uses manual exposure. Use **Render in CS:S…** for the game result.

See [normal maps](normal-maps.md), [models](models.md#preview-authored-lighting) and [terrain](terrain.md#preview-authored-lighting).

<!-- page-nav -->

---

[← Normal-map preview](normal-maps.md) · [Manual](README.md) · [Fog preview →](fog.md)
