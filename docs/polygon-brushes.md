[← Manual](README.md)

# Polygon brushes

Extrude a custom outline into ordinary editable brushes.

1. Click **Draw polygon** in the tool rail.
2. Click a surface in 3D or the grid in **Top**, **Front** or **Side**.
   The direction follows the active grid until you set **Direction** or
   **Starts at**, or place the first corner.
3. Click the other corners around the outline. The brushes appear after the third corner.
4. Set the **Depth** and the **Material**.
5. Click **Create brushes** or press <kbd>Enter</kbd>.

![A concave outline extruded into an L-shaped solid](images/polygon-brush.png)

The outline closes by itself. Do not click the first corner again. Corners snap
to the grid while snapping is on.

- <kbd>Backspace</kbd> or **Undo corner** removes the last corner.
- Edit a coordinate under **Corners**. Complete both fields to see the preview.
- A surface pick uses the closest axis and builds outwards. Set **Depth**
  yourself to choose the sign. Negative values build along the negative axis.
- **Start again** clears the outline and resets the plane and depth.
  **Cancel** or <kbd>Escape</kbd> closes the tool.

## Limits

- 3–64 distinct corners; depth at least 0.125 units.
- Geometry must stay within ±65536 units.
- Crossing edges, touching nonadjacent edges and collinear corners reject.
- Concave outlines become separate convex brushes.
- Holes, curves and oblique drawing planes are unavailable.

<!-- page-nav -->

---

[← Hollow, carve and clip](brush-tools.md) · [Manual](README.md) · [Vertices, edges and faces →](components.md)
