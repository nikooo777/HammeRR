[← Manual](README.md)

# Surface placement

Align a selection with a floor, ceiling or picked surface.

1. Select the objects and click **Place on surface…**.
2. Under **Move to**, choose **The floor below**, **The ceiling above** or **A surface I click**.
   For the last one, click the surface in the viewport.
3. Set the **Distance** from the surface.
4. Turn on **Turn to match the surface** to follow a slope.
5. Check the preview and click **Place**.

The floor and ceiling skip trigger volumes. A click takes the first visible surface,
so hide a trigger to reach the wall behind it.

A positive distance leaves a gap. A negative distance sinks the objects into the surface.
**Cancel** or Escape discards the preview.

![Barrels and a crate follow the normal of a sloping ramp](images/slope-placement.png)

## Place a prop on an instance

1. In **Instance contents…**, click **Load contents**.
2. In **Overlays**, enable **Instance contents**.
3. Select the parent map prop. Use **Place on surface…** as above.
4. Check the point of contact. Click **Place**.

Brushes, terrain and model meshes in the instance can support the prop.
The prop stays in the parent map. It does not follow later child edits.
To use the floor behind the instance, turn off **Instance contents** first.
To snap to a child corner, edit the child or collapse the reference.

## Arrange with physics

1. Select unparented props or ragdolls at scale 1. Include the floor and
   other support brushes. Only selected objects take part.
2. Choose **Edit → Arrange → Arrange with physics…**. Click **Prepare preview**.
3. To pose a prop, select its row and a **Body**. Enter **Pitch yaw roll**
   in world degrees. Click **Pose**. Child bodies turn with the parent.
4. To drop props, check **Hold still** for props that must stay in place.
   Set **Seconds** and click **Simulate**. Each run starts from rest.
5. Check **Keep** for the results to use. Click **Apply positions**.
   This makes one Undo step. **Cancel** discards the preview.

![A ragdoll stays fixed while the crates, stool and oil drum settle](images/physics-arrangement.png)

The editor uses the model's PHY hulls, masses and joint limits. Use flat
convex brushes for supports. Select at most 32 props and 128 prop bodies.
Each model needs an MDL, VVD, DX90 VTX and matching PHY.

**Manual pose** means the ragdoll uses joint friction. You can pose and keep
it. The editor locks **Hold still** during simulation. Include another moving
prop to use **Simulate**.

On supported ragdolls, corrective bones follow the joint rotation. They
use up to 32 quaternion triggers per bone. Other procedures are unavailable.

The solver uses Earth gravity and a friction coefficient of 0.7.
It skips collisions between limbs of the same ragdoll. **Pose** can
place bodies inside other objects. **Simulate** checks the final contacts.
The game can move props after spawn.

Ragdolls use `angleOverride` with one world rotation per physics body,
in index order. Clear this field before you change the model.

## Snap a real corner

1. Select the objects, including a flat brush, and click **Place on surface…**.
2. Under **Move to**, choose **A corner I click**.
3. Choose the **Corner** of the selection that should move.
4. Click near a corner of a brush, terrain or supported model in the viewport.
5. Check the preview and click **Place**. **Pick a corner** starts again.

The nearest vertex of the first hit face or triangle becomes the target.
The selection translates as one group, without grid rounding or rotation.

## Magnetic translation

1. Select the objects or individual brush-entity solids to move, including a flat brush.
2. Choose **Edit → Arrange → Magnetic snapping…**.
3. Click **Refresh magnetic sources** (the refresh button beside **Source corner**), then choose a corner.
4. Enable **Magnetic snapping**, enter **Capture radius**, then click **Apply magnetic settings**.
5. Choose **Move** handles and drag an axis, plane or view handle over a visible target.
6. Review **Captured**, **Outside radius** or **No target surface** in the Inspector.
7. Release to apply the movement in one Undo step, or press Escape to cancel.

The radius is the distance in world units from the proposed source corner to
the target vertex, after ordinary grid and handle constraints. The nearest real
corner of the hovered brush face or hit terrain/model triangle captures only
inside that radius. Capture can move off the handle axis or plane to join the
corners exactly. Outside the radius, or with no target under the pointer, the
ordinary handle/grid movement remains active.

Yellow crosses mark the corner position from ordinary movement and the nearest
target corner. A line joins them while the target captures.

The source corner stays explicit; other selected objects move with it. Individual
entity brushes use the same authored coordinates as face/component editing and
keep their owning entity's properties. Settings are temporary. After replacing
the map, refresh the sources and choose a corner again. Numeric transforms and
ordinary surface placement retain their own controls.

![The capture line pulls the dragged corner onto the other brush's corner](images/magnetic-snapping.png)

## Limits

- Placement does not simulate physics or resolve other overlaps.
- Floor/Ceiling uses one vertical ray through the selection center.
- Hidden objects and selected sources cannot be targets.
- Magnetic snapping considers the first visible supported face or triangle under
  the pointer. It does not search behind walls or elsewhere in the scene.
- Magnetic sources require a visible flat-brush corner. Radius is 0.125–1024 world
  units; the initial value is 16. Source choices are bounded to 256 flat brushes
  and 4096 corners, and movement uses the shared finite geometry/support limits.
- Invalid magnetic source or target geometry rejects the update and retains the
  last valid preview. Changed geometry, visibility, settings or reloaded assets
  require a new preview before Apply.
- Finish other active drafts before magnetic movement. Source inspection and
  settings do not apply or discard those drafts.
- Corner snapping requires a real flat-brush source corner. Terrain and models can supply target vertices.
- Missing or unsupported meshes provide no vertex target.
- Geometry must remain finite and within ±65536 units.
- Changed sources or reloaded models require a new preview.

<!-- page-nav -->

---

[← Flat partitions](partitions.md) · [Manual](README.md) · [Repeated placement →](repeated-placement.md)
