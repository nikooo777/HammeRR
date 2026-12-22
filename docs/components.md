[← Manual](README.md)

# Vertices, edges and faces

Reshape a brush through its corners, edges or faces.

## Pick corners, edges and faces

1. Select one or more brushes.
2. Click **Reshape brushes** in the tool rail. The **Reshape** panel opens beside the viewport.
3. Choose **Edges**, **Corners** or **Faces** next to **Pick**.
4. Click the parts in the viewport.

<kbd>Ctrl</kbd>+click adds or removes a part. Empty space clears the selection.
Blue corners and edges can be picked through surfaces. A face click takes the
visible surface. Open the list at the bottom of the panel to choose parts by name.

With several brushes selected, **Brush** limits the tool to one of them. **All**
returns to every selected brush.

## Move

1. Set **Action** to **Move**.
2. Drag an arrow or a square in the viewport. Release it to apply the move.

To move by an exact distance, enter **Move by**, check the preview, then press
<kbd>Enter</kbd> or click **Apply move**.

**Snap to the grid** controls snapping. Enable **Keep textures at corners** to
attach textures during the change.

A face must remain flat, and the brush must remain convex.
Moving one box corner often fails; move an edge or the entire face instead.

## Scale and rotate

1. Set **Action** to **Scale** or **Rotate**.
2. Enter scale factors above 0, or angles around the world axes. The viewport shows the result.
3. Set **Around** to **Center of the selection** or **World position**.
4. Click **Apply scale** or **Apply rotation**.

Corners that are not selected stay in place.

## Merge corners

1. Set **Action** to **Merge corners**.
2. Select at least two corners per brush.
3. Choose **Between the corners**, **Another corner** or **World position**.
4. Click **Merge corners**. To check the shape first, click **Preview**.

Collapsed faces are removed. Surviving faces retain their IDs and materials.
**Keep textures at corners** preserves supported texture attachment.

## Split and raise

1. Set **Action** to **Split and raise**.
2. Select one face or edge per brush. The preview appears.
3. Set **Raise**.
4. Click **Split and raise**.

A raised center or midpoint creates new triangular faces.
The original corners remain fixed. While a preview is shown, click
**Discard preview** to choose other parts.

## Roof ridge

1. Set **Action** to **Roof ridge**.
2. Select a four-corner face. The preview appears, with the ridge along the longer side.
3. Choose the ridge direction.
4. Set its height.
5. Optionally enable **Keep roof texture at corners** or **Keep neighboring textures at corners**.
6. Check the shape and the brush count, then click **Apply ridge**.

![A chapel roof raised from a flat block, with its height set in the Reshape panel](images/tool-reshape.png)

**Keep roof texture at corners** attaches the original texture to both slopes.
**Keep neighboring textures at corners** independently attaches the extended
neighboring faces. It divides the result into convex brush pieces with real
triangular exterior faces. Preview reports **Output brushes** and **Added
brushes**; Apply selects the resulting exterior faces in one Undo step.
With this option off, neighboring faces keep their original projections.
Manual cubemap bindings on a split world/detail top face follow both roof faces.
With neighbor attachment, bindings follow every replacement exterior triangle.
Preview shows **Cubemap samples** and the before/after
**Changed face bindings** counts. Retained instance ordering expands
a replaced world brush into its fragments at the original compilation slot.
Use [Flat partitions](partitions.md) to divide a face before choosing a result.

## Limits

- 16 brushes, 512 selected components and 64 faces per brush.
- Split and ridge heights are 0.125–4096 units.
- Neighbor attachment requires known solid materials on world, `func_detail`, `func_brush` or `func_wall` brushes. Liquid, clip and controller brushes reject.
- Neighbor attachment permits 256 fragments. Overlays and other unsupported face
  bindings, attached measurements, source brush notes, retained origin volumes
  and unknown metadata reject this conversion.
- Terrain uses its own [editing tools](terrain.md).
- Twisted, collapsed, concave or unrepresentable texture results reject before Apply.

<!-- page-nav -->

---

[← Polygon brushes](polygon-brushes.md) · [Manual](README.md) · [Flat partitions →](partitions.md)
