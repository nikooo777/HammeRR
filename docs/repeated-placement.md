[← Manual](README.md)

# Repeated placement

Create regular arrays or scatter copies across selected brush and terrain surfaces.

## Create an array

1. Select 1–16 objects.
2. Open **Repeat array…**. The preview appears in the viewport and follows every change.
3. Set **Copies**. Under **Each copy**, set how far a copy **Moves**, **Turns** and **Scales** from the one before it.
   Copies start one selection width apart.
4. Choose **Along → World axes** or **The object's own axes**.
5. Under **Pivot**, choose **Selection center**, **Current transform pivot** or **World point**.
6. Clear **Keep textures attached** if textures should stay in place.
7. Click **Create array**.

![Twelve columns made with a rotation array](images/radial-array.png)

For a ring, use zero movement and a Z rotation step.
A scale factor of 1 keeps size; 1.1 gives 10% growth per copy.
Each copy is made from the originals. Scale applies before rotation and movement.
One Undo removes the entire array. **Cancel** discards the preview.

**Current transform pivot** uses the [pivot configured in the Inspector](brushes.md#attach-the-pivot-to-a-vertex), including
point-entity, brush-corner, terrain-vertex and supported model-vertex attachments.
An unavailable anchor reports an error; it does not switch to the selection
center. Each preview captures one world point and
one source frame for all copies.
Vertex attachments retain their source topology/grid or cached model identity
requirements. Reusing array settings resolves the current binding again;
model reloads or unavailable sources report an error before a new preview.

## Reuse the last applied array

1. Select the objects for the new array.
2. Open **Repeat array…** and click **Use the last settings**.
3. Change what you need and click **Create array**.

The selection center, current transform pivot and source-local axes resolve
again for the new selection. A custom world point stays fixed. Only a successful
**Create array** updates the remembered settings; previewing,
cancelling or applying scatter does not. The settings include naming and link
policies, with no old object IDs or captured source frame.

## Set names and links

1. Expand **Names and links** and choose a **Format**.
2. Set the **Prefix**, **Suffix** and **First number**. **Same name** needs none of them.
3. Choose **Inside links** and **Other links**.
4. Check the new names below the settings, then click **Create array**.

A name that is already in use, or that is also an entity class, gets another number at the end.

| Control | Result |
| --- | --- |
| **Name, then number** | Prefix + original name + suffix + number. |
| **Number, then name** | Prefix + number + `_` + original name + suffix. |
| **Same name** | Copies keep the original name, so one link reaches them all. Use it for lights that switch together. |
| **Inside links → Point to the copy** | Links between the copied objects target the same copy. Not shown for **Same name**, because one link reaches every copy. |
| **Inside links → Keep pointing to the original** | These links keep targeting the originals. |
| **Other links → Keep** | Links to other objects keep their targets. |
| **Other links → Do not allow** | Refuses objects with links to other objects, also when a copied object has the same name. |

The default names use the original name, `_copy` and an index starting at 1.
Entities that share a name share the new name in each copy. If their names differ in
upper and lower case, the copies keep that difference.
A link to a name that objects outside the selection or in instances also have reaches only the
copy; the line above the buttons says so. **Same name** keeps such links complete.
**Same name** is refused for path nodes, trains and other objects whose links can use
only one entity. Other name collisions receive a checked suffix. Ambiguous links and names that would
acquire existing references refuse. Procedural `!` targets keep their intrinsic
behavior.

## Scatter over surfaces

1. Select the objects to copy and open **Edit → Arrange → Surface scatter…**.
2. Click **Faces** in the toolbar and select the brush or terrain faces to cover. The preview appears.
3. Set **Copies**. Click **Shuffle** for another layout; the **Layout** number brings the same one back.
4. Set the ranges for **Turn (°)** and **Scale**, and set **Raise by** to lift the copies off the surface.
5. Clear **Turn to match the surface** to keep the copies upright.
6. Click **Create copies**.

**Copy** and **Onto** show what is in use. Select other objects or faces to replace them.

![Gravestones spread over a hill beside the chapel](images/tool-scatter.png)

Each copy repeats all the selected objects. The same layout number, objects,
faces and settings always give the same result. Larger triangles
receive proportionally more samples. Terrain uses its prepared triangles.

**Turn to match the surface** points the up axis of the first object away from
the surface. **Turn (°)** rotates around that direction, or around world Z for
upright copies. **Stand on** chooses the part that touches the surface. **Bottom**
is the lowest point. **Origin** is the origin of a single point entity, or the
center of anything else.

Each copy receives one uniform factor from the **Scale** range. Copies can
overlap or enter geometry. Scatter does not settle objects with physics or keep
them attached to their target surfaces. One Undo removes the whole placement.

## Limits

- 64 additional copies, 256 new objects including owned brushes, and 8192 new sides.
- 1–16 source objects and 1–32 authored target faces for scatter.
- Geometry must stay within ±65536 units.
- Plain point origins follow XYZ array factors. Authored MDL models require equal XYZ factors and resulting native `modelscale` within 1/64–64.
- Static/detail model resizing, nonuniform MDL deformation and non-MDL model scaling are unsupported.
- Prefix and suffix each fit 32 UTF-8 bytes; generated names fit 128 bytes. Indices stay within 1–1,000,000.
- Scatter heading ranges stay within ±360°; scale factors must be positive. Normal offset stays within ±65536 units.
- Scatter targets are authored brush faces and terrain. Model, instance and animated surfaces are unsupported.
- Complex targets can exceed the surface work limits and refuse before preview.
- Ambiguous links, scripted internal links and unsupported numeric references reject.
- Rotation or scaling rejects unsupported opaque or spatial metadata.
- The preview is drawn again when the map, the definitions, the selection or the file of an instance change. If such a file changed just before you click the button, it shows the new preview first; check its links and new names, then click again. The panel says when an instance could not be read.
- Apply before saving or compiling. Those operations use committed geometry.

<!-- page-nav -->

---

[← Surface placement](placement.md) · [Manual](README.md) · [Terrain →](terrain.md)
