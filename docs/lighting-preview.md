[← Manual](README.md)

# Authored lighting preview

Compare LDR and HDR point, spot and sun lighting before a build.
For child lights, [refresh and enable Instance contents](instance-contents.md#show-surfaces-and-lights).
Visible placements share the parent light limits.

1. Use **Place entity** to add `light`, `light_spot` or `light_environment`.
2. Set the light color, brightness and direction.
3. Choose **Textured** in the viewport header, then open **Overlays**.
4. Under **Lighting**, enable **Unshadowed authored lighting**.
5. Set **Channel** to **LDR** or **HDR**. The default is **LDR**.
6. Enable **Include sky ambient** to add constant, unoccluded ambient light from the eligible sun.
7. Set **Quality** to **Detail · per-fragment** for small light pools and normal maps.
8. In Legacy display, set **Exposure EV** from −8 to 8. For HDR scene display,
   use **Fog preview… → Scene display → Scene exposure EV**, then click
   **Apply scene display**.
9. Check which lights and surfaces are included or excluded.

| LDR | HDR |
| --- | --- |
| ![Warm light on the left and blue on the right](images/authored-lighting-ldr.png) | ![HDR overrides put blue on the left and warm light on the right](images/authored-lighting-hdr.png) |

**Fast · vertex** quality evaluates vertices. It can miss light pools between vertices.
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

## Limits

- No baked material emission, shadows, bounce, styles, animation or sky visibility test. Lights can shine through walls.
- Supported [material glow](material-emission.md#preview-surface-glow) remains visible on the source surface.
- Malformed requested HDR fields exclude that light with its entity ID and reason; they do not select LDR. Literal ambient fields are ignored when **Include sky ambient** is off.
- Unresolved light-value parameters exclude that light in either channel, including HDR and ambient tokens when **Include sky ambient** is off. Other valid lamps remain available.
- At most 32 visible, unnamed, constant lights, including one sun.
- A prepared `light_environment` can have up to 4,096 properties, including outputs.
- If a spotlight cone collapses at BSP precision, widen it or increase the
  difference between the inner and outer angles.
- Parenting, switching, patterns and initially dark lights are unsupported.
- Supported opaque brush faces, terrain and authored model meshes receive either channel.
- Two-base terrain needs both exact declared static single-frame 2D color textures in RGB888, BGR888, RGBA8888, BGRA8888 or DXT1/3/5 format, with repeat sampling. `%tooltexture` cannot replace either base.
- Single- and two-base terrain support [normal-map preview](normal-maps.md) in **Detail · per-fragment** quality. Enable **Normal map preview** for bumped two-base materials.
- Supported [static detail layers and base transforms](textures.md#preview-static-material-layers) act before lighting. Other material transforms, proxies, transparency and alpha tests remain unavailable.
- Supported [model highlights](normal-maps.md#preview-model-highlights) use direct lights in **Detail · per-fragment**. Constant sky ambient adds diffuse light only.
- Excluded receivers keep their ordinary display and report a reason.
- Exceeding the light or radiance budget disables the preview with an error.
- No native exposure adaptation or brightness and tone-map match. Compile to inspect game lighting.

See [normal maps](normal-maps.md), [models](models.md#preview-authored-lighting) and [terrain](terrain.md#preview-authored-lighting).

<!-- page-nav -->

---

[← Normal-map preview](normal-maps.md) · [Manual](README.md) · [Fog preview →](fog.md)
