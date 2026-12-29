[← Manual](README.md)

# Map tools

Find objects, check map data and retain recovery copies.

## Find objects

1. Open **Find objects…**.
2. Search IDs, names, classes or materials.
3. Filter by object type or visibility. Click **Filters** for classes, names,
   materials and map bounds.
4. Click a result to select it. Click its frame button to move the camera there too.

Under **SAVED VISIBILITY**, **Hide selected**, **Isolate selected**, **Show selected**, **Show all** and **Restore visibility** control saved map visibility.
Use **Map statistics…** for object and geometry counts.

Use **Compare external map…** to [compare authored objects with a chosen VMF](map-comparison.md), then select or frame the complete matching current set.

## Check the map

1. Open **Check map…**.
2. Read the results. The first opening runs the checks for you.
3. Select a result.
4. Use **Select** or **Show in view**. Double-clicking a result does both.
5. Repair the source, then click **Run checks** again.

Use **Review repair… → Apply repair** for supported reviewed repairs, such as duplicate IDs.

### Check BSP limits

1. Run **Check map… → Run checks**. Include all required instances.
2. For **Check BSP limits**, compare the visible brush or side count
   with the CS:S limit.
3. Compile to check the [final counts](compile-and-play.md#bsp-limits).
   The compiler consumes helper brushes and adds collision bevels.

**Reference resource limit** compares the visible entity count with
the SDK reference. Live entity use depends on the game.

### Asset dependencies

1. Select **Check asset dependency** in the results.
2. Read the resource path. Use **Show in view** for an entity or face.
3. Correct the reference or mount the missing content. Run checks again.

Checks follow materials and textures, sky faces, models, physics
break models, sprites, ropes, detail scripts, surface properties and sound cues.
They also follow sounds and particles in local animations of entity models.
If a VVD checksum differs from the MDL checksum, install the vertex file
from the same model build. Check the first content folder for an old copy.
If a VPK part is missing or too short, restore the named file and run checks again.
For [soundscapes](sounds.md#set-a-soundscape), checks follow loops, random
waves and nested soundscapes. Save the map to include its local script.
For [particles](particles.md#use-a-map-particle-manifest), checks follow
child effects, cull replacements and materials. Smoke stacks include each
numbered frame up to the first gap.
They use the active game content, including assets in the VMF.
Load the game FGD to check typed entity fields.

Each shared file links to its first source. A warning can leave that branch
incomplete. Check dynamic scripts and actual playback in the game.

### Check an assembly

1. Save the parent VMF. Use **Check map… → Run checks**.
2. Read the child path and source IDs. **Show in view** selects the
   parent instance. Edit the [child VMF](instances.md) to fix its content.
3. Save the child and run checks again.

Asset and spawn checks include visible instances. **Check instance source**
identifies a failed expansion. Resolve it before checking spawn clearance.

### Spawn clearance

**Run checks** compares the standing space of visible team spawns
(32 × 32 × 72 units). The check allows 0.01 units for surface contact.

- **Check spawn origin** identifies an invalid position. Normal CS:S
  spawn selection skips the world origin `0 0 0`.
- **Overlapping spawn hulls** identifies two spawns that share space.
- **Blocked standing spawn hull** identifies blocking world or `func_detail`
  brushes, brush models, terrain or props.
- **Player clip at spawn** identifies a movement hazard. A player can
  spawn inside a player clip and get stuck.
- **Check static prop** reports invalid prop settings, a missing mesh file
  or a problem with the model or its required physics file.
- **Check dynamic or physics prop** identifies incompatible models and
  collision that the check cannot evaluate.

Check the initial state of each brush model.

1. For `func_brush`, check the pivot, rotation and **Solidity**.
   **Always Solid** blocks even when the brush starts disabled.
2. A `func_wall` blocks. A `func_wall_toggle` that starts off does not.
3. For `func_conveyor`, check the **Not Solid** flag.
4. For a door, check **Spawn Position**. If it starts open, check
   **Move Direction (Pitch Yaw Roll)** and **Lip**, or the pivot and
   **Distance** for a rotating door. **Passable** removes the blocker.
   **Non-solid to Player** alone does not clear the spawn check.
5. Check linear movers (`func_movelinear` and `momentary_door`) at their
   placed positions. Spawn flag 8 makes them nonsolid.
6. Check breakables, buttons, rotators, physics boxes and platforms.
   Leave space for their motion. An unnamed `func_plat` starts at the bottom.

On a door, **Non-solid to Player** overrides `ignoredebris`.
Clear one setting. See [Doors and moving brushes](physics.md#doors-and-moving-brushes).

The check follows [parent chains](compile-and-play.md#brush-entities-and-pivots)
to the initial position. Give each parent a unique name.

> [!WARNING]
> CS:S can remove a child such as `func_brush` when it recreates the parent
> door at round start. Remove the link or use a child that also respawns.

For joined terrain, the check uses collision triangles after the compiler
aligns the grids. A face with player collision off can still affect its
neighbours. If preparation fails, correct the reported problem and run
checks again.

Check the prop class and the starting position.

1. Use a model with physics data for `prop_physics`. CS:S removes
   `prop_dynamic` if the model has physics-only prop data.
2. For **Use Bounding Box**, a static prop uses the bounds after rotation.
   A dynamic prop uses the axis-aligned movement bounds.
3. For **Use VPhysics**, leave space for the solid pieces. Gaps between
   pieces stay clear. A missing physics file stops this check.

The override classes skip the model class restriction. The check covers
props with one physics body. Dynamic props can follow a parent.
Keep physics props unparented. Unsupported poses give a diagnostic.
Check actual player placement, moving objects and ground support in CS:S.

### CS:S objectives

Use **Run checks** to find these problems in the visible map.

- Give each buy zone, bomb target and rescue zone a visible trigger brush.
- Set **Team Number (int)** to **Terrorist** (2) or **Counter-Terrorist** (3).
  Legacy `team` values 1 and 2 override this setting at spawn.
- Give **Bomb Mount Target** one unique entity name. CS:S uses the first match.
- Place both a hostage and a rescue zone for hostage rescue.

CS:S sends up to 2 bomb site positions, 4 rescue zone positions and
12 hostage positions to clients. Extra triggers can still work.
Check the radar and any team changes in the game.

## Design notes

1. Open **Design context…**.
2. Choose **Map brief**, **Note on selection** or **New region**.
3. Enter a **Summary** and the note. For a region, set **Minimum**, **Maximum** and **Guide color**.
4. Click **Save note**, or **Cancel edit** to discard the draft.
5. Use the note filters or search, then **Focus in map** to locate an attachment. **Show region guides** controls editor-only region outlines.

Each note allows 200 summary characters and 4 KiB of combined summary/body UTF-8 text. A map allows 1 MiB of note text and 256 regions. Region bounds must have positive extents within ±1,000,000 units.

Source changes mark notes as changed. Region notes observe the whole map, so a distant edit can change their status. Saving a note records the current source state; it does not retest the text.

Duplication copies notes and marks their observations changed. Deletion removes attached notes; **Undo** restores them. To remove one note, check **Remove this note**, then click **Delete note** or **Delete region**.

Notes use checked, segmented VMF world properties. Old HammeRR root-block notes migrate when opened and saved. Missing, altered or conflicting segments stop Open. Use the note editor to change notes; ordinary world-property editing hides and protects their storage.

> [!NOTE]
> Hammer++ retains these short world properties through its load/save format. Other editors must preserve all segments. Compile with HammeRR to exclude notes from the BSP; external compilers can emit them as world properties.

## Autosave and recovery

1. Open **Recovery…**.
2. Configure the available recovery settings, then click **Apply settings**.
3. Use **Save a copy now** for an explicit copy.
4. Select a copy. Apply or cancel pending drafts first. To discard them, select **Discard the unsaved changes in the current map**.
5. Click **Open copy**.

Opening a copy never overwrites your map file.
The copy keeps the recorded map name for level sounds, soundscapes and
particles. If you save through a link with a different name, the backup
of the previous file keeps its original map name.
Use **File → Save as…** to choose a file for the recovered map.

If the latest copy changes or disappears, autosave can capture the same
edits again. **Open copy** checks the SHA-256 digest of new copies.
Older copies have no digest.

## Limits

- Recovery is separate from saving the source VMF. Save and recovery both
  limit the complete VMF to 160 MiB. A refused snapshot keeps prior copies.
- Missing, malformed or unwritable storage reports an error.
- A recovered copy does not silently overwrite the original map.
- Saved visibility, temporary editor hiding and working regions are separate controls.
- Source changes can stale checks or repairs; review again before applying them.

<!-- page-nav -->

---

[← Layers](layers.md) · [Manual](README.md) · [Extract an assembly →](instance-extraction.md)
