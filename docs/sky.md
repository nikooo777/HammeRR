[← Manual](README.md)

# Sky previews and assets

Preview the map sky, static miniature fog and mounted LDR and HDR assets.

## Set and preview the sky

1. Open **World settings…**.
2. Choose a sky from the **SkyBox Texture Name** list. Click **Apply properties**.
3. Apply `tools/toolsskybox` to the intended sky surfaces.
4. Choose **Perspective** and **Textured**.
5. Enable **2D sky** under **Overlays**, or press <kbd>Ctrl</kbd>+<kbd>K</kbd> and type `sky`.
6. Select **Sky channel → LDR**.

The list shows installed skies that have all six sides. To use another name, open
**CUSTOM PROPERTY**, enter `skyname` and the name, then click **Stage value**.
Sky previews fill eligible sky surfaces, even when **Tool textures** is off. They do not add compiled sunlight.
Use a `light_environment` for [sun and sky lighting](compile-and-play.md#lighting).

## Preview linear HDR sky images

1. Select **Sky channel → HDR · editor preview**.
2. Check that all six HDR faces are ready.
3. In Legacy display, adjust **Sky EV**. For HDR scene display, use
   **Fog preview… → Scene display → Scene exposure EV**, then click
   **Apply scene display**.

**Sky channel** selects content independently of scene display. A requested HDR
family needs all six HDR faces; LDR faces do not replace missing HDR faces.
In an active HDR pane, scene exposure controls the sky with the other enabled
scene contributors. **Sky EV** retains its value for Legacy panes.
These controls do not change game tone mapping.

## Preview a 3D sky region

1. Build a separate, sealed miniature region from flat world brushes.
2. Use `func_detail` for decorative curves and structures.
3. Place `sky_camera` inside its open space.
4. Set **3D Skybox scale**; the default is 16.
5. Choose **Perspective** and **Textured**.
6. Open **3D sky preview…**.
7. Choose **Sky camera**, or enter its ID and click **Use**.
8. Click **Prepare 3D sky**.
9. Check readiness, then enable **Show the 3D sky in the viewport**.

Use **Cancel preparation** to stop the owned preparation.
You can put the miniature geometry in a saved instance. Keep the camera
in the parent map. Save both maps first. **Instance contents** can stay off.
Loading texture layers in the viewport keeps the preview ready. Prepare again
after a material reload or a change to a child map, model, texture or material.
For changed VPK indexes or mounts, use **Reload content** first.
Use **2D sky** to fill space behind the miniature.

| 2D sky only | 3D sky preview enabled |
| --- | --- |
| ![An arch with the six-face sky background](images/miniature-sky-off.png) | ![A prepared miniature skyline behind the same arch](images/miniature-sky-on.png) |

## Add terrain to the miniature

1. Create a displacement inside the sealed miniature region.
2. Use an opaque material with one base texture or a plain two-texture
   `WorldVertexTransition` blend.
3. For a blend, paint the terrain. Use repeat sampling and no texture transforms.
4. Open **3D sky preview…** and click **Prepare 3D sky** again.
5. Enable **Show the 3D sky in the viewport**.

The preview uses the same 8-bit paint values as the main view. It clips the
fine triangles to the camera region and interpolates the paint, base texture
coordinates and smooth normals at each cut.
Terrain does not seal the region.

![A displaced hill behind foreground props and brushes](images/miniature-terrain.png)

## Add fixed models to the miniature

1. Use **Place entity** to place `prop_static` inside the miniature.
2. Use **Browse…** beside **World Model** to choose a supported model.
3. Choose **Skin** and set its position and angles.
4. Keep the model at unit scale. Use the default bodygroups.
5. Click **Prepare 3D sky** again, then enable **Show the 3D sky in the viewport**.

The preview clips LOD 0 triangles at the region boundary. It keeps the selected
skin, texture coordinates and normals. Plain `VertexLitGeneric` materials can
be opaque, cut out or translucent.

![Two miniature crate columns with different skins and a rotated top crate](images/miniature-props.png)

## Add a cutout fence or grate

1. Keep opaque brushes around the miniature to seal it.
2. Create a world brush or `func_detail` brush for the fence.
3. Apply a supported plain `LightmappedGeneric` or `UnlitGeneric` material with
   `$alphatest 1`, such as `metal/metalgrate001a`.
4. Click **Prepare 3D sky** again.

Openings show other miniature geometry and the 2D sky behind it. A cutout brush
does not seal the region. The checked alpha reference uses the native 8-bit
cutoff; an omitted or zero reference uses 0.7.

![Miniature crates and sky remain visible through a metal grate](images/miniature-cutout.png)

## Add glass to the miniature

1. Create a world or `func_detail` brush inside the sealed miniature.
2. Click **Faces** and [apply](textures.md#apply-a-material)
   `glass/glasswindow001b` to the front face. Use `tools/toolsnodraw` on the other
   faces for a single glass layer.
3. Click **Prepare 3D sky** again.
4. Enable **Show the 3D sky in the viewport**.

The glass can show other miniature geometry and the 2D sky. It uses the texture's
alpha, with miniature fog before blending and HDR exposure after composition.
Glass does not seal the region.

![Two glass panes over miniature crates, a grate and the background sky](images/miniature-glass.png)

## Preview miniature fog

1. Select the preview's `sky_camera`. In **Inspector**, enable **Advanced properties**.
2. Set **Fog Enable → Yes**, **Primary Fog Color**, **Fog Start** and **Fog End**.
3. For directional colors, set **Fog Blend → Yes**, then set **Secondary Fog Color**
   and **Primary Fog Dir**. **Use Angles for Fog Dir → Yes** uses world orientation.
4. Click **Prepare 3D sky** again after source changes, then enable
   **Show the 3D sky in the viewport**. Use **Perspective** and **Textured**.
5. To change radial initialization, open **View → Previews → Fog preview…**, expand
   **Environment** and choose **Initial rule**.
   **Authored values** keeps the radial setting; **CS:S official-map rule** initializes
   it as radial. **Show fog** can remain off.

For density and radial overrides, add raw `fogmaxdensity` or `fogradial` with
**Property key** and **Value**. They appear as **Fogmaxdensity** and **Fogradial**.
Set `fogradial` to `1` for radial distance or `0` for view depth.
To disable miniature fog, choose **Fog Enable → No** and prepare again.

The miniature uses its own camera fog in both Legacy and HDR scene display.
World fog enable, controller selection,
inputs, transitions and `farz` do not supply its profile. Start and end distances
are divided by the positive miniature scale once. Author the original distances;
do not divide them yourself. Standard `Sky` backgrounds do not receive fog.
In an active HDR pane, the miniature and its fog use **Scene exposure EV**,
even when world fog is off.

| Miniature fog off | Miniature fog on |
| --- | --- |
| ![The miniature skyline without fog](images/miniature-fog-off.png) | ![Distance fog affects the miniature while the foreground and sky retain their colors](images/miniature-fog-on.png) |

## Inspect mounted sky assets

1. Open **Inspect applied sky…**.
2. Select each face: Right, Back, Left, Front, Up and Down.
3. Check its **LDR** and **HDR** state and the files on the right.
4. Use **Refresh** after asset changes.

Use **Reload material assets** to refresh cached sky display images.

## Compiled HDR skies

Choose **Direct LDR + HDR** for native HDR map data.
Enable **Pack sky assets** to embed the supported original sky files.
The game must enable full HDR to display its HDR channel.

![A mounted sky family behind the compiled courtyard arch](images/courtyard-native-arch.png)

## Limits

- Supported static six-face families only. Missing or malformed required faces report errors.
- Required sky textures must meet the [native texture limits](textures.md#native-texture-files).
- 3D sky preparation is explicit; enabling the switch does not silently load or repair sources.
- Source checks cover consumed topology, material, texture and model inputs.
  Catalogue refresh remains explicit. Preparation allows 128 material/texture
  source paths and 16 MiB of original asset data.
- The preview checks the bounds of terrain and all model LODs before clipping.
  Uncertain membership, coincident boundary faces and invalid cut triangles
  stop preparation. Keep generated detail geometry within known bounds.
- Use one-bone models. Terrain stays opaque. Additive blends, modulation
  and normal maps are outside the miniature preview. Opaque
  `LightmappedGeneric` surfaces can use a [mode-0 detail layer](textures.md#preview-static-material-layers).
- Translucent batches sort by depth. Intersecting surfaces can blend in the wrong order.
- Use an integer scale from 1 to 128. Camera angles do not rotate the miniature.
- The live preview uses static fog and authored meshes. For game lighting,
  water, portal visibility, model LODs and moving objects, compile the map
  and [render in CS:S](lighting-preview.md#render-in-css). The game selects
  its own camera and visible areas.
- A selected sky camera must be unparented, with no attachment binding.
- Camera origin and fog direction use native 1/32 coordinate conversion,
  including integer wrapping; for example, 16,385 becomes 1. Reports retain
  source and received values separately. A received zero direction mixes colors equally.
- With miniature fog active, an `UnlitGeneric` 2D background requires explicit
  `$nofog 1`. Other unqualified combinations report unavailable; use a standard
  `Sky` family or disable **2D sky**.
- Native capture and packing can impose stricter limits than viewport display.
- Compilation rejects a `sky_camera` in visibility area 255. CS:S reserves that value for no 3D sky. Move the camera into another area.

<!-- page-nav -->

---

[← Reference images](reference-images.md) · [Manual](README.md) · [Rope preview →](ropes.md)
