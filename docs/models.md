[← Manual](README.md)

# Models

Place Source model meshes with their materials, skins and reference poses.

Use [Arrange with physics](placement.md#arrange-with-physics) to pose a
ragdoll or drop selected props onto support brushes.

## Choose a model

1. Use **Place entity** to place `prop_static` or `prop_dynamic`.
2. Click **Browse…** beside **World Model**.
3. Search by name, or choose a folder on the left. **Used in this map** lists
   the models the map already has.
4. To search one directory or VPK only, change **All sources**.
5. Click a model to preview it. The viewport shows it in place as well.
6. Choose **Skin** and the body parts, if the model has them.
7. Click **Use model**, or double-click the model in the list.

To place a model in one step, drag it into the view from the [asset panel](asset-panel.md).

For several entities, use **Entity → Assets → Choose models…**. See
[Bulk entity workflows](bulk-entities.md#choose-models-together).

**Cancel** leaves the entity unchanged. **Reference pose** means animation is not playing.
Use [surface placement](placement.md) to put the model on a floor or slope.

## Play a model animation

1. Select one unparented `prop_dynamic` or `prop_dynamic_override`.
2. Enable **Models** and set **Particles** to **Off**.
3. Open **Entity → Assets → Model animation…**. Click **Prepare selection**.
4. Select a sequence. Click **Preview**.
5. If **Pose parameters** appears, select a **Parameter**. Enter a **Value**
   or choose a key. Click **Set pose**. The preview pauses at zero.
6. For a timed sequence, click **Play**. To stop, click **Pause**.
   Drag **Time (s)** or enter a time and click **Seek**.
7. If you changed any values, click **Reset pose**. Click **Apply** to set
   **Default Animation**. Use **Cancel** to discard the preview.

The mesh, selection bounds and attachment axes follow the pose.
Pause before picking. Snapping and transforms use the authored geometry.
Switching tabs pauses playback. To stop an MCP preview, click **Cancel agent preview**.
**Apply** saves the sequence name. The playhead position stays in the editor.
Use **Undo** to restore the previous value.

Use an enabled, unit-scale model with random animation off. Choose a local
sequence that can start directly. **Preview** checks the embedded MDL 44
clip. A vertex can follow up to three bones. A rotating parent moves its
children. A sequence can mask individual bones. Masked bones keep their
local reference pose before automatic layers apply. The primary sequence
must use bone weights of 0 or 1.

A pose grid needs explicit keys and up to 256 samples. You can mix three
fixed poses or two adjacent loops on one axis. For example, preview
`walk_all` on `models/humans/group01/male_cheaple.mdl`. Set `move_yaw`
to 22.5. The model walks in place between two directions.
A snap sequence starts without a transition.

The list omits automatic layers. **Preview** includes supported aim layers
at their initial server settings. On `models/props_combine/bunker_gun01.mdl`,
preview `activate`. Change `aim_yaw` and `aim_pitch` to aim the muzzle.
A timed idle can hold the same pose throughout.

For a door that stays open, choose `models/props_combine/combine_door01.mdl`
and `idle_open`. Loops wrap to the first frame. Other clips stop on the last
frame. The limits are 128 bones, 4,096 frames, 16,384 bone frames and
16,384 vertices. Automatic layers need fixed additive poses. Preview does
not run game logic or external clips.

### Preview a sequence change

1. Preview the first sequence. Pause where you want the change to start.
2. Click **Reset pose** if you changed any pose values.
3. Select a different sequence. Click **Transition**, then **Play**.
4. Check **Route**. Use **Time (s)** to see each fade. To start another
   transition, pause after the target fades in.

On `models/combine_camera/combine_camera.mdl`, change `idle` to
`idlealert`. The camera plays `deploy` first. Change back to see `retract`.

A transition previews one change. It does not set **Default Animation**.
It follows local links and plays the target once. It uses clip time.
Game ticks, event actions and automatic return are outside the preview.
The bone frame limit covers the full route. Overlapping fades and timed
blends between keys are unavailable during a transition.

## Scale and tint

1. Select a supported dynamic model entity.
2. Set **Model scale** from 0.015625 to 64.
3. Open **Tint** and choose a color.
4. Click **Apply color** to keep the color, or **Cancel** to discard it.

![The same crate at three model scales](images/model-scales.png)

White tint preserves the original texture colors. Scale is uniform about the entity origin.
`prop_static` retains its unit-scale and white-tint restrictions.

## Preview opacity

1. Select a dynamic model.
2. Set **Render mode** to **Texture · opacity**.
3. Set **Opacity** from 0 to 255.
4. Use **Render FX → None**.

![Model tint and static opacity on three crates](images/model-tint-opacity.png)

**Normal** ignores **Opacity** without timed FX. **Texture · opacity**
also uses the texture alpha. Other model modes keep the material shader.
An additive mode alone does not make a model glow. **Do not render**
hides the textured mesh. You can still select it.

### Sample Render FX

1. Select a dynamic model. Choose **Render FX**.
2. In **Overlays → Surfaces**, set **Material time** in seconds for a
   pulse, strobe or flicker. Press <kbd>Enter</kbd> or click **Play**.
3. Under **Model and sprite FX**, leave **FX index** at 0 for VMF IDs.
   To see one game phase, set a runtime entity index from 1 to 2047.
4. For a fade, set **Fade updates** from 0 to 255. Slow fades change
   opacity by 1 per update. Fast fades change it by 4.

**Model details…** shows the sampled blend. The VMF does not store the
game index or the number of updates. These controls do not edit the map.

For `prop_dynamic` and `prop_dynamic_override`, use these controls in
**Textured** view. HammeRR adds **Explode** to the stock CS:S choices
for these two classes. The FGD file stays unchanged.

- **Distort** uses a base blend of 180. **Hologram** fades that blend
  with forward camera depth from 100 to 500 units. Both ignore **Opacity**.
  Set **FX jitter** from −32 to 31 to add one sample to the blend.
- Select **Model warp**. Set **Factor** from 1 to 1.484 for a stretch,
  or **Offset** from −10 to 10 for a shift. Click **Set**.
  Select **None** to remove the warp.
- For **Explode**, set **Explode age** from 0 to 100 ms since the last
  animation update. At 100 ms the mesh doubles along the root bone's Y axis.

These samples stay fixed during playback. One sample applies to all
matching props. Picking, bounds and attachment guides keep the unwarped
pose. Models with a static-prop header do not warp. Deformation requires
one rigid root. Scaled props need multiple bones and the reference pose.

On CS:S dynamic props, FX 18–22 and 26 keep the usual model blend.
FX 23 requests a runtime ragdoll. The editor cannot preview that change.

## Inspect attachments

1. Open **Model details…**.
2. Choose an **Attachment**.
3. Enable **Show attachment axes**.
4. Click **Frame attachment** to inspect it.

X is red, Y is green and Z is blue. Positions follow the displayed pose.

## Place or parent a child

1. Select a visible, unparented `prop_dynamic` or `prop_dynamic_override`.
   For parenting, give it a unique **Name**.
2. Enable **Models** and turn **Particles** off.
3. Open **Entity → Assets → Model details…**. Choose an **Attachment**.
4. Keep the window open. Select one other dynamic prop, `info_target`
   or `info_particle_system`. Check **Selected child**.
5. Choose an action and click **Apply**. Use **Undo** to reverse it.

| Action | Result |
| --- | --- |
| **Parent** | Keep the world pose. Set **Parent** to `name,attachment`. |
| **Place** | Move only the origin to the attachment. |
| **Place and parent** | Move the origin and set **Parent** in one change. |

Use an enabled, unit-scale parent and an unparented child. Placement uses
the first frame of **Default Animation**. If unset, it uses the reference
pose. It keeps the child's angles. Use [particle preview](particles.md#follow-a-rigid-animation)
for a moving effect. A prop child follows its parent in the game.

## Preview authored lighting

1. Choose **Textured** and enable **Map lights, no shadows**.
2. Under **Overlays → Lighting**, set **Quality** to **Detail** or **Fast**.
3. Adjust **Exposure EV**.
4. Check which models receive preview lighting.

Supported opaque, single-base `VertexLitGeneric` meshes receive light.
One unsupported selected material excludes the complete model and reports a reason.
For supported bumped models, enable **Normal maps** and use
**Detail**. See [Normal-map preview](normal-maps.md).

## Reload changed assets

Use **Reload material assets** for changed VMT/VTF files.
Use **Reload models** for changed geometry, tangents or model material directories.
Reloading geometry ends affected placement and selection reviews; start them again.
Catalog sources describe current lookups. Model inspection retains the MDL,
VVD and VTX origins captured when that cached model loaded; it does not verify
that those files are still current. **Preview** and **Use model** check
their bytes and winning source origins before accepting a model choice.

## Limits

- Preview images require a GPU. Capture failures report an error without an image.
- MDL 44/48, VVD 4, DX90 VTX 7 and LOD 0 only.
- Drawn vertices need finite, nonzero normals. Unused zero normals stay unchanged and do not block loading.
- Missing or unsupported geometry retains a selectable helper with a diagnostic.
- Animation preview excludes game events, flexes, procedural bones, IK and runtime physics.
  [Manual ragdoll poses](placement.md#arrange-with-physics) support quaternion corrective bones.
- **Parent** supports attachment indices 1–63. **Place** can use higher indices.
- Included models share attachment names. The first matching name wins across
  model files. An unreadable include leaves the local list visible with an
  error. Correct the source and click **Reload models** before binding.
- Opacity uses batch sorting, not triangle sorting. Intersecting transparent geometry can sort incorrectly.
- Authored lighting excludes blend, reflection, Phong, proxy and other unsupported model materials.
- Static-prop output has separate [compiler limits](static-props.md).
- Editor budgets: 64 MiB per companion file, 128 cached models, one million scene vertices and six million indices.

<!-- page-nav -->

---

[← Ropes](ropes.md) · [Manual](README.md) · [Sprite guides →](sprite-guides.md)
