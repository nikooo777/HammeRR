[← Manual](README.md)

# Physics

Build collision bodies with the installed CS:S physics library.

> [!NOTE]
> Engine physics requires the Linux x64 CS:S collision library from build
> `25338318` or `27426680`. An unknown library stops the build.
> On Windows, keep **Physics bodies** set to **No physics bodies**.

1. Assign materials to world geometry or brush-entity faces.
2. Open **Build settings…**.
3. Choose **Physics bodies → CS:S engine physics**.
4. Click **Close**, then **Compile**.
5. Read **Build results… → Diagnostics**.

Materials select contact properties through `$surfaceprop`.
A valid material without that field uses the defined `default` surface property.
Missing or malformed required definitions fail the build.
Changes to the consumed surface manifest or definition files require a new build.

Collision hulls use the emitted BSP planes. Viewport clipping tolerances do not
define collision. Corners with identical native float coordinates share one
vertex; collapsed faces or invalid hulls fail the build. Ordinary hulls use the
native collision plane builder and 0.01-unit vertex merge. Tiny facets use
explicit topology to preserve their geometry. Construction errors stop the build;
there is no retry with another constructor. Geometry, contact materials and
serialization remain checked.

## Brush-model mass

The material with the greatest emitted face area determines base mass.
Per-face contact materials remain separate. Solid materials use volume and density; shell materials use area, thickness and density.
Base mass is capped at 50,000 kg.

`func_physbox` **Mass Scale** and **Override Parameters** apply later in the game.
`phys_convert` **Mass Override** can replace mass after conversion.

## Doors and moving brushes

1. Select a door. Open **Inspector**. Use **Advanced properties** for raw keys.
2. For a door that reverses at a blockage, set `forceclosed` to `0` and
   `wait` to zero or more. Set `dmg` to `0` to turn off direct door damage.
3. To prevent reversal and apply crush damage, set
   `forceclosed` to `1` and `dmg` to a positive value. For a linear mover,
   use `BlockDamage` instead of `dmg`.
4. Use **Check map… → Run checks**. Then check the full travel in CS:S.

Impact can still break a prop when `dmg` is `0`. For a physics prop that
cannot take damage, CS:S can temporarily turn off collision with the door.

> [!WARNING]
> `Disable` on a `func_brush` with toggle solidity can leave a crate
> wedged against a moving door. Leave room for the crate to move.
> Use `Kill` only if you want to remove the brush permanently.

## Terrain contact surfaces

Supported terrain uses the compiled surface and its material contact properties.
Blended terrain can select properties through its authored blend values.
Use [terrain collision controls](terrain.md#collision) to change physics, player and ray collision separately.

## Water

Eligible water generates fluid behavior. See [water](water.md) for current, pressure damping and invisible fluid helpers.

![A native physics crate floats in compiled water](images/water-buoyancy-native.png)

## Limits

- Verified Linux64 CS:S physics library required.
- Missing, malformed, collapsed or unsupported hulls fail explicitly and preserve previous output.
- Failure diagnostics identify the construction stage, source object and checked bounds.
- Surface definitions follow mounted manifest order and checked native property limits.
- Preview model bounds do not establish native collision shapes.
- The compiler derives density from the material. CS:S handles motion and damage.

<!-- page-nav -->

---

[← Material emission](material-emission.md) · [Manual](README.md) · [Water and slime →](water.md)
