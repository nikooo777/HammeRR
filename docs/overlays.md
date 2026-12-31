[← Manual](README.md)

# Overlays

Put a sign, poster, stain or road marking on a wall, floor or terrain. Use a [decal](#place-a-decal) for a mark from one point in CS:S, or a [water transition](#place-a-water-transition) to blend a shoreline.

## Place an overlay

1. Click **Place overlay** in the tool rail, or open **Brush → Place overlay…**.
2. Click **Browse materials…** and choose a material. The browser opens at the **Decals** kind. A click in the [asset panel](asset-panel.md) works too.
3. Click a wall, a floor or terrain. The overlay appears upright at its texture size.
4. Click again to move it. Set **Width**, **Height** and **Rotation** to change it. **Keep proportions** matches the height to the width. A size that you set stays when you choose another material.
5. Press **Enter** or click **Add overlay**. Click another surface to place the next one.

An overlay that reaches past the edge continues on connected faces in the same plane.
CS:S shows an overlay only when its corners run clockwise. The editor saves them that way and stores the **Down** range from 1 to 0, which keeps the picture upright. The compiler corrects older overlays.
**Texture size** restores the size of the picture. Press **Esc** to discard the overlay and close the tool.

![Ivy placed on the chapel tower from the Place overlay panel](images/tool-overlay.png)

## Cover whole faces

1. Open **Brush → Materials → Fit overlays to faces…**, or choose **Fit to faces** in the **Overlays** panel.
2. Choose a material.
3. Click a face. Hold **Ctrl** and click to add up to 64 world or `func_detail` faces. Include a quad to set the projection axes.
4. The overlay appears upright at once. Set a **Name**, or open **Texture and fading** for the texture range, the order and the fade distances.
5. Press **Enter** or click **Apply**. Press **Esc** to discard it and close the tool.

Select coplanar faces that face the same direction. Joined or sculpted terrain can share an overlay when the base quads have a common plane. On sculpted terrain, the fit uses the base plane and the projection follows the displaced surface.

In **Textured** view, supported materials appear on the bound faces. Unbound gaps stay clear. Preview errors appear in the viewport status. Compile and play to check the game result.

Terrain fitting checks joins against saved instances. Save or discard any
pending instance edit first. Preview again if a source file changes.

To see a child overlay, refresh and enable **Instance contents** in the parent.
The child overlay follows its placement and bound faces.
If you name it, the compiled accessor uses the [placement name scope](instances.md#names-and-parameters).
Open the child to edit it. Parent and child projections share the preview limits.

![One native overlay spans two panels and leaves the unbound gap clear](images/overlay-native.png)

## Change an overlay

1. Open **Brush → Materials → Edit overlays…**, or right-click an overlay and choose **Edit overlay…**.
2. Click an overlay in the view or in the list. Search the list by name or material.
3. Drag a cyan corner in the view, or open **Exact corners** and type the positions.
4. Press **Enter** or click **Apply**. Press **Esc** during a drag to put the corner back.

![Cyan corners on an overlay and the list of overlays beside the view](images/tool-overlay-edit.png)

Crossed or collapsed corners are refused.

| Button | Result |
| --- | --- |
| **Refit to its faces** | Stretches the overlay over its faces again. With several faces, choose the one that sets the direction under **Refit to**. |
| **Move to other faces…** | Click the new faces, then apply. |

If a moved face no longer matches the corners, select **Refit to its faces**.
Click **Refit overlay** to apply the new projection or **Cancel refit** to keep the old one.

Both tools turn the picture upright and keep the name, settings and connections of the overlay. A mirrored picture stays mirrored. Use **Undo** to go back.

**Clip**, **Carve** and removing terrain triangles keep the overlay on what remains of its faces. New cut faces do not get the overlay. An edit that removes all of its area fails. Refit the overlay after moving its faces.

## Place a water transition

1. Open **Fit overlays to faces…** and set **Type** to **Water transition**.
2. Choose a material.
3. Click the receiving faces, such as a bank beside a pool.
4. Open **Texture and fading** to set the texture range, then click **Apply**.
5. Compile and play to check the transition.

Each new helper stores one projection. Change it with **Edit overlays…** like any
other overlay. Clip, carve and removing terrain triangles keep its faces. Imported
helpers with several projections compile with all their records and need a separate
tool to edit their layout.

## Place a decal

1. Click **Place entity** and choose `infodecal`.
2. Enter a material, for example `decals/arrow_left`, or click **Browse materials…**.
3. Click a solid world or `func_detail` brush face in the 3D view.
4. Compile and play to see the decal.

The point is the decal's origin. CS:S chooses nearby receivers and can project onto more than one face. A named decal needs activation through entity I/O. Custom materials must be mounted when you play or included in a [portable VMF](portable-maps.md).

## Limits

- Fit uses root world and detail faces. A terrain target uses its displaced face. Open the child map to bind its faces. Folded or overlapping terrain blocks fitting.
- The editor projects plain LightmappedGeneric and UnlitGeneric textures onto opaque authored surfaces. Terrain preview requires a parallelogram base. Use the game for fades, decal projection, and installed shader effects.
- Water transitions use the selected faces and fixed render order. They have no runtime name or distance fades. Older shoreline helpers with legacy side lists keep their original data.
- Keep each projection and its targets in the [compile region](compile-regions.md).
  A projection can cross seams between terrain patches or parts of a pool.
  A cut through the projection stops the build. Keep the full projection
  on exposed faces. Do not leave a gap below it.
- Stock CS:S draws overlays on world, detail and terrain surfaces. Brush-model overlays require client support.
- Decal placement uses planar brush faces and supports static LightmappedGeneric, UnlitGeneric and DecalModulate decal assets.

<!-- page-nav -->

---

[← Linked paths](path-authoring.md) · [Manual](README.md) · [Prefab library →](prefabs.md)
