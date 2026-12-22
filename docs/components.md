[← Manual](README.md)

# Vertices, edges and faces

Reshape a brush through its corners, edges or faces.

## Pick components

1. Select brushes.
2. Open **Reshape brushes…**.
3. Set **Brush** to one brush or **All selected**.
4. Choose **Corners**, **Edges** or **Faces**.
5. Click **Pick in the viewport**.
6. Click components to select them.

<kbd>Ctrl</kbd>+click toggles a component. Empty space clears the selection.
Choosing a brush can **Work on it**, **Add it** or **Leave it out**, so you can build your own set of brushes.
**Stop picking** returns to object picking.

## Move

1. Choose **Move**.
2. Enter **Move by**.
3. Click **Preview move**.
4. Click **Apply move**.

**Show move handles in the viewport** lets you drag instead. Release a drag to apply it.
**Snap to the grid** controls component snapping.
Enable **Keep textures at corners** to attach textures during the change.

A face must remain flat, and the brush must remain convex.
Moving one box corner often fails; move an edge or the entire face instead.

## Scale and rotate

1. Choose **Scale** or **Rotate**.
2. Enter positive scale factors or world-axis rotation angles.
3. Under **Pivot**, choose **Center of the selection** or **World position**.
4. Preview the result.
5. Apply the result.

Unselected corners remain fixed.
**Discard preview** restores the prior component selection.

## Merge corners

1. Choose **Merge corners**.
2. Select at least two corners per brush.
3. Choose **Between the selected corners**, **Another corner of the brush** or **World position**.
4. Click **Preview merge**.
5. Click **Merge corners**.

Collapsed faces are removed. Surviving faces retain their IDs and materials.
**Keep textures at corners** preserves supported texture attachment.

## Split and raise

1. Choose **Split and raise**.
2. Select one face or edge per brush.
3. Set **Raise**.
4. Click **Preview split**.
5. Click **Apply split**.

A raised center or midpoint creates new triangular faces.
The original corners remain fixed.

## Roof ridge

1. Choose **Roof ridge**.
2. Select a four-corner face.
3. Choose the ridge direction.
4. Set its height.
5. Optionally enable **Keep roof texture at corners** or **Keep neighboring textures at corners**.
6. Click **Preview ridge** and inspect the shape and brush counts.
7. Click **Apply ridge**.

![A flat brick top raised into two tiled roof slopes](images/roof-ridge.png)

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
