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

## Extend a corridor from a wall

1. Select one room brush or one vertical face. Click **Draw polygon**.
2. Expand **From wall**. If you selected the brush, choose a **Wall**.
3. Set **Length**. Leave **Width** empty for the full wall, or set a
   smaller width. A positive **Offset** moves the corridor to your right
   as you look out of the room.
4. Set **Material**. Click **Use wall**. Check the four corners.
5. Click **Create brushes**. For each additional corridor, select the
   original room again and repeat steps 1–5.
6. Select the room and its corridors. [Open the shared faces](brush-tools.md#connect-a-room-and-a-corridor)
   or [cut doors and windows](brush-tools.md#cut-a-window-beside-a-door).

![Editor cutaway of a room with a diagonal corridor and a straight corridor. The ceilings and lintels are hidden.](images/corridors-from-walls.png)

The corridor starts at the wall, even on a diagonal. It keeps the room’s
bottom and top heights. Grid snap does not move the four corners.
**Start again** returns to the wall settings.

Use a convex world brush with vertical walls, a flat top and a flat bottom.
The corridor must fit on the wall. The two brushes remain independent.

## Limits

- 3–64 distinct corners; depth at least 0.125 units.
- Geometry must stay within ±65536 units.
- Crossing edges, touching nonadjacent edges and collinear corners reject.
- Concave outlines become separate convex brushes.
- Holes, curves and oblique drawing planes are unavailable.

<!-- page-nav -->

---

[← Hollow, carve and clip](brush-tools.md) · [Manual](README.md) · [Vertices, edges and faces →](components.md)
