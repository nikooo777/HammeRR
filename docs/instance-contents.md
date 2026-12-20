[← Manual](README.md)

# Instance contents

View and edit shared objects while the parent map stays open.

1. Create a saved [instance reference](instance-authoring.md).
2. Open **Instance contents…**.
3. Click **Refresh instance contents**.
4. Read dependency, content and unsupported-feature diagnostics.
5. Enable **Instance contents** in **Overlays**.
6. Click **Frame instance contents** to inspect the resolved geometry.

The refresh reads committed child VMFs. It does not load model assets.
Display, picking and framing load supported static-prop assets through the normal model cache.
**Cancel refresh** stops the owned refresh. **Clear** removes the prepared reference display.

![Three transformed references to one arch assembly](images/instance-assemblies.png)

## Show static props

1. Save supported `prop_static` entities in the child. Set any
   [prop values](instances.md#static-props-per-reference) on the parent reference.
2. Return to the parent and click **Refresh instance contents**.
3. Enable **Instance contents** in **Overlays**.
4. Click a displayed prop to select its outer containing reference.
5. Click **Frame instance contents** to include the posed model bounds.

Repeated and nested references show the same supported meshes, skins and materials as root props.
Use **Reload models** after model files change. Use **Reload material assets** after material files change.

![Two nested cabinet meshes selected through their containing reference](images/instance-prop-preview.png)

## Edit a child in the parent

1. Click **Refresh instance contents**. Enable **Instance contents** in **Overlays**.
2. Click **Edit child**. Select a **Child VMF**, including a nested file.
3. Select up to 64 objects. Click a selected row to remove it.
4. Choose a **Change**. Use the child's XYZ axes. For **Rotate** or
   **Scale brushes**, enter a local **Pivot XYZ**.
5. Click **Preview**. Check all placements. Use **Frame instance contents**
   to see them in the parent.
6. Click **Save child** or **Discard preview**. Refresh the references.

> [!WARNING]
> **Save child** replaces the shared VMF on disk. This affects every map
> that uses the file. Parent **Undo** cannot restore it.

Move or rotate visible world brushes, whole detail entities, static props
and nested references. Scale applies to brushes and detail entities.
For other objects, open the child separately.

To change a nested reference's name scope, select it alone. Choose
**Prefix names** or **Postfix names** and enter a **Fix Up Name**.
**No name fixup** keeps local names. Names that start with `@` stay global.

The preview uses the same scope and placement rules as reference refresh.
Builds read saved files. If a source changes, discard the stale preview
and refresh. Close any other document that owns the child before you save it.

## Limits

- Reference geometry is a checked guide, not a complete game preview.
- Supported brush, terrain and static-prop geometry can be displayed. Other child entities have separate count and availability reports.
- Parent and child terrain share border shading. Parent positions and triangles stay fixed; a join that needs different parent LOD refuses. Assembled compilation remains available.
- Display filters hide reference geometry after shared shading is prepared. Disable **Instance contents** to restore root-only shading.
- Source changes retire reference geometry and parent shading together. Frames are checked before display, including cached frames.
- Props require unit scale, body 0, white tint and Normal render mode. Model support matches the root model preview.
- Child props do not receive authored-lighting preview. Animation, physics, runtime fade and DX-level behavior are not simulated.
- A model read, pose or shared geometry-budget failure hides the reference layer and reports an error. Root reference markers can remain visible.
- Hidden child content is omitted. Editor visibility filters apply to the outer reference; the working region tests its full content bounds.
- Child lights, spawns, samples and visibility helpers can compile without a corresponding reference mesh or icon.
- Overlay target geometry can appear without its projected material.
- Final brush-model pivots, posed brush geometry and local bounds are checked at compile time.
- Source edits or changed dependencies require another refresh.
- Missing or unsupported child content reports an error; stale data is not presented as current.

<!-- page-nav -->

---

[← Extract an assembly](instance-extraction.md) · [Manual](README.md) · [Compiled assemblies →](instances.md)
