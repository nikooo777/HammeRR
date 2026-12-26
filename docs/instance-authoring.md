[← Manual](README.md)

# Instance references

Place or edit a reference to a saved child VMF.

1. Save the parent map.
2. Put the child VMF inside the parent's directory tree.
3. Click **Instance reference…**.
4. Enter **Map file**, or use **Browse…**.
5. Set **Position** and **Rotation**.
6. If the child uses parameters, open **Parameters**. Enter each name and value in one slot.
7. Click **Create**.

For an existing helper, use **Edit instance reference…**, then **Apply**.
Use **Instance contents… → Load contents** to resolve and inspect the child.
**Check file** checks the path. **Load contents** checks the child and the values for each placement.

## Set values for one placement

1. Select the reference. Open **Edit instance reference… → Parameters**.
2. In an unused slot from **replace01** to **replace10**, enter a name, a space and a value. For example, enter `$Tint 240 198 90` for a prop with `rendercolor` set to `$Tint`.
3. Click **Apply**. Load the contents again.

Use **Clear** to remove one slot. Each used name needs one value.
See [fields you can bind](instances.md#entity-values-per-reference).

## Forward light values through nested references

1. In the leaf map, use **Advanced properties** to set a supported light field, such as `_light`, to `$Lamp`. Save the leaf.
2. Open the map containing that leaf's `func_instance`. Open **Edit instance reference… → Parameters**. Enter `$Lamp $RoomLight` in an unused slot. Click **Apply** and save.
3. In the next containing map, select its reference and set an unused replacement slot to `$RoomLight 255 220 180 400`.
4. Save the root map, then use **Instance contents… → Load contents** or compile.

The nested replacement reads `$RoomLight` only from its immediately containing reference. Names are case-insensitive.
For more levels, declare an explicit forwarding slot at every step. `$Lamp $Lamp` passes the same name from the parent; it does not refer to itself or another slot in the same helper.
The root supplies literals. Up to four helper levels and ten replacement slots per helper are supported.

A slot can combine text and parameters, such as `$Finish brick/$Pattern`.
The final name, space and value must fit 512 bytes.
Missing, duplicate or unused declarations fail. Passing a value into an unused descendant slot still fails, and invalid field values fail before compile-region filtering.
Use the same steps for [static](instances.md#static-props-per-reference) or [runtime props](instances.md#runtime-props-per-reference).
For example, pass `$Finish $RoomFinish` to the child and `$RoomFinish 1` to its parent.
You can also [bind brush materials](instances.md#brush-materials-per-reference).
### Set a nested file or transform

1. Edit the reference in the middle map. Set **Map file** to `parts/$Wing.vmf`.
2. For a single coordinate, type `$Height` in **Position** Z. For a complete
   vector, type `$Offset` in X and clear Y and Z. **Rotation** works the same way.
3. Save the middle map. In the outer reference set `$Wing east` and
   `$Height 64` or `$Offset 0 0 64`. Use one slot per value.
4. Click **Refresh contents** in the outer map. Check the resolved placements.

**Check file** verifies literal paths only. A file template needs its parent.
You can save a template. To compile it, use the map that supplies all values.
Use the same rule for [nested names and styles](instances.md#names-and-parameters).

## Add static child fog

1. Open the child VMF and use **Place entity** to place an unnamed `env_fog_controller`.
2. Author its literal color, start/end distances, density and enable state. Keep `fogblend`, `use_angles`, `foglerptime` and `spawnflags` at `0`.
3. Save the child, return to the parent, then use **Instance contents… → Load contents** or compile.

The supported static LDR subset and field limits are described in [Fog preview](fog.md#fog-controllers-in-a-child-map).
Controller origins follow the reference transforms and ordinary compile-region inclusion.
Multiple controllers remain ordered entities. Use **Instance contents** to see controller markers. The parent uses its own fog settings.

## Bind light falloff distances

1. Open the child VMF and select a `light` or `light_spot`.
2. Enable **Advanced properties**. Set **Property key** to `_fifty_percent_distance` and **Value** to `$Half`, then press Enter.
3. Repeat for `_zero_percent_distance` with **Value** `$End`. Save the child.
4. In the parent, select the containing `func_instance`. Set unused `replace01`–`replace10` fields to values such as `$Half 64` and `$End 160`.
5. Save the parent, then use **Load contents** or compile.

Each reference can supply different distances. Each value must be one finite, nonnegative number.
For a positive 50% distance, the near-zero distance must be greater; near-zero `0` selects an automatic distance.
A zero 50% distance requires near-zero `0` and hard falloff `0`.
Invalid distances stop the build, including lights outside a build region.

To bind the legacy maximum distance:

1. In the child, set **Property key** to `_distance` and **Value** to `$Radius`, then press Enter and save.
2. In the containing reference, set an unused `replace01`–`replace10` field to `$Radius 192`.
3. Keep **50 percent falloff distance** at `0`, then refresh the reference contents or compile.

Maximum distance must be finite and nonnegative, fit a native float, and preserve any nonzero value when converted to that float. Zero keeps the ordinary unlimited radius.
A positive **50 percent falloff distance** selects percentage falloff and leaves the legacy maximum distance unused.

To bind hard falloff:

1. In the child, set **Property key** to `_hardfalloff` and **Value** to `$Hard`, then press Enter and save.
2. In the containing reference, set an unused replacement field to `$Hard 1` to fade to exactly zero at the near-zero distance, or `$Hard 0` for ordinary falloff.
3. Keep **50 percent falloff distance** positive when using `1`, then refresh or compile.

Hard falloff accepts only `0` or `1`. An absent or empty maximum distance or hard-falloff field retains the ordinary default of `0`; bindings do not add missing properties.
Both fields keep integer authoring controls for ordinary literals. Replacement strings may supply a fractional maximum distance accepted by the compiler.

Unresolved tokens stay as text. They exclude the lamp from authored-lighting preview and prevent standalone compilation, including **Fullbright**.
Refresh **Instance contents** in the parent to [preview the resolved lights](instance-contents.md#show-surfaces-and-lights).
Only immediate child point/spot distances consume these bindings. Use [explicit forwarding](#forward-light-values-through-nested-references) to pass values through more helpers. Do not use point-light distances on a sun.

## Bind legacy light attenuation

1. Open the child VMF and select a `light` or `light_spot`.
2. Enable **Advanced properties**. Set `_constant_attn` to `$Constant`, `_linear_attn` to `$Linear` and `_quadratic_attn` to `$Quadratic` using **Property key** and **Value**. Press Enter after each value, then save the child.
3. In the containing reference, set unused `replace01`–`replace10` fields to `$Constant 2`, `$Linear 0.5` and `$Quadratic 0.25`.
4. Keep **50 percent falloff distance** at `0` to use these coefficients. Refresh the reference contents or compile the parent.

Active coefficients must be finite, nonnegative and representable as native floats. Nonzero values too small for a native float reject.
An effective all-zero triple uses ordinary constant falloff. Absent or empty coefficient fields retain their ordinary zero values; bindings do not add missing properties.
A positive **50 percent falloff distance** selects percentage falloff instead, leaving the legacy coefficients unused.
Unresolved tokens stay as text, exclude the lamp from authored-lighting preview and prevent standalone compilation, including **Fullbright**.
Only the immediately containing reference supplies values. See [falloff distance and limit bindings](#bind-light-falloff-distances) for `_distance` and `_hardfalloff`.
Use [explicit forwarding](#forward-light-values-through-nested-references) for more helper levels. Use these coefficients only on point lights and spotlights.

## Bind spotlight cones and focus

1. Open the child VMF and select a `light_spot`.
2. Enable **Advanced properties**. Set `_inner_cone` to `$Inner`, `_cone` to `$Outer` and `_exponent` to `$Focus` using **Property key** and **Value**. Press Enter after each value.
3. Save the child. In the containing reference, set unused `replace01`–`replace10` fields to `$Inner 15`, `$Outer 60` and `$Focus 2`.
4. Refresh the reference contents or compile the parent.

Inner `0` uses 10 degrees. Outer `0` uses the effective inner angle.
A spotlight requires inner ≤ outer ≤ 90 degrees. The pair `180, 180` selects the ordinary point-light mode.
For spotlight cones, Focus must be finite, nonnegative and fit a native float. Point-light mode leaves focus unused.
Ordinary integer fields stay integer; replacement strings can supply fractional compiler values.
Unresolved tokens stay as text and exclude the spotlight from authored-lighting preview. The child cannot compile alone until its tokens resolve.

## Bind spotlight pitch

1. Open the child VMF and select a `light_spot`.
2. Enable **Advanced properties**. Set **Property key** to `pitch` and **Value** to `$Pitch`, then press Enter. Save the child.
3. In the containing reference, set an unused `replace01`–`replace10` field to `$Pitch -45`.
4. Refresh the reference contents or compile the parent.

Pitch must be finite and between −90 and 90 degrees. For directional spotlights without a target, negative values tilt the beam down before reference rotation.
For a replacement of `0`, keep the first number in `angles` at `0`.
Pitch remains required for targeted spotlights and the `180, 180` point-light mode.
Unresolved pitch uses a neutral marker, excludes the lamp from authored-lighting preview and prevents standalone compilation, including **Fullbright**.
Only immediate child `light_spot` pitch supports this binding. Sun pitch and angle vectors stay literal.

## Bind sun spread

1. Open the child VMF and select its `light_environment`.
2. Enable **Advanced properties**. Set **Property key** to `SunSpreadAngle` and **Value** to `$Spread`, then press Enter. Save the child.
3. In the parent, select the containing `func_instance`. Set an unused `replace01`–`replace10` field to `$Spread 5`.
4. Save the parent, then use **Load contents** or compile.

Each reference can supply a finite spread from 0 to 90 degrees. An absent or empty `SunSpreadAngle` property keeps the ordinary default of 0.
Lit builds retain one global sun across the parent and its children.
Unresolved tokens stay as text, exclude the sun from authored-lighting preview and prevent standalone compilation, including **Fullbright**.
Only the immediately containing reference supplies the value; use [explicit forwarding](#forward-light-values-through-nested-references) for more helper levels. The final spread must be a number.

## Limits

- Paths must end in `.vmf` and stay inside the saved root parent's tree.
- Absolute paths, traversal, child symlinks and self-reference aliases reject.
- Nested references resolve from the saved root directory, not each child's directory.
- Position must fit ±16384; rotation must be finite at native precision.
- The form edits the file, position, rotation and parameters. Unsupported imported fields can block Apply.
- No automatic file copying, path search, extension inference or child-content editing.
- Source changes stale the form. **Cancel** discards only the owned form.

See [compiled assemblies](instances.md) for supported content and name fixups.

<!-- page-nav -->

---

[← Compiled assemblies](instances.md) · [Manual](README.md) · [Compile and play →](compile-and-play.md)
