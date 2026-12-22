[← Manual](README.md)

# Terrain

Create, sculpt and paint displacement surfaces. Compile them with lighting and collision.

## Create terrain

1. Click **Faces** in the toolbar and click a brush face with four corners.
2. Click **Sculpt and paint terrain** in the tool rail, or choose **Brush → Terrain → Sculpt and paint terrain…**.
3. Choose a **Grid**: 5 × 5, 9 × 9 or 17 × 17. A finer grid holds more detail.
4. Click **Create terrain**. The brush tools appear in the same panel.

The **Terrain** section of the Inspector also creates terrain. Use it to choose
the start corner of the grid. Set the material as for any other face; use a blend
material if you want to paint two textures.

The base face must form part of the brush surface. For imported terrain,
keep the start position within 0.02 units of a base corner.

Terrain is a sheet. Its parent volume does not seal the map or become a solid collision box.

To make an opening, [remove selected triangles](#remove-selected-triangles)
or use [Carve terrain](brush-tools.md#carve-terrain).
Both create native patches around the opening. Add separate brush walls
if the opening needs thickness.
For cutout or partial-transparency terrain, enable [Brush texture shadows](brush-texture-shadows.md)
in a lit build. Texture opacity does not remove collision triangles.
Use ordinary world brushes to seal playable areas.

## Sculpt and paint

1. Open **Sculpt and paint terrain** in the tool rail.
2. Click a terrain surface. Ctrl+click adds more, up to 16.
3. Choose **Brush**, then a brush:

| Brush | What it does |
| --- | --- |
| **Raise** | Pushes the terrain **Up** or **Down** by the chosen height. |
| **Flatten** | Levels the terrain to the height where you start. |
| **Smooth** | Evens out bumps. |
| **Noise** | Adds random bumps. The same seed gives the same bumps. |
| **Paint** | Paints between the two textures of a blend material. |

4. Set the **Radius** and the height, strength or blend.
5. Drag on the terrain. The white ring shows the brush.

Each stroke is applied when you let go. **Undo** takes it back. Press Esc while
dragging to drop the stroke. If the pointer leaves the terrain, the stroke goes on
where it comes back.

![Sculpted terrain with connected hills](images/terrain-sculpted.png)

**Direction** is **Vertical** for ground. Choose **Out of the face** for walls and
ceilings. To use the brush once at known coordinates, open **At an exact position**,
type the center, check the preview and click **Apply**.

Painting goes from 0, the first texture, to 255, the second. The panel tells you
when the material has only one texture.

![A brush paints a dirt path from the lanterns to the graves](images/tool-terrain.png)

Textures follow the flat base grid and keep their place when you sculpt or change
the grid. Source terrain cannot store a mapping projected onto the sculpted shape.

## Move single points

1. In the **Terrain** panel, choose **Points**.
2. Click a point. Ctrl+click adds or removes points; **All** takes every point.
3. Drag an arrow, or type the distance in **Move by** and click **Apply**.

![Selected terrain samples with move handles](images/terrain-vertex-handles.png)

A drag is applied when you let go and follows the grid size and **Snap**.
Turn on **Only the selected points** in **Brush** to keep a stroke inside your
selection.

## Select points and triangles

Use this window for selections by list, by triangle or by box.

1. Choose **Points → Triangles and exact heights…**, or **Brush → Terrain → Terrain triangles…**.
2. Under **Select**, choose **Triangles** or **Vertices**. Then choose the **Surface**.
3. Check rows, or use **Pick in the viewport…**.
4. Use **Frame selected** to see the selection.
5. Click **Use as brush mask** to keep the checked rows and close the window.
6. The points are now selected in the **Terrain** panel. Move them there, or turn on
   **Only the selected points** for the brushes.

Triangles include all three of their points. To use a box, open **Select in a box…**,
set its corners, then click **Select in volume** here.

## Set exact vertex heights

1. Open **Terrain triangles…** for the selected terrain faces.
2. Under **Select**, choose **Vertices**.
3. Check the vertices to change.
4. Enter **Height (Z)** and click **Preview height**.
5. Inspect the terrain and **World** coordinates, then click **Apply** or **Cancel**.

X and Y stay fixed. To supply different heights, choose a file under **From a CSV**
and click **Preview CSV**. Use the exact header and native vertex IDs:

```csv
solid,side,vertex,z
12,72,0,-12.5
12,72,7,8191.25
```

CSV rows choose vertices within the dialog's captured faces; checkboxes do not
limit them. Edits preserve the viewport highlight. Failed input preserves the
last valid preview. Supply matching border heights to keep a seam joined.
Limits: 16 faces, 289 vertices per face, 512 KiB per CSV file, coordinates within
±65536 units. No interpolation or automatic sewing occurs.

## Change whole surfaces

Choose **Whole surface** in the **Terrain** panel, then a **Change**. The preview
shows at once. Click **Apply** to keep it or **Cancel** to drop it.

| Change | What it does |
| --- | --- |
| **Fill the blend** | Gives the surface one blend value. |
| **Swap the textures** | Exchanges the first and second texture. |
| **Grid resolution** | Changes the number of points. |
| **Round the shape** | Rounds connected surfaces from their flat shape. |
| **Sew borders** | Joins the borders of neighboring surfaces. |
| **Border shading** | Sets how light is shaded across borders. |
| **Collision** | Sets what physics props, players and shots hit. |

## Change grid resolution

Choose **Whole surface → Grid resolution** and a grid.

![Adjacent terrain grids at different resolutions](images/terrain-mixed-grids.png)

Finer grids retain existing samples. Coarser grids can lose detail.
Mixed triangle tags, restricted masks and unsupported caches can prevent resizing.

## Subdivide connected terrain

1. Select terrain on the base faces to round.
2. Choose **Whole surface → Round the shape**.
3. Check the shape, then click **Apply**.

Subdivision replaces sculpted positions with a rounded base-cage surface.
Coherent full/full and whole/half chains can join across several cage densities.
Unmatched outer edges stay fixed. Powers, start corners, blend values, triangle
tags, materials and mapping stay fixed. Preview checks aggregate work before
generation; rejected requests preserve the previous preview.

![Connected terrain with different grid resolutions](images/terrain-subdivision.png)

Four base cages rounded in one operation. Each terrain grid keeps its resolution.

Work is limited to 65,536 refined quads and 73,744 intermediate sample slots.
Ambiguous, non-manifold and corner-only cage networks reject.

Save the parent map before subdividing in a map with visible instances. The preview
captures child sources. Changed references make the draft unavailable; preview
again or **Cancel**. Child maps remain unchanged.

## Sew borders and corners

1. Select neighboring terrain surfaces.
2. Choose **Whole surface → Sew borders**.
3. Turn on **Also match the texture blend** if you want that too.
4. Click **Apply**.

Shared borders and corners average their original positions. Fine border points follow the coarse edge.
Interior samples stay fixed. Sewing can remove fine border detail.

## Collision and triangle classes

1. Choose **Whole surface → Collision**.
2. Set **Physics props**, **Players** and **Shots and rays**. **Keep** leaves a setting as it is.
3. Click **Apply**.

For triangle classes, open **Terrain triangles…**, choose **Change walking and building**,
select IDs, and set what **Players can** do there.
These classes do not disable collision or create holes.

## Remove selected triangles

1. Select terrain faces and open **Terrain triangles…**.
2. Under **Select**, choose **Triangles**.
3. Under **Operation**, choose **Remove them**.
4. Select triangles in the list or use **Pick in the viewport…**. Selections remain when changing **Surface**.
5. Choose **Texture blend**. **Keep exact** is the default; **Allow tiny rounding** and **Round to whole steps** allow the reported paint-sampling error.
6. Enable **Split neighboring terrain as well** only to allow changes to required neighbors among the captured surfaces, including surfaces with no checked triangles.
7. Click **Preview removal** and inspect the retained patches and counts.
8. Click **Apply**, **Discard preview** or **Cancel**. Apply records one **Undo** step.

![An opening made by removing one terrain triangle](images/terrain-triangle-hole.png)

Removal creates native terrain patches around the selected triangles. Retained
surface positions, materials, UVs and triangle classes stay fixed; borders remain
open. Selecting every triangle deletes its parent brush. Removing the final brush
of a brush entity is refused. **Remove terrain** instead restores the parent's
solid volume.

The list keeps original source IDs while the viewport shows the retained patches.
Source outlines are hidden during removal preview. **Pick in the viewport…**,
**Frame selected** and **Select in volume** discard this dialog's removal draft
before using source geometry. Failed requests preserve the last valid draft.
A stale draft cannot be applied; **Discard preview** and **Cancel** remain available.

Removal accepts 1–16 world or `func_detail` faces at powers 2–4, with one terrain
face per parent brush. It retiles each complete retained cell into four power-2
patches and a cell with one retained triangle into three. The shared operation
limit is 128 patches, 5,184 vertices and 8,192 triangles, including required neighbor
partitions. Removing one triangle from a power-2 source creates 63 patches; the
same small hole in power 3 would need 255 and exceeds the current limit.
Native geometry, materials, LOD, contacts and metadata must pass the shared checks.

## Control border shading

1. Choose **Whole surface → Border shading**.
2. Select **Automatic**, **Hard borders** or **Smooth up to an angle**.
3. For the last one, set the **Angle**.
4. Click **Apply**.

Full edges, half edges and corner-only joins use the same area-weighted shading
in the viewport and with **Terrain lighting normals → Authored smoothing** in
the compiler. Both surfaces must permit smoothing; the smaller
angle limit applies. Mixed grids also check samples between common border
vertices. Their shared field continues across coarse and fine triangles.
**Detail** lighting uses that field. **Fast** lighting
remains an approximation. Heights and collision geometry stay fixed.

![Shared shading across coarse flat terrain and a finer ramp](images/terrain-mixed-border.png)

Automatic:

![Automatic shading at a corner-only terrain join](images/terrain-corner-smooth.png)

Hard borders:

![Hard shading at the same terrain corner](images/terrain-corner-hard.png)

Border shading is separate from height smoothing and brush smoothing.
Conflicting or cancelling border support stops preparation.

> [!NOTE]
> These controls affect HammeRR previews and baked lighting with **Authored smoothing**.
> **Native client normals** uses fixed native load normal inputs for unbumped
> baked terrain and ignores these authored border choices. The checked CS:S
> Linux client uses fixed runtime normal and tangent smoothing; the BSP angle
> field does not control that process. See [Terrain lighting normals](compile-and-play.md#terrain-lighting-normals).

## Compile split borders

Use matching full edges or exact whole-to-half borders. Keep common coarse heights aligned.
Choose **Direct LDR** and **CS:S engine physics** in **Build settings…**, then compile.
Inspect **Half-edge pairs**, **Mixed-power pairs** and diagnostics in **Build results…**.

Compiled LOD snapping can reduce detail near coarse neighbors. Source grids remain unchanged.
Saved explicit grids can compile through supported multilevel full/half chains without running base-cage subdivision.

### Native neighbor matching

Compilation and the viewport compare stored base-edge coordinates per axis,
within 0.01 units. Half-edge matches must agree from both surfaces. Ambiguous
or order-dependent matches stop preparation. Corner-only links compare actual
displaced corners within 0.001 units. Shared samples must also pass the surface
checks. These rules do not move authored samples or base cages.

Clipping, carving, triangle removal and subdivision need matching exact and
native topology in the affected context. Align the parent base corners before
these edits. **Sew borders** repairs displaced borders, not base gaps.
The checked context can include up to 128 neighboring faces.

## Compile terrain as detail

Create terrain on world parents first. Select the parents, then use **Tie to entity… → func_detail**.
Consumed detail helpers contribute world terrain. Runtime brush-model terrain remains unsupported.

## Preview authored lighting

1. Choose **Textured** in the viewport header.
2. Open **Overlays** and enable **Map lights, no shadows**.
3. Set **Quality** to **Detail** for local light pools.

![Cyan, orange and pink lights on painted rock-and-sand terrain](images/terrain-blend-lighting.png)
Supported opaque single-base terrain and plain two-base `WorldVertexTransition`
terrain receive this preview. Paint blends both color and normal layers. For
normal-mapped terrain, enable **Normal maps** and use
**Detail**. See [Normal-map preview](normal-maps.md).
Base display overrides, unsupported transforms, detail, blend modulation,
proxies and translucent effects remain excluded.
See [lighting preview](lighting-preview.md).

## Mirror or shear terrain

1. Select the terrain's parent brush, or its child brush inside a detail entity.
2. Expand **Transform**. Choose **Mirror** or **Shear**.
3. Set the axes, pivot and texture option. For shear, set **Factor**.
4. Click **Mirror selection** or **Shear selection**.

Grid samples, blend weights and triangle classifications follow the geometry.
Odd mirrors transpose the grid while keeping the transformed start corner.
Requery vertex and triangle IDs after the edit. **Undo** restores the original.
Rebind terrain attachments if the changed grid order makes them unavailable.
Unknown displacement payloads stop odd mirrors when their indices cannot be remapped.

## Split on the existing grid

Use [plane clipping](brush-tools.md#cut-terrain-on-its-existing-grid) to split a
power-3/4 world or `func_detail` patch at a complete middle grid line without resampling.
Power 4 also permits quarter-grid lines, with mixed power-2/3 output patches.
Matching neighbor borders are checked, including supported visible map instances.
Their child files remain unchanged. Unselected coarsened neighbors need identical
native LOD state. Selected and output coarsening must preserve mapped masks, fine
collision and maximal render geometry. Save a new parent before cutting.
For `func_detail`, select individual children in **Solids** mode or their whole
entity. The cut retains the owner and unselected siblings.

For quarter-grid joins, select the required noncrossing power-3/4 neighbors and
enable **Split neighboring terrain as well** under **Existing grid**. The default-off
option refines only required regions down to native power 2 within the shared
limits: one level for power 3 and up to two for power 4. The preview counts cut
brushes and partitioned neighbors separately. Unselected and unrelated terrain
stay unchanged; missing selection or insufficient native power rejects the
complete request.
All terrain cut modes accept valid ten-word VMF vertex caches and reset present
caches only on new patches. Native LOD masks remain guarded.
Retiling keeps the material’s detail scatter type. The build places new detail
props on the retained surface.

Choose [**Retile grid cells**](brush-tools.md#retile-grid-cells) to cut curved
terrain at any complete original row or column, including power 2. It refines
whole cells and supports curved height and non-affine interior tangential warps
on exact planar bases, including qualified tilted bases. The base cage must be
rectangular in its exact base-plane coordinate chart.
Original projected borders may form simple convex or concave polygons.
Connected originals need the same exact base chart and orientation. Complete footprint
checks must preserve the native contacts and complete shared seam polylines.
Output patches retain straight, strictly ordered convex quad projections.
Local cell and normal checks can still reject the cut.
Folded projections, self-intersecting borders, overlap, extra unsewn contacts and
unsupported degenerate contacts reject.
Native geometry, piecewise raw/native paint fields and labels must remain exact.
Curved source/output LOD can qualify when changed maximal triangles match every
fine triangle field with positive base-area overlap. Different local maps are
allowed when overlapping fields agree exactly. Other regions may stay curved.
The source and all outputs need constant paint and uniform labels when any uses LOD.
**Both sides** and whole-neighbor partitions require whole equivalence when coarsened.
A one-sided source can also use strictly discarded coarsening.
Unchanged curved neighbors can retain a certified corner, or an old edge contact
can be fully severed. They must share the exact base chart and orientation.
Native contact checks cover complete seam polylines. Normal checks still apply.
Their authored grids
stay unchanged. To retain a full original edge, select the required noncrossing
neighbor and enable **Split neighboring terrain as well**. This explicitly retiles the
entire neighbor: one power-2 patch per old cell in **Retile grid cells**, four in
**Retile surface triangles**. Partial edges, incompatible density, uncertified LOD
and output limits can still reject; corner-only, severed and unrelated neighbors
stay unchanged. Normals and runtime LOD are regenerated for the new patches.
Coarsened unchanged neighbors need whole geometric equivalence and identical LOD state.
[**Retile flat terrain**](brush-tools.md#retile-flat-terrain) supports non-grid
cuts on eligible planar surfaces, including tilted base cages and affine
tangential offsets. Joined planar patches can have different slopes on a common
planar base, including tilted bases, when they share one exact coordinate
projection with exact native contacts and certified normals.
Flat source or output LOD may qualify with constant paint, uniform labels and exact
LOD checks. The proof covers the source and all its outputs.
Unchanged neighbors keep their full LOD state.
Choose [**Retile surface triangles**](brush-tools.md#cut-through-curved-cells)
to cut through curved cells while preserving their original triangle surfaces.
It accepts convex cages in the exact chart of its planar base, including qualified
tilted bases. Native geometry and normal checks still apply.
Under **Blend samples**, **Exact fields** preserves raw and native packed paint
fields, including representable fractional samples. **Native float** and
**Nearest byte** explicitly permit bounded error in inserted samples. The preview
reports the selected policy, actual per-cut raw/native error bounds and limits.
Geometry, UVs and collision classifications remain exact.

## Remove terrain

Select terrain faces, then click **Remove terrain**. Undo restores the complete grid.
Removing the last terrain face restores its parent's solid brush volume.

![Mixed-resolution terrain compiled with lighting and collision](images/terrain-native.png)

## Limits

- Most edits accept 1–16 faces at powers 2–4. Creation needs one world quad per parent.
- Radius: 1–8192 units. Height/noise change: ±4096. Coordinates: ±65536.
- Strokes accept 512 samples and 4096 input points within a shared work budget.
- Subdivision rejects inconsistent densities, ambiguous contacts, corner-only networks and work beyond its checked budget.
- Unsupported caches, malformed rows and nonfinite data reject before applying changes.
- Masks are session-local and become stale after incompatible topology or source changes.
- Triangle removal retiles whole retained cells within the shared 128-patch limit; small holes in larger grids can exceed it.
- General fractional border joins remain unavailable.
- Displacement grids compile as world terrain. Use ordinary brush or model geometry for moving entities.
- Invalid terrain shows a diagnostic and an outline instead of substituted shaded geometry.

<!-- page-nav -->

---

[← Repeated placement](repeated-placement.md) · [Manual](README.md) · [Merge brushes →](merge.md)
