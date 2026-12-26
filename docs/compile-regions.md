[← Manual](README.md)

# Compile regions

Save up to 64 boxes in the VMF. Build one box or a set of up to eight.
The compiler seals the outside of the selection. It keeps gaps outside
and adds no walls between adjoining boxes. The source map stays intact.

## Save or switch regions

1. Open **Compile region…** or **Region build…**.
2. If boxes exist, choose **Edit a box**. In **Region**, select a box or **New region…**.
3. For a new box, enter a unique **Name**. The first name is optional.
4. Enter **Minimum** and **Maximum**, or click **Use selection or map bounds**.
5. Select **Build only this region**.
6. Click **Preview**, then **Show in view**. Check the orange box.
7. Click **Apply region**. Save the VMF to keep the regions.
8. Compile. Check **Compile scope at build start** in **Build results…**.

Adding or editing a box selects it alone. **Cancel** discards the preview.
Compile regions are separate from the editor's [working region](working-region.md).

**Use selection or map bounds** rounds the corners out to whole units.
It widens thin selections to at least 16 units on each axis.
You can enter exact fractions, such as `128.25`. If a boundary would
move in the BSP, align it to the grid or move it clear of nearby faces.

## Build several boxes together

1. Open **Compile region…** or **Region build…**. Select **Build a set**.
2. Select **Build only the marked regions**. Click the rows to change the set.
3. Click **Preview**, then **Show in view**. Check all orange boxes.
4. Click **Apply set**. Save the VMF to keep the selection.
5. Compile. Check the box coordinates in **Build results…**.

Each box must include open space. Put a point entity in open space in
each separate area. Walls can divide two boxes even if they touch.
Overlapping boxes include each object only once.

## Return to full-map builds

In **Build a set**, clear **Build only the marked regions**.
Click **Preview**, then **Apply set**. The selection stays in the map.
For one box, clear **Build only this region**, preview and apply.

## Remove a saved region

1. Choose **Edit a box**. Select the box in **Region**.
2. Click **Remove region…**. Check the name and the effect on builds.
3. Click **Remove**. Other selected boxes stay active.
   Removing the last active box restores full-map builds.

> [!WARNING]
> **Clear all…** followed by **Remove** deletes all imported region metadata.
> Use it only if you cannot edit the imported boxes. If the editor offers
> to repair invalid bounds, enter new corners instead.

## Include terrain and liquids

Align cuts across joined terrain. Use overlapping boxes for an L-shaped cut.

1. Use structural world brushes for water and opaque slime. Keep the
   ceiling clear of the horizontal surface. Keep all overlay projections
   and their target faces.
2. Cut up to 16 world or `func_detail` terrain brushes. Each must have
   one power-2, 3 or 4 displacement. Keep the full thickness of the brush
   and the displaced grid.
3. Put the boundaries at coordinates the BSP can store exactly.
   The build selects the cut from the boundary positions.

- Cut a rectangular floor, ceiling or wall along either axis of its base.
  Use the top and bottom of the box to cut a wall to height.
- For ramps, use a rectangular base in the top view.
  Keep all offsets vertical. Include the full height.
- One boundary can cut an isolated skewed quad if all offsets stay
  parallel to the cut plane.

The build can keep up to eight rectangles from one terrain brush.
They can share edges and corners. For a gap, leave enough space for
the terrain edges to stay separate at BSP precision.

- For terrain, align the cuts across each join. Parts of one face
  share the detail prop count for the retained area and one cubemap.
  An overlay can cross new patch edges. Keep its complete projection
  inside the cut on each target face.
- Boxes can overlap to make an L-shaped pool or a step in the floor.
  Keep open water or slime in each part. All parts of a face keep
  its cubemap binding. An overlay or water transition can cross the seam
  between parts. Keep the full projection on exposed faces.

To build an underwater area, put the ceiling below the surface. Collision
ends at the ceiling. Fog and buoyancy use the original water level.
Keep part of the original surface directly above the box. The build keeps
its material and cubemap binding. It draws no new liquid surface.

| Boundary | Cut in the build copy |
| --- | --- |
| One midpoint at power 3 or 4, or one quarter line at power 4 | **Grid** keeps the original sample spacing. |
| Two to four grid lines | Keep a band or rectangle. **Grid** keeps aligned 8×8 or 4×4 tiles. **Cells** uses 2×2 or single cells for smaller tiles. |
| Other single grid lines | **Cells** makes one power-2 patch per cell. Wide sculpted bands can use 2×2 tiles. |
| A cut between grid lines | **Flat** keeps a planar sheet. **Fragments** splits the original triangles to keep relief and paint. |
| Several cuts with at least one between grid lines | **Fragments** cuts all sides at once. Half-cell cuts can use quarter cells. |

An isolated planar window can stay in one **Flat** patch. Each connected
set can split up to 16 brushes into 128 patches, including neighbors.
The build can generate up to 512 terrain patches. Inexact cuts stop the build.
If **Fragments** needs too many patches, move the boundaries to grid lines
or keep a smaller area.

For connected cuts, use the same view for each rectangle.
Match the corners exactly. You can join two small edges to one long edge.
The brushes can have different powers. If one grid window needs **Cells**,
all connected cuts use **Cells**. The build checks the seam at each
level of detail.

Whole neighbors can touch the cut brushes at edges and corners.
If a row shares one cut plane, the build can divide whole neighbors
on the opposite edges to keep the seams intact.

- **Grid** can divide a flat power-4 neighbor beside a short power-4 quarter.
- **Cells** can divide matching power-2 or power-3 neighbors.
- **Fragments** can divide matching power-2 neighbors.

You can leave a neighboring patch outside the box if the cut removes
the complete shared edge or corner. Leave a gap between the retained
patch and the omitted neighbor. The original seam must be valid.
For [instances](instances.md), save an active region in the child to limit
each copy. The compiler selects objects in child coordinates before placement.
Only the parent adds a seal. Put terrain and liquid cuts in the parent region.
Keep linked objects together. Review exclusions before you collapse a copy.
If a cut fails, include the complete terrain or disable the region.

Keep the pivot of each [stationary water box](water.md#water-boxes)
inside the region. This also applies to instances. Cut the sides or bottom
to keep one box. CS:S uses the top of the box to set the water level.
Keep the ceiling at or above that level. If the whole volume is inside
the region but its pivot is outside, the build omits it and gives a warning.

For moving water, include the pivot and the complete travel path, or
exclude both. Keep each detail or brush-model liquid whole.

## Include overlays and visibility helpers

Retain complete overlay projections, all required target surfaces and supported visibility helpers.
A marker position alone does not establish that the helper is included safely.

## Limits

- Builds capture the committed region at job start.
- Use up to 64 UTF-8 bytes per new name. Names are case-insensitive.
- For sets, align the exposed boundaries to the grid. Keep distinct parallel
  seal planes more than 0.2 units apart. A seal can have up to 512 brushes.
- A region can hide a leak. Disable it before the final build.
- Drafts, source changes and incompatible bindings require another review.
- Region builds retain source data outside the box.
- Missing retained dependencies, unsupported intersections or leaks stop publication.

<!-- page-nav -->

---

[← Build recipes](build-recipes.md) · [Manual](README.md) · [Generated reflections →](reflections.md)
