[← Manual](README.md)

# Instance contents

View and edit shared objects while the parent map stays open.

1. Create a saved [instance reference](instance-authoring.md).
2. Open **Instance contents…**.
3. Click **Load contents**.
4. Read dependency, content and unsupported-feature diagnostics.
5. Enable **Instance contents** in **Overlays**.
6. Click **Frame** to inspect the resolved geometry.

Refresh reads the saved VMFs. It checks brush-model materials, pivots and initial poses.
Display, picking and framing load supported static-prop assets through the normal model cache.
You can [place a parent prop on the loaded surfaces](placement.md#place-a-prop-on-an-instance).
**Cancel loading** stops the read. **Clear** removes the prepared reference display.

![Three transformed references to one arch assembly](images/instance-assemblies.png)

## Show surfaces and lights

1. Set the view to **Textured**. Enable **Instance contents**.
2. Use **Map lights** to include child point, spot and sun lights.
3. Select **Detail** to use normal maps with [authored lighting](lighting-preview.md).

The parent and child share materials, light limits and surface shading.
Each placement uses its own resolved values and spotlight targets.
Click a child brush, terrain patch, marker or model to select its outer reference.

## Show child sprites

1. In the child, create an `env_sprite`. Set **Sprite Name** and **Scale**.
2. To change the image per placement, use [a parameter](instances.md#entity-values-per-reference) such as `$Image`.
   Set a parent slot to `$Image sprites/glow01.spr`.
3. Save the child. Refresh the parent. Enable **Instance contents**,
   **Sprites** and **Sprite colors and glow** in **Overlays**.
4. Use [Material time](sprite-guides.md#play-an-animated-sprite) to sample a frame.

To name a sprite, set **Name** to `lamp` or bind the whole field with
`$Lamp`. With **Prefix** and **Fix Up Name** set to `west`, a slot value
of `$Lamp glow` gives `west-glow`. Use a unique [final name](instances.md#names-and-parameters).

Enable **Start on** to show a named sprite at spawn. An unnamed sprite
starts on. To set this flag per reference, set `spawnflags` to `$Start`
in the child. Use `$Start 1` for on or `$Start 0` for off.

Use zero final angles and a centered sprite. The parent shares the
[image limits](sprite-guides.md#limits) with its children. Click the marker
to select the outer reference.

## Show markers

1. In **Overlays**, enable **Entity helpers**. Enable **Entity icons** for icons.
2. Select the reference to see its spotlight cones and sun direction.
3. Click **Frame**. This also works for a child that has only markers.

Markers include lights, spotlight targets, lighting origins, player starts,
fog controllers and cubemap samples. Enable **Guide models** for player models declared in the FGD.

## Show runtime objects

1. Enable **Instance contents**. Load the contents after each child file change.
2. Enable **Entity helpers** for markers or **Guide models** for FGD models.
3. For [ropes](ropes.md#preview-a-rope), click **Prepare preview** after loading the child.

The preview shows the authored scene. It does not run game inputs or scripts.

## Show props

1. Save [static props](instances.md#static-props-per-reference) or [runtime props](instances.md#runtime-props-per-reference) in the child. Set any parameters on the parent reference.
2. Return to the parent and click **Load contents**.
3. Enable **Instance contents** in **Overlays**.
4. Click a displayed prop to select its outer containing reference.
5. Click **Frame** to include the posed model bounds.

Repeated and nested references show the same supported meshes, skins and materials as root props.
Use **Reload models** after model files change. Use **Reload material assets** after material files change.

![Two nested cabinet meshes selected through their containing reference](images/instance-prop-preview.png)

## Edit a child in the parent

1. Click **Load contents**. Enable **Instance contents** in **Overlays**.
2. Expand **Edit instance map**. Select a **Map**, including a nested file.
3. Select up to 64 objects. Click a selected row to remove it.
4. Choose a **Change**. Use the child's XYZ axes. For **Rotate** or
   **Scale brushes**, enter a local **Pivot**.
5. Click **Preview**. Check all placements. Use **Frame**
   to see them in the parent.
6. Click **Save instance map** or **Discard preview**. Refresh the references.

> [!WARNING]
> **Save instance map** replaces the shared VMF on disk. This affects every map
> that uses the file. Parent **Undo** cannot restore it.

Move or rotate visible world brushes, whole detail entities, static and runtime props
and nested references. Scale applies to brushes and detail entities.
For other objects, open the child separately.

To change a nested reference's name scope, select it alone. Choose
**Prefix names** or **Postfix names**. Enter a **Text** or leave it
empty for [automatic names](instances.md#names-and-parameters).
A nested name can include a token such as `$Wing`. Supply its
value on each containing reference.
Clear a legacy `name` in the child before switching to automatic names.
**No name fixup** keeps local names. Names that start with `@` stay global.

The preview uses the same scope and placement rules as reference refresh.
Builds read saved files. If a source changes, discard the stale preview
and refresh. Close any other document that owns the child before you save it.

**Preview** and **Save instance map** are refused if the change would cut off a link in the
open parent, or if a new name in the child would take one over. They are also refused if the
parent is too large to check its links. Open the child map itself then. Other parents that use
the same file are not checked: run [Check map…](map-tools.md#check-the-map) there.

## Limits

- **Textured** shows saved materials, including [one water pool](water.md#preview-water-reflections-and-refraction) across the assembly. Other surface views retain brush guides.
- Brush models show their authored bodies. Origin brushes and invisible water volumes add no geometry.
- Compatible terrain joins share edge samples, triangles and normals. Object picks use the joined surface. Face and terrain edits use the source grid.
- Display filters hide references after the join. Disable **Instance contents** to see the parent surface alone.
- Source changes retire reference geometry and terrain joins together. Frames are checked before display, including cached frames.
- Static props require unit scale, body 0, white tint and Normal render mode. Dynamic and physics props use the same model display as in the parent. An empty body group shows a helper.
- Props use their initial pose. Physics, runtime fade and DX-level behavior are not simulated.
- A model read, pose or shared geometry-budget failure hides the reference layer and reports an error. Root reference markers can remain visible.
- Hidden child content is omitted. Editor visibility filters apply to the outer reference; the working region tests its full content bounds.
- Enable **Tool textures** to see tool faces on child area portals, visibility clusters and occluders. Frame includes their source bounds. Compile to see the visibility result.
- **Textured** shows supported [overlays](overlays.md) on the visible child faces.
  Open the child to edit the projection. Click its receiver in the parent to select the reference.
- Source edits or changed dependencies require another refresh.
- Missing or unsupported child content reports an error; stale data is not presented as current.

<!-- page-nav -->

---

[← Extract an assembly](instance-extraction.md) · [Manual](README.md) · [Compiled assemblies →](instances.md)
