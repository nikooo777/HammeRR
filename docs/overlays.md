[← Manual](README.md)

# Overlays

Put a sign, poster, stain or road marking on a wall, floor or terrain. Use a [decal](#place-a-decal) for a mark from one point in CS:S, or a [water transition](#place-a-water-transition) to blend a shoreline.

## Place an overlay

1. Click **Place overlay** in the tool rail, or open **Brush → Place overlay…**.
2. Click **Browse materials…** and choose a material. The browser opens at the **Decals** kind.
3. Click a wall, a floor or terrain. The overlay appears upright at its texture size.
4. Click again to move it. Set **Width**, **Height** and **Rotation** to change it. **Keep proportions** matches the height to the width.
5. Press **Enter** or click **Add overlay**. Click another surface to place the next one.

An overlay that reaches past the edge continues on connected faces in the same plane.
**Texture size** restores the size of the picture. Press **Esc** to discard the overlay and close the tool.

![Ivy placed on the chapel tower from the Place overlay panel](images/tool-overlay.png)

## Cover whole faces

1. In face mode, select up to 64 world or `func_detail` faces. Include a quad to set the projection axes.
2. Open **Fit overlays to faces…**, then choose **Material** and an optional **Name**.
3. Set **Render order**, texture ranges and fade distances.
4. Click **Fit to faces**. Check the projection and face count.
5. Click **Apply overlay**. Use **Cancel** to discard the draft.

Select coplanar faces that face the same direction. Joined or sculpted terrain can share an overlay when the base quads have a common plane. On sculpted terrain, the fit uses the base plane and the projection follows the displaced surface.

In **Textured** view, supported materials appear on the bound faces. Unbound gaps stay clear. Preview errors appear in the viewport status. Compile and play to check the game result.

For a referenced map, refresh and enable **Instance contents** in the parent.
An unnamed child overlay follows its placement and its own bound faces.
Open the child to edit it. Parent and child projections share the preview limits.

![One native overlay spans two panels and leaves the unbound gap clear](images/overlay-native.png)

## Refit or rebind

To fit the same faces again:

1. Select one overlay and open **Fit overlays to faces…**.
2. For multiple bound faces, choose a quad under **Reference face**.
3. Click **Refit to its faces**, then **Apply refit**.

To use different faces:

1. Select the destination faces and open **Fit overlays to faces…**.
2. Expand **Move an existing overlay here** and choose the overlay.
3. Click **Preview move**. Check the old and new face counts.
4. Click **Move overlay**.

Both operations keep the overlay identity, settings and connections. Use **Undo** to restore the prior fit.

**Clip**, **Carve** and terrain triangle removal carry the bindings to surviving source fragments within the projection. New cut faces do not inherit the overlay. An edit that removes all projected coverage fails. Refit after moving the bound faces.

## Edit corners

1. Select one overlay and open **Fit overlays to faces… → Edit corners**.
2. Edit **Corner 0** through **Corner 3** in local U/V coordinates.
3. Click **Preview corners**. To drag a cyan corner, click **Drag in the viewport**.
4. Click **Apply corners**. **Cancel** restores the draft from before the drag.

Corner edits keep the bindings and projection axes. Crossed or collapsed corners fail.

## Place a water transition

1. Select the receiver faces, such as a bank beside a pool.
2. Open **Fit overlays to faces…** and set **Type** to **Water transition**.
3. Choose **Material** and set the **Texture** U and V ranges.
4. Click **Fit to faces**, then **Apply water transition**.
5. Compile and play to check the transition.

Each new helper stores one projection. Use the same refit, rebind and corner
controls as for a regular overlay. Clip, carve and terrain triangle removal
retain the projected bindings. Imported helpers with several projections
compile with all their records and need a separate tool to edit their layout.

## Place a decal

1. Click **Place entity** and choose `infodecal`.
2. Enter a material, for example `decals/arrow_left`, or click **Browse materials…**.
3. Click a solid world or `func_detail` brush face in the 3D view.
4. Compile and play to see the decal.

The point is the decal's origin. CS:S chooses nearby receivers and can project onto more than one face. A named decal needs activation through entity I/O. Custom materials must be mounted when you play or included in a [portable VMF](portable-maps.md).

## Limits

- Fit uses root world and detail faces. A terrain target uses its displaced face. Folded or overlapping terrain and visible saved instance references block terrain fitting.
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
