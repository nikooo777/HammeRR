[← Manual](README.md)

# Spatial guides

Measure clearances, heights and distances, and keep the ones you need.

## Measure

1. Click **Measure** in the tool rail, or open **View → Measure**.
2. Click two points in the viewport. In 3D, click surfaces.
3. Read the distance in the side panel, in units and in meters.
4. Keep clicking to measure again. Click **From** or **To** to choose which point the next click moves.
5. Click **Keep as ruler** to save the ruler in the map, or **Done** to close the tool.

## Edit saved rulers

1. Open **View → Rulers and reference plane…**.
2. Select a ruler, or click **New ruler** and enter **Name**, **Start** and **End**.
3. Click **Preview**.
4. Use **Pick start…** or **Pick end…** to choose a visible surface point.
5. Click **Frame** to inspect the ruler.
6. Click **Apply** to save it.

![A saved height guide at the courtyard doorway](images/doorway-measurement.png)

The gold line is the distance. Red, green and blue segments show signed X, Y and Z components.
Use **New ruler**, **Delete** and **Show guides** to manage rulers.

## Follow an entity

1. Preview a ruler.
2. Select the entity, or enter `entity:<id>` under **Start** or **End**.
3. Click **Attach to origin**, then **Apply**.

Use **Attach here** to keep the current offset from the entity as it moves and turns.
**Detach** leaves the point where it is now.
**Use stored position** replaces an attachment that no longer resolves with its last coordinates.

## Follow a brush or terrain surface

1. Preview a ruler.
2. Click **Pick start…** or **Pick end…**, then pick the surface point.
3. Click **Attach to surface** under that point.
4. Click **Apply**.

The endpoint follows compatible moves, rotations and surface edits. It retains the picked point, including points between vertices.

## Use a reference plane

1. Expand **REFERENCE PLANE**.
2. Choose **Orientation**, or enter **Origin**, **Normal** and **Grid X axis**.
3. Set **Grid spacing** and **Size**. The grid X axis must be perpendicular to the normal.
4. Select **Use the plane**, **Show its grid** and, if needed, **Snap to its grid**.
5. Click **Apply plane**.
6. Preview a ruler. Use **Pick on plane…** under **Start** or **End**.

The grid draws over geometry. Snapping uses the plane axes. **Size** sets the displayed area; picks can extend beyond it.
**Reset plane** restores the disabled default. **Reload plane** replaces the form with current settings.

![An oblique reference grid and saved rulers beside a cottage](images/spatial-guides.png)

## Limits

- Rulers and their attachments persist in the VMF. Visibility and the reference plane are session-local. New/Open clears the plane.
- Surface picks remain world points until you attach them. Model mesh points cannot become surface attachments.
- Brush attachments require stable face and vertex identities. Terrain attachments require the same grid, triangle and cage identities.
- Local attachments follow origin and rotation, not model scale, parenting or animated bones.
- Missing or ambiguous targets show unavailable measurements rather than invented distances.
- Reference planes guide ruler picks. They do not change brush drawing or object transforms.
- Up to 128 measurements; names are limited to 80 characters.
- **Cancel** discards only the owned preview. Applied edits remain undoable.

<!-- page-nav -->

---

[← Working region](working-region.md) · [Manual](README.md) · [Recent maps →](recent-maps.md)
