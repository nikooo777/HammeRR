[← Manual](README.md)

# Hollow, carve and clip

Turn solid geometry into rooms, openings and cut shapes.

Select brushes to show **Brush tools** in the Inspector. The same commands are in the **Brush** menu.

Each tool opens as a tab in the side panel, next to the viewport. The preview
follows your settings and your selection. <kbd>Enter</kbd> in the viewport
applies the tool and <kbd>Escape</kbd> cancels it.

## Hollow

1. Select the brushes and open **Hollow brushes…**. The preview appears at once.
2. Set **Thickness**. Under **Walls**, select **Inside** or **Outside**.
3. Under **Leave open**, check the faces to omit. Each selected brush has its own list.
4. Select a **Room**. For several exits, use **Look at** to choose one.
   Click **Move the camera inside**. A single exit sets the direction automatically.
5. Set **Select after**, then click **Create walls**. Keep **Wall objects**
   to move the result as brushes. To texture the room, choose **Floors**,
   **Ceilings**, **Vertical walls**, **Sloped faces** or **All inside faces**.

![A hollow brick room with its roof and front left open](images/hollow-room.png)

Walls inside keep the outer size. Walls outside keep the size of the room.
Face selection includes only surfaces with some area inside the room.
It skips the sides of openings. If no face matches, change **Select after**.
You can keep the same preview.
Each brush needs at least one wall. Open shells need other geometry to seal a playable map.
Check overlay and manual cubemap bindings before you remove a wall.
If a binding has no valid receiver, change the binding or keep the wall.

### Connect a room and a corridor

1. In **Top**, use [Draw polygon](polygon-brushes.md) for the room. Make
   the right edge 128 units long. Set **Starts at** to −16 and **Depth** to 192.
2. Keep the room selected. Click [Draw brush](brushes.md#drawing-brushes),
   then **Match selection**. Draw the corridor from both ends of that edge.
3. Select both brushes. Open **Hollow brushes…**. Select **Inside** and
   set **Thickness** to 16.
4. Click **Open shared faces**. Check that **Right (+X)** on the room and
   **Left (−X)** on the corridor are selected. Use **Move the camera inside**
   to check the passage. Click **Create walls**.
5. [Sample and wrap](textures.md#sample-and-wrap) a wall texture around the corners.
   Use **Undo** to remove the wrap and **Redo** to restore it.

![Editor cutaway with the ceilings hidden. The brick room opens into the corridor on the right.](images/hollow-corridor.png)

**Open shared faces** selects both sides of each full match. It keeps your
other openings. Clear a checkbox to keep a wall.

For an angled wall, use [**From wall**](polygon-brushes.md#extend-a-corridor-from-a-wall)
in **Draw polygon**. Leave **Width** empty to match the wall. For a narrower
corridor, set the width and cut a doorway.

For one continuous floor, set **Select after** to **Floors**. Click
**Create walls**, then [map the selected faces together](textures.md#map-faces-together).

### Cut a doorway

1. Touch the end of a corridor to a room wall. A partial match is enough.
2. Select both brushes. Open **Hollow brushes…** and select **Inside**.
3. Check **Cut connecting passages**. Under **Leave open**, leave both
   contact faces unchecked.
4. Set **Width** and **Height** in units. Leave either field blank to fit.
5. To move the opening sideways, set a width and an **Offset**.
   Positive values move right as you look out of the lower-numbered brush.
6. Check the view from each **Room**. Click **Create walls**.

![Two doorways in CS:S. The orange corridor meets the room at an angle. The blue corridor runs straight.](images/hollow-passages.png)

The doorway starts at the higher floor. Zero offset centers it in the
space clear through both walls. Use the same floor height for a level passage.

### Cut a window beside a door

1. [Draw a corridor](polygon-brushes.md#extend-a-corridor-from-a-wall)
   from one wall. Select the original room again and draw a second corridor
   from another wall. Keep all three brushes solid.
2. Select all three. Open **Hollow brushes…**. Select **Inside** and set
   **Thickness** to 16. Check **Cut connecting passages**.
3. Under **Passage**, select **Shared**. Set **Width** to 56 and **Height** to 104.
4. Select the brush pair for the window. Check **Use separate settings**.
   Set **Width** and **Height** to 48, **Sill** to 56 and **Offset** to 12.
5. Under **Room**, select the original room. Choose an opening under
   **Look at**. Click **Move the camera inside**. Repeat for the other opening.
6. Set **Select after** to **Floors** and click **Create walls**.
7. [Map the floors together](textures.md#map-faces-together).
   Use `de_cbble/woodfloor01` and set **Tiles** to 4 × 3.

![Editor view of a raised opening into the orange corridor and a full door into the blue corridor.](images/hollow-window.png)

<details>
<summary>Room and corridor dimensions for this example</summary>

In **Top**, set **Grid** to 16. Use [Draw polygon](polygon-brushes.md)
with **Starts at** −16, **Depth** 192 and material `brick/brickwall001a`.
Place these X, Y corners in order.

```text
(-352, -96)  (-272, -176)  (-112, -176)  (0, -64)
(   0,  64)  (-112,  176)  (-272,  176)  (-352, 96)
```

Use **From wall** for both corridors. Cut the window in the diagonal wall.

| Wall endpoints | Length | Width | Offset |
| --- | ---: | ---: | ---: |
| (0, 64) to (−112, 176) | 256 | 112 | −8 |
| (0, −64) to (0, 64) | 304 | Leave blank | 0 |

</details>

**Sill** sets the height above the higher floor. Leave **Height** blank
to reach the lower ceiling. Clear **Use separate settings** to use the
shared dimensions again. Add glass or a frame separately.

For several rooms, select one connected set. Each vertical contact gets a
passage. All brushes need flat tops, flat bottoms and vertical sides.
Angled corners in **Top** are OK. Overlaps and gaps do not make doorways.
Use [Carve](#carve) to cut existing walls.

## Carve

1. Select the brush to cut with and the brushes to cut.
2. Open **Carve brushes…**. The newest brush starts as the cutter.
3. Give each brush a role: **Cutter**, **Cut** or **Skip**. Several brushes can be cutters.
4. Under **New faces**, take the material **From the cutter**, **From the nearest outer face**, or **Choose a material**.
5. Check the preview and click **Carve**.

![Three blocks cut window openings into a chapel wall, with the result outlined](images/tool-carve.png)

Cutters remain in the map. Move or delete them afterward.
**From the nearest outer face** needs one outer face parallel to each new face,
so use one of the other choices for slanted cuts. A material you choose keeps
the texture placement and lighting of the cutter.

### Carve terrain

1. Select the cutters and the terrain to cut.
2. Open **Carve brushes…** and give each one a role.
3. Under **Terrain → Terrain cut**, choose **Existing grid** for native
   grid lines, **Retile flat terrain** for planar sheets, **Retile grid cells**
   for curved grid cuts, or **Retile surface triangles** for curved free cuts.
4. For surface triangles, keep **Blend → Exact fields** unless you
   explicitly accept **Native float** or **Nearest byte** paint error bounds.
5. For grid, cell or triangle cuts, turn on **Split neighboring terrain as well**
   only if the neighbors you marked **Cut** may be retiled.
6. Check the surface and the hole in the preview, then click **Carve**.

Cutters act on the displaced surface, including parts above or outside its cage.
A cutter that touches only the backing cage does not remove terrain. Interior
holes use new native patches. The operation does not create walls beneath them.
Retained terrain keeps its material, texture mapping, paint and collision fields.
**New faces** changes ordinary cut faces and terrain carrier metadata; it
does not repaint retained terrain.

![An opening through a terrain surface above a separate carved brick base](images/terrain-carved-hole.png)

The brick walls in this example are separate ordinary brushes.

Each terrain target needs one displaced face on a world or `func_detail` brush.
Cutters must be ordinary closed convex brushes. A terrain sheet is not a solid
volume and cannot be a cutter or a hollow shell. The chosen terrain mode keeps
its [clipping limits](#limits); failed requests do not switch modes. Unsupported
native LOD, contacts, fields or output sizes reject the complete preview.

## Clip

1. Select brushes. Use **Select → Object selection → Solids** to choose a child
   brush inside an entity.
2. Click **Clip selected brushes** in the tool rail.
3. For terrain, choose a mode under **Terrain cut**.
4. Drag a line across the brushes in a flat view. For a cut in any direction, choose
   **Pick three points**, or open **Exact position** and enter **Direction** and
   **Distance**.
5. Under **Keep**, choose **Both sides**, **Arrow side** or **Opposite side**.
6. Check the preview. The **Clip** tab shows how many pieces it makes.
7. To give the cut faces their own material, choose it under **New faces**.
8. Click **Cut**, or press <kbd>Enter</kbd>.

![A diagonal cut creates a sloping brush](images/clipped-brush.png)

Use **Handles** under **Exact position** to move or rotate the cut in the viewport.
**Cancel** or <kbd>Escape</kbd> discards the preview.
Changing **Terrain cut** discards the current preview, picked points and plane
positioning without changing the map or Undo history.
A child-brush cut keeps its entity and unselected siblings. Apply selects the
resulting child brushes. Selecting a whole entity clips all crossing children.

### Cut terrain on its existing grid

1. Select power-3/4 world or `func_detail` terrain brushes. Include any
   noncrossing neighbors you authorize the operation to partition.
2. Click **Clip selected brushes**.
3. Under **Terrain cut**, choose **Existing grid**.
4. Enable **Split neighboring terrain as well** if retained quarter-grid joins need
   extra partitions. It is off by default.
5. Set a plane through a complete middle row or column. Power 4 also permits
   quarter-grid lines: row or column 4 or 12 of its 16 cells.
6. Choose **Arrow side**, **Opposite side** or **Both sides**.
7. Inspect the native patches and separate counts of cut brushes and partitioned
   neighbors, then click **Cut**.

Each crossing source produces two patches per retained half for a middle cut,
at one lower power. A quarter cut produces four power-2 patches on its short
side and six power-2/3 patches on its long side. **Both sides** produces ten.
Partitioned neighbors add their own patches.
Grid spacing, paint samples and triangle flags stay the same.
The cut follows the displaced surface, not its backing brush.
It does not create a wall beneath the cut.
Matching neighbor borders are checked before Apply.
**Split neighboring terrain as well** refines only required regions of selected
noncrossing power-3/4 neighbors to retain native full/half joins. Regions can
reach native power 2: at most one level for power 3 and two for power 4.
The operation propagates through required selected neighbors within the shared
limits. Unselected and unrelated selected terrain stay unchanged.
Missing selection, insufficient native power or an unrepresentable result
rejects the complete request. The option never enables itself after a
failed cut. Changing it discards the preview; changing **Terrain cut** turns it off.
The preview also checks retained points at native game precision. A cut that
cannot keep those points and their side of the plane rejects.
Visible map instances use freshly resolved child terrain for these checks. Save
a new parent first. Child maps stay unchanged; prepare another preview after
child edits or a parent save.

![A painted terrain cut preserves its joined neighboring patches](images/terrain-grid-cut.png)

### Retile flat terrain

Use this mode to cut an eligible planar surface across its existing grid.

1. Select planar power-2/3/4 world or `func_detail` terrain. Its base cage
   must be planar; tilted cages and affine tangential offsets are supported.
   Select all patches that the cut must split.
2. Click **Clip selected brushes**.
3. Under **Terrain cut**, choose **Retile flat terrain**.
4. Draw a line, enter a plane, or choose **Pick three points**.
5. Choose **Arrow side**, **Opposite side** or **Both sides**.
6. Inspect the new native patches, then click **Cut**.

Each retained three-to-five-corner region becomes power-2 quadrilateral patches.
Four-corner regions stay one patch when their joins permit. Select the results
to cut them again. Compatible joined patches are checked as one component.
Joined surfaces may have different slopes on a common tilted or world-axis base
plane when they share one exact coordinate projection and pass native normal checks.
Each surface must follow one exact affine mapping from its base cage to a
visible plane. Paint must vary linearly across the surface, with native float
alpha from 0 to 255 that preserves its raw and native packed fields exactly.
Triangle flags and collision materials retain their original regions. Retiling
keeps these fields, material, texture placement and smoothing. It does not flatten a
curved or nonlinearly painted surface. **Existing grid** never switches modes
after a failed cut.

This mode also accepts qualified native LOD coarsening in selected sources or their output patches.

![A diagonal cut retiles flat terrain into native quad patches](images/terrain-flat-cut.png)

![Repeated cuts preserve a sloped terrain sheet](images/terrain-sloped-cuts.png)

![Repeated cuts preserve a two-texture terrain paint field](images/terrain-painted-cuts.png)


### Retile grid cells

Cut curved terrain along a complete existing row or column, including qualified
tilted bases.

1. Select the world or `func_detail` terrain to cut. Include noncrossing neighbors
   you authorize for whole-neighbor retiling.
2. Click **Clip selected brushes**.
3. Under **Terrain cut**, choose **Retile grid cells**.
4. Enable **Split neighboring terrain as well** if a retained full original edge needs
   a selected neighbor retiled.
5. Set a plane through one complete internal row or column of the visible surface.
6. Choose **Arrow side**, **Opposite side** or **Both sides**.
7. Inspect the cut and neighbor patches, then click **Cut**.

Each retained original cell normally becomes one power-2 patch. The original piecewise
surface, UVs, paint and triangle labels must stay exact. Nonlinear paint is
allowed when each new triangle retains its original raw and packed blend fields.
Normals and runtime LOD are regenerated. This mode does not cut through part of an original cell.

When native LOD moves retained samples, powers 3 and 4 can use larger rectangular
windows along a complete original row or column. Midpoint/quarter layouts keep
their existing patch powers. Other qualified layouts can mix powers. New samples
preserve the authored surface; separate checks preserve every native surface and
material field. The preview reports the actual patch powers. Unrepresentable
fields reject the cut; no failed proof changes the layout.

These windows support qualified folded and overhanging surfaces. Authored seam
gaps can remain, but extra intersections reject the cut. All native profiles
must retain exact contacts.

Qualified unchanged neighbors may remain at a corner, or lose an old edge contact
when the cut removes that entire join. Their authored grids stay unchanged.
With **Split neighboring terrain as well**, each required selected noncrossing
neighbor is retiled in full. It normally uses one power-2 patch per original
cell. Qualified moved powers 3 and 4 use four source-power windows; a moved power-2
neighbor uses one full-cage power-3 window. Corner-only,
severed and unrelated selected neighbors stay unchanged.

![Painted curved terrain retains its blend through grid-cell cuts](images/terrain-cell-cut.png)

Folded and overhanging surfaces use the same controls.

![A folded, warped terrain sheet retains its creases after a cell cut](images/terrain-folded-cut.png)

### Cut through curved cells

Cut the original terrain triangles with a free plane.

1. Select world or `func_detail` terrain brushes. Include noncrossing neighbors
   you authorize for whole-neighbor retiling.
2. Click **Clip selected brushes**.
3. Under **Terrain cut**, choose **Retile surface triangles**.
4. Under **Blend samples**, choose **Exact fields**, **Native float** or
   **Nearest byte**.
5. Enable **Split neighboring terrain as well** if a retained full original edge needs
   a selected neighbor retiled.
6. Draw or enter the cut plane.
7. Choose **Arrow side**, **Opposite side** or **Both sides**.
8. Inspect the cut and neighbor patches and blend-error bounds, then click **Cut**.

Cut cells become quad fans. Whole retained cells become quarter-cell patches.
Geometry, UVs, triangle flags and collision-material regions stay exact.
**Split neighboring terrain as well** retiles each required selected noncrossing
neighbor in full, with four power-2 patches per original cell. Partial retained
edges or incompatible fan density can still reject. All output shares the
128-patch limit; **Both sides** may exceed it even when one retained side fits.
The option is off by default. Changing it discards the preview; changing
**Terrain cut** turns it off. A failed request preserves the previous settings
and valid draft.
**Blend samples** chooses how inserted paint samples are stored:

| Choice | Inserted samples | Raw error limit | Native packed error limit |
| --- | --- | --- | --- |
| **Exact fields** (default) | Preserve raw and all four native packed fields exactly. | 0 | 0 |
| **Native float** | Store fractional values at native float32 precision. | 2⁻¹⁷/255 | (1 + 3·2⁻¹⁷)/255 |
| **Nearest byte** | Round to the nearest integer, ties to even. | 0.5/255 | 1.5/255 |

Original samples stay unchanged. Fractional paint is supported when the selected
policy can certify it. A bound above its limit rejects the cut. The preview reports the policy, actual raw error bound,
largest error bound across the four native packed profiles, and their limits.
These bounds describe this cut's blend fields. Repeated rounding can accumulate
error; final pixels also depend on materials and lighting.
Changing **Blend samples** discards the old preview. Changing **Terrain cut**
resets **Blend samples** to **Exact fields**. **Native float** and **Nearest byte**
are available only for **Retile surface triangles**. A failed request keeps the
previous valid draft; no policy switches automatically after a failure.

![Both painted curved-terrain halves moved apart after a through-cell cut](images/terrain-surface-cut.png)

## Limits

- Hollow: 16 brushes, 64 faces per brush, 256 walls; thickness 0.125–4096 units.
- Carve: 1–8 cutters, 16 targets, 256 pieces, 64 faces per piece.
- Carving away every child brush of an entity rejects.
- Terrain cannot be hollowed or used as a cutter. **Existing grid** requires a power-3/4
  world or `func_detail` patch and a complete middle grid line, or a power-4
  quarter line.
  Matching full/half borders must retain their sample spacing and LOD state.
  Coarsened source and output patches must retain their native masks, positions,
  collision triangles and maximal render triangles. Unselected neighbors must
  keep their complete native state.
- **Existing grid** rejects other cut lines, power-2 splitting, quarter-edge
  links that cannot be resolved by **Split neighboring terrain as well**, changed LOD
  geometry and overlapping or unmatched borders. Neighbor partitioning refines
  required regions down to power 2 within the shared limits; it cannot partition
  unselected terrain or refine below native power 2.
  Missing or unsupported child sources stop the preview. Saved-hidden references
  are omitted; display filters do not remove compiler neighbors.
- **Retile flat terrain** requires a common planar base and orientation, including
  tilted bases. Joined planar surfaces can have different slopes when the component
  shares one exact coordinate projection and passes native arithmetic, orientation
  and conditioning checks. Curved neighbors, overlaps and unsupported partial joins reject.
  Paint must remain affine. Source and output LOD must preserve geometry, UVs,
  raw alpha, packed alpha and full-region coverage. Nonuniform triangle labels
  must match every overlapping original region.
  Unchanged neighbors must keep their complete LOD state.
  Opaque metadata rejects.
  Native positions, shared samples and texture fields must remain exact.
  Normal inputs must pass the native arithmetic and conditioning checks.
  Normal bits and final pixels can differ after retiling.
- Source paint must be representable as native float32 alpha from 0 to 255.
  **Exact fields** preserves raw alpha and the same native packed-alpha field
  under all four rounding profiles. Each output triangle must retain the original flags and, with `$surfaceprop2`,
  the original collision-material alpha class over its complete area. A triangle
  that crosses incompatible source regions rejects. Edge-only contacts do not
  transfer labels. Rounding-dependent collision classifications reject.
- Retiling requires direct static `LightmappedGeneric` or plain
  `WorldVertexTransition` materials. Both transition layers use their original
  textures and the primary mapping size. Texture inputs must be untransformed,
  ordinary single-frame VTFs with positive power-of-two dimensions no larger than 32768. Material and texture references
  use case-insensitive lookup.
  Use relative names without extensions or a `materials/` prefix.
  `LightmappedGeneric` can use `$envmap env_cubemap` for
  [scene reflections](reflections.md). An optional static `$detail` layer supports blend modes 0–3 and a factor from
  zero to one. Its scale must be an exact native float, written without an
  exponent in at most 32 characters. Omitted scale uses the native value 4.
  Each scaled UV sample must stay exact; some otherwise valid scales reject.
  Patch materials, other blend shaders, base transforms, animated or runtime base textures
  and unsupported resources reject. Changed source images or materials require
  another preview before Apply.
- **Retile grid cells** requires an exact planar base with a rectangular cage in
  its base-plane chart. Curved, warped, folded and overhanging surfaces can pass.
  Exact 3D checks reject collapsed triangles, self-intersection, overlap and extra
  contacts. Connected originals share the same base chart and preserve complete
  native seam polylines and corner positions. Output base domains keep exact
  coverage; world triangles need not share one height projection.
  Source and output positions must agree across native and compiler arithmetic.
  Local normals and native edge/corner smoothing must remain finite and usable.
  Paint retains each original triangle's raw and packed blend fields. Texture
  rules match **Retile flat terrain**.
  Unchanged curved neighbors keep their authored grids and metadata.
  **Split neighboring terrain as well** permits whole retiling of required selected
  noncrossing full-edge neighbors. Missing authorization, incompatible density,
  native corner limits, uncertain normals or failed field checks reject the cut.
  Each retained cell adds 32 native triangles. Powers 2–4 share output and work
  limits.
- **Retile grid cells** and **Retile surface triangles** can use exact equivalent
  source/output LOD. Fine sample positions stay fixed, except for the discarded
  source case and certified windows below. All patches must preserve full base coverage. Changed maximal LOD triangles must match every fine
  triangle field with positive base-area overlap. Different local maps can qualify
  when all overlapping fields agree exactly; other triangles may stay curved.
  Nonuniform paint and triangle labels must retain their original fields. Actual
  maximal collision triangles must retain their primary or secondary material
  regions. **Both sides** and whole-neighbor partitions require whole equivalence
  when coarsened. A one-sided source can also
  use strictly discarded coarsening or movement: every affected triangle must
  stay fully beyond the cut tolerance in authored and all native profiles.
  Exact 3D self-intersection, contact and normal checks apply to folded surfaces
  and mixed components; no shared world-height projection is required.
  Retained/output movement requires certified windows. Other layouts reject it.
  Unchanged neighbors can retain distinct authored and native surfaces. Their
  native fine/maximal geometry must agree, and their complete native LOD state
  must stay identical.
- **Retile surface triangles** requires a planar base with a convex cage in its
  exact coordinate chart. It shares the geometry, paint, texture, normal and
  contact checks of **Retile grid cells**. Output must fit native edge
  and corner limits with the same LOD certificates. Skew quarter grids, high-valence
  corners, unrepresentable raw paint and changed native packed fields in
  **Exact fields** can refuse. The error names the unrepresentable field.
  **Native float** and **Nearest byte** do not relax geometry, UV, triangle-label
  or collision-material checks.
- Retiling preserves explicit nonzero editing directions and their source vector,
  distance and offset fields. Original samples stay exact; new samples use the
  same piecewise-linear fields without normalization. This requires zero elevation
  and exact native component arithmetic. Mixed zero/nonzero editing normals,
  newly zero normals, changed field breaks or changed geometry reject.
- Clipping accepts a valid ten-word VMF allowed-vertex cache. New patches reset
  present caches and keep absent caches absent. Malformed caches reject the cut.
  Native LOD masks still pass all checks.
- Terrain cuts accept 16 sources, including partitioned neighbors, and 128 output patches. Unsupported bindings,
  notes, native mask states and opaque payloads reject before the map changes.
- Numerically uncertain cuts reject. They do not move retained points to fit
  the new patch cages.
- Select one child in **Solids** mode, or the whole `func_detail` entity.
  Targeted crossing brushes and explicitly authorized required neighbors can
  change. Runtime brush-model terrain rejects.
- A connected cut checks at most 128 neighboring faces. Terrain and resolved
  instance context share a 64 MiB snapshot budget.
- Invalid, collapsed or excessively thin results reject before the map changes.

<!-- page-nav -->

---

[← Brushes and transforms](brushes.md) · [Manual](README.md) · [Polygon brushes →](polygon-brushes.md)
