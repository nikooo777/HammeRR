[← Manual](README.md)

# Polygon brushes

Extrude a custom outline into ordinary editable brushes.

1. Click **Draw polygon** in the tool rail.
2. Click in a view to place the first corner. In 3D, click a surface to draw on it.
   Top, Front and Side views draw at the height of the grid.
3. Click the other corners around the outline. The brushes appear after the third corner.
4. Set the **Depth** and the **Material**.
5. Click **Create brushes** or press <kbd>Enter</kbd>.

![A concave outline extruded into an L-shaped solid](images/polygon-brush.png)

The outline closes by itself. Do not click the first corner again. Corners snap
to the grid while snapping is on.

- <kbd>Backspace</kbd> or **Undo corner** removes the last corner.
- Type exact coordinates in the **Corners** list, or remove a corner there.
- A negative **Depth** builds towards the other side. **Direction** and
  **Starts at** move the drawing plane.
- **Start again** clears the outline. **Cancel** or <kbd>Escape</kbd> closes the tool.

## Limits

- 3–64 distinct corners; depth at least 0.125 units.
- Geometry must stay within ±65536 units.
- Crossing edges, touching nonadjacent edges and collinear corners reject.
- Concave outlines become separate convex brushes.
- Holes, curves and oblique drawing planes are unavailable.

<!-- page-nav -->

---

[← Hollow, carve and clip](brush-tools.md) · [Manual](README.md) · [Vertices, edges and faces →](components.md)
