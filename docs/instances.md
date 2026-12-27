[← Manual](README.md)

# Compiled assemblies

Compile supported contents of saved child VMFs into a parent map.

1. Save the child assembly inside the parent's directory tree.
2. Create an [instance reference](instance-authoring.md).
3. Open **Instance contents…** and click **Load contents**.
4. Resolve reported path, content or dependency errors.
5. Compile the parent.
6. Inspect **Instances**, **Files**, **Nesting depth** and diagnostics in **Build results…**.

Use [Check map…](map-tools.md#check-an-assembly) to find missing child
assets and blocked team spawns before compilation.

## Supported contents

| Content | Support |
| --- | --- |
| World and ordinary `func_detail` brushes | Checked transformed geometry and textures. |
| [World water and slime](water.md#set-current-and-damping) | Brush overrides stay with the pool. Unset fields use the parent map's world settings. Current uses world axes even when you rotate the instance. |
| Terrain | Supported explicit grids, borders and transformed geometry. Parent [compile regions](compile-regions.md) can cut the expanded terrain. |
| Point, spot and sun lights | Point and spot lights support patterns and named groups. Use Normal for the sun. |
| [Sprites](instance-contents.md#show-child-sprites) | `env_sprite` points with local links. Optional [scoped names](#names-and-parameters), **Start on** and **Play Once**. |
| Spotlight targets | Named `info_target` endpoints in the same child. See [name rules](#names-and-parameters). |
| [Runtime props](#runtime-props-per-reference) | Dynamic and physics props with a model, an initial pose and an optional scoped name. |
| Static props | Supported models, skins, transforms, [per-reference values](#static-props-per-reference) and scoped lighting origins. |
| Player spawns | Supported CS:S spawn classes. |
| [Runtime entities](#connect-entities-in-a-child) | FGD point classes, logic, I/O, parents, script groups and ropes. |
| Brush models | Doors, triggers, platforms, buttons, walls and other supported brush classes. |
| [Water boxes](#include-a-water-box) | Stationary boxes and moving `func_water_analog` volumes. |
| Overlays | Projections on local world, detail or terrain faces. Names identify the compiled accessors. |
| Cubemap samples | Supported positions and direct ordinary world/detail manual bindings. |
| Visibility helpers | Area portals, fading portal windows, [switchable occluders](occluders.md) and visibility clusters. |
| `func_instance_parms` | Optional type hints. The compiler consumes this helper. |
| Saved atlas regions | Valid editor-only catalogs stay in child sources and are omitted from compiled assemblies. |

Use [Instance contents](instance-contents.md) to see child materials, terrain,
brush models, props and authored lighting in the parent.
Click geometry to select its outer reference.

## Connect entities in a child

1. Load the game FGD. In the child, give the door the name `gate`.
2. Add a button. Connect its `OnPressed` output to `gate`, input `Open`.
3. To attach a prop, set its `parentname` to `gate`. Save the child.
4. Place two copies. Set **Entity Name Fix Up** to **Prefix**. Set **Fix Up Name** to `east` and `west`.
5. Load the contents and compile. The buttons now open `east-gate` and `west-gate` separately.

A parent must resolve to one runtime entity. Keep the parent inside the build
region. An attachment suffix, as in `gate,handle`, stays unchanged.
The compiler scopes names, typed target fields, rope links, output targets
and entity-valued input parameters. It keeps special targets such as `!self`.
Use **Prefix** for local wildcard outputs. A postfix cannot isolate them.
Compile and Collapse stop if a scoped wildcard also reaches a different
placement or a parent-map entity.
Collapse all visible references together if a scoped output uses a
wildcard or has no exact name match. A single exact name can refer to
a nested child.

Use **Connections…** for outputs. Imported output properties recognized
by the compiler or declared in the loaded FGD use the same naming rules.
Repeated outputs keep their order, with scalar outputs before the
`connections` block.

Doors and buttons retain their slide distance. A rotated copy can have a
different `lip` or an explicit `movedistance`. Keep vertical lifts upright.
For two-way rotating doors, keep the yaw axis upright. Use a one-way
door for an axis change. The compiler checks the pivot, parent frame and
travel before it accepts a rotated placement.

### Scripts

Use `vscripts` or `RunScriptFile` with a path relative to `scripts/vscripts/`.
Install the script on the game's search path. Check map and Compile report
missing files. The compiler does not run code or pack scripts.
Use `logic_script` slots `Group00` through `Group14` and `Group16` in CS:S.
These names follow each placement. Code, callback names and strings inside
scripts stay literal. Use an authored connection instead of `AddOutput`.

## Collapse references into editable geometry

1. Select the visible references and open **Edit instance reference…**.
2. Apply or cancel any edited reference fields first.
3. Set **Collapse** to **All visible references** or **Selected references**.
4. Click **Preview collapse…**.
5. Inspect **Reviewed contents**, its content counts and source routes.
6. Click **Apply collapse**, or **Cancel collapse** to discard the preview.

![Two collapsed arches; one arch's individual brushes are selected](images/collapsed-assembly.png)

**All visible references** is the default. It converts every visible root
reference, recursively, in one Undo step.

**Selected references** converts any nonempty set of selected complete visible
root references. **Visible root references** lists the available roots. Empty,
mixed or hidden selections stop the batch. No unselected reference is added to
the selection or converted.

With several references selected, **Editing reference** identifies the helper
whose file, position and rotation fields are shown. Those fields edit that
helper only; **Selected references** uses the complete selection.

Unselected and hidden root references and child files stay unchanged.
**Review collapse** transfers an idle shared preview to you before Apply or
Cancel. Selection, source or dependency changes require a new preview. Cancel
and prepare again to change the scope.

The result is independent editable parent content. Use **Open…** to edit a saved
child as a separate map; collapse does not write changes back to it.

Materialized content and retained references keep their original relative
compilation order across Save, Undo and later collapse operations. Ordinary
edits update the saved order automatically; new parent objects compile before
the ordered instance groups. Malformed or stale ordering metadata stops
preparation with an error.

> [!WARNING]
> Keep all HammeRR ordering metadata when saving through another editor.
> External compilers may ignore that order and include the metadata in their
> BSP or derive another brush-model pivot. Compile with HammeRR to retain the
> reviewed order and placement.

Collapse uses the same four-level preparation and supported content families
as compilation: world/detail/terrain, point/spot/sun lights, fog, CS:S spawns,
lighting origins and spotlight targets, static and runtime props, brush models,
runtime links, overlays, cubemaps, area portals, visibility clusters and occluders. Nested references are
materialized recursively. Child object color and logical layout remain attached
to the new objects. A multi-brush `func_detail` keeps one owner and its settings;
empty detail owners are retained. Reference markers are removed, consuming
their file, transform, name, marker color and marker layout.
Child file version/view settings remain local to the unchanged child files;
the parent's settings stay authoritative.

Lights retain their supported LDR/HDR values, appearance settings, composed poses,
bindings and scoped local targets. Collapse keeps entity connections and parents.
Review **Excluded by child regions** before you apply. Omitted objects stay in
the child file. New objects receive fresh editor IDs.

Overlay and cubemap face bindings follow the fresh side IDs of the same reviewed
geometry. Their compiler restrictions still apply: overlays use supported direct
world/detail or terrain faces; manual cubemap bindings use ordinary direct
world/detail faces. Automatic samples keep an absent `sides` field absent.
Cross-occurrence face references remain unsupported.

Static props keep their model, skin, collision, lighting, fade and DX settings.
Collapse requires a model built with `$staticprop`. It checks each skin
against its model and each `lightingorigin` against its own child.
A same-named helper in the parent cannot replace a
missing local helper. Source and intermediate model bounds must pass the
compiler check. Stationary brush models use the same
material-aware origin and initial-pose preparation as compilation. Changes to
checked model or material sources require a new preview. Props remain
compiler-handled native static props; collapse does not convert their meshes
into brushes.

Origin brushes and their supported editor metadata stay in the editable model.
HammeRR retains the prepared placement pivot for nested reuse, including
asymmetric origin volumes. Compilation checks the retained volume and uses that
saved pivot in the model's native coordinate frame. Editing the volume or
`origin` property starts a new authored pivot; body and display edits retain it.

Unsupported child entities, hidden child content, groups, layers, design notes, saved
atlas regions, nondefault child world settings and custom metadata require
separate preservation rules and refuse the whole batch. Reference group/layer
membership, attached notes and incoming bindings also refuse. The preview
reports fresh object IDs, separate complete expanded-to-authored ID maps for
emitted entities, compiler helpers, cubemap helpers and static props, and bounded
original leaf-face/entity provenance.
The preview details include each face/entity's captured root-to-leaf helper
route, with IDs authored in each containing file. Repeated occurrences of the
same original face or entity remain distinct. Apply retains these routes in
its captured preview report; they describe the reviewed sources.

Use a UTF-8 path for the saved parent. Snapshot and plan storage each cap at
64 MiB. Input text and metadata cap at 8 MiB and 131,072 items; work limits can
refuse smaller maps. Captured occurrence paths and their shared provenance slots
cap at 2 MiB. Provenance response copies cap at 1 MiB; exceeded copies show an
explicit diagnostic while the complete reviewed plan and counts remain available.

## Keep saved atlas regions in a child

1. Open the child VMF and [save named atlas regions](atlas-texturing.md#save-and-reuse-named-regions).
2. Save the child, then return to the parent.
3. Open **Instance contents…** and click **Load contents**.
4. Compile the parent normally.

Each child catalog uses the same bounded version and validation as the atlas dialog.
Valid opaque catalog extensions remain editor-only. Catalogs are never copied into the parent or BSP, and their stored image/material references do not load assets for compilation.
Malformed or duplicate catalogs, unsupported versions and unknown top-level map blocks reject. Nested and repeated references follow the same rules.
Changing only a saved region or catalog extension still makes prior previews and builds stale because dependency checks retain the complete original child file.

## Include a water box

1. Make a [water box](water.md#water-boxes) in the child map.
2. Keep the box origin. Leave stationary boxes unnamed. Save the child.
3. In the parent, keep each reference upright. Set yaw in steps of 90 degrees.
   Use the same rule for nested references.
4. Compile with **CS:S engine physics**.

The box, pivot and motion direction turn together. Collapse keeps the water
class. Leave a gap around the entire travel path in the assembled map.

## Include a stationary wall

1. Open the child VMF as a normal map and select its ordinary solid brushes.
2. Click **Tie to entity…**, choose `func_wall`, then click **Tie brushes**.
3. Enable **Advanced properties**.
4. Enter `origin` under **Property key** and a finite source pivot, such as `16 8 4`, under **Value**, then press Enter.
5. Keep the render fields at their neutral defaults and **Name** and **Global Entity Name** empty.
6. Save the child, return to the parent, and compile.

The installed FGD has no origin field for `func_wall`; use the raw property or
one visible resolved origin brush in the same entity. Compilation consumes that
origin brush. Containing references can translate and rotate the whole model
with its attached textures. The emitted entity keeps its `func_wall` class and
zero source pose.

Source `angles` must be absent or one canonical three-component zero value.
Use ordinary opaque SOLID body materials. Reserve **Shadows → Yes** for
eligible stationary `func_brush` models.

## Rotate a stationary child brush

1. Open the child VMF as a normal map.
2. Select an eligible `func_brush`.
3. Enable **Advanced properties**.
4. Enter `angles` under **Property key**.
5. Enter pitch, yaw and roll under **Value**, then press Enter.
6. For example, enter `15 35 10`.
7. Save the child, return to the parent, and compile.

Angles must be finite and within ±360 degrees per component.
The installed FGD has no labeled rotation field for this class; use the raw property.

Compilation resolves and consumes any origin brush first.
It rotates the stationary body and attached texture coordinates before applying containing reference transforms.
The compiled body has zero entity angles; the child VMF keeps its authored values.

![Stationary brush assemblies with different initial poses in game](images/stationary-child-poses.png)

The foreground assembly combines initial pitch, yaw and roll with a containing reference rotation.

Eligible child `func_brush` models with **Shadows → Yes** can cast [cutout or partial-transparency shadows](brush-texture-shadows.md#cast-from-a-stationary-child-brush-model) when **Brush texture shadows** is enabled in a lit build. **Colored texture shadows** adds base-RGB transport through admitted fractional materials. Without a global request, supported child texture shadows affect only lit receivers in the same model. General translucent effects remain unsupported. Effective origins and initial poses use the same lowering described above.
Eligible requested stationary children also [reflect their assembled baked maps](compile-and-play.md#bounced-light), with the existing bounce and material settings. Unrequested children do not become reflected sources.
The compiled entity does not retain the child's original angle value.
Use **Load contents** to see the posed body in the parent.

## Brush materials per reference

1. Open the child. Click **Faces** and select the sides.
2. In **FACE MATERIAL**, type `$Finish` in **Material path**. Click **Apply** and save.
3. Open the parent. Select the reference.
4. Set **Property key** to an unused slot, for example `replace01`.
5. Set **Value** to `$Finish brick/brickwall001a`. Press <kbd>Enter</kbd>.
6. Repeat for each placement. Use **Load contents** and enable
   **Instance contents** in **Textured** view.

Use a complete material name without `materials/`, a file extension or wildcards.
You can also use `brick/$Finish` and supply only the last part of the name.
Use a world, detail, terrain or supported brush-model face. Its normal compile rules still apply.

The child alone cannot resolve the texture. Set up texture-dependent operations
such as overlay fitting before you replace the material with a token.
Use [explicit forwarding](instance-authoring.md#forward-light-values-through-nested-references)
for a nested child.

## Entity values per reference

1. In the child, set a supported property to a token, for example
   `$Arrow` in an overlay's `material` field. Save the child.
2. In the parent, select the reference. Set `replace01` to
   `$Arrow decals/arrow_left`. Use a free slot for each additional value.
3. Click **Load contents**. Compile the parent.

| Child | Bind these values |
| --- | --- |
| `info_overlay` | Material, render order, UV limits and fade distances |
| `env_sprite` | **Name** (`targetname`), **Sprite Name** (`model`), scale, frame rate, flags, glow proxy size, HDR scale, render mode, FX, amount and color |
| `env_cubemap` | `cubemapsize` |
| `env_fog_controller` | Static fog settings within the [child limits](fog.md#fog-controllers-in-a-child-map) |
| `light`, `light_spot` | Built-in `style` from 0 to 11 |
| `light_spot` | [Entity to point at](#aim-a-child-spotlight) (`target`) |
| [Runtime props](#runtime-props-per-reference) | Model, skin, body, name, tint, fade and class-specific settings |
| `prop_static` | [Lighting Origin](#static-props-per-reference) (`lightingorigin`) and other prop settings |
| `func_brush` | `vrad_brush_cast_shadows` and supported `spawnflags` |
| `func_instance` | File, position, rotation, [name and style](#names-and-parameters) and forwarded values |
| Runtime entities | Writable FGD fields, target names, parent links and connection values |

The resolved value must pass the same checks as a literal. Keep class names,
keys, output names and face IDs literal.

To keep type hints, add one `func_instance_parms` to the child. Set
`parm1` to `$Arrow material`. Use `parm2` through `parm10` for other hints.
Each name must be unique. A hint supplies no value. The field on the
receiving entity determines which values it accepts.

## Runtime props per reference

1. Place a `prop_dynamic`, `prop_physics`, either class's `_override` variant or a `prop_physics_multiplayer` in the child.
2. Set a model and position. To vary the model, set `model` to `$Model` in **Advanced properties**. Save the child.
3. In the parent, [set a value](instance-authoring.md#set-values-for-one-placement) such as `$Model models/props_c17/oildrum001.mdl` on each reference to a physics prop.
4. Load the contents. Run **Check map** to check the model and collision data.

The compiler keeps the original class. Names follow the [placement scope](#names-and-parameters).
Use [local parents and connections](#connect-entities-in-a-child) for each copy.
The editor shows the authored pose. It does not run animation or physics.
For multiplayer props, **Check map** reports that it cannot verify spawn clearance.
The game can choose the collision mode from model data and server settings.

## Static props per reference

Use one assembly with different models, skins or collision settings.

1. In the child, select a `prop_static`. Enable **Advanced properties**.
2. Set **Property key** to `model` and **Value** to `$Part`. Press <kbd>Enter</kbd>.
3. Set `skin` to `$Finish` the same way. Save the child.
4. In the parent, select the reference. Set `replace01` to
   `$Part models/props_c17/oildrum001.mdl` and `replace02` to `$Finish 0`.
5. Set the values on each other reference. Use a skin that the model has.
6. Click **Load contents**. Enable **Instance contents** in
   **Overlays** to see the result. Compile the parent.

You can also bind `solid` (0, 2 or 6), `ignorenormals`, `disableshadows`,
`disablevertexlighting`, `disableselfshadowing`, `fademindist`, `fademaxdist`,
`fadescale`, `screenspacefade`, `mindxlevel` and `maxdxlevel`.
Use lowercase keys. Keep the whole model path in one value.
Props and lights share ten slots. Collapse writes the resolved values.

To change the lighting sample point per placement, add named `info_lighting`
points to the child. Set **Lighting Origin** to `$Probe`. On each reference,
set a slot to the exact local name, for example `$Probe window`.
**Load contents** checks the name before region filtering.

## Light colors per reference

Use one child map with different point or spot light colors in each reference.

1. Open the child VMF.
2. Select a `light` or `light_spot`, then enable **Advanced properties**.
3. Set **Property key** to `_light`.
4. Set **Value** to `$tint`, then press Enter.
5. Save the child and return to the parent.
6. Select an instance reference and enable **Advanced properties**.
7. Set **Property key** to `replace01`.
8. Set **Value** to `$tint 255 220 180 400`, then press Enter.
9. Open **Build settings…**.
10. Set **Build lighting** to **Direct LDR** or **Direct LDR + HDR**, then click **Close**.
11. Compile the parent.

For HDR, set the child's `_lightHDR` to `$hdr`.
Set the containing reference's `replace02` to `$hdr 255 240 220 600`.
Each reference can supply different values. Compilation keeps the saved child unchanged.
Use [compiled light inspection](compiled-lights.md) to check the effective LDR and HDR records.

![Two references to one arch use different baked light colors](images/instance-light-colors.png)

To bind sun and sky colors, use an unnamed `light_environment` in the child:

1. Open the child, select `light_environment`, and enable **Advanced properties**.
2. Set **Property key** to `_light` and **Value** to `$sun`, then press Enter.
3. Set **Property key** to `_ambient` and **Value** to `$sky`, then press Enter.
4. Save the child and return to the parent.
5. Select its instance reference and enable **Advanced properties**.
6. Set `replace01` to `$sun 255 220 180 200` using **Property key** and **Value**.
7. Set `replace02` to `$sky 180 210 255 40` the same way.
8. Choose **Direct LDR** or **Direct LDR + HDR** in **Build settings…**, then compile.

The child's `_lightHDR` and `_ambientHDR` also accept tokens.
Bind them in separate replacement slots; a literal `-1 -1 -1 1` keeps normal HDR inheritance.
See [sun spread bindings](instance-authoring.md#bind-sun-spread) to set soft-shadow spread per reference.
Baked lighting still permits one global `light_environment` across the parent and its children.

To bind an HDR gain:

1. In the child, enable **Advanced properties**.
2. Set **Property key** to `_lightscaleHDR` and **Value** to `$gain`, then press Enter.
3. Save the child and return to the parent.
4. Select its instance reference and enable **Advanced properties**.
5. Set an unused replacement slot, such as `replace03`, to `$gain 1.5`.
6. Choose **Direct LDR + HDR** in **Build settings…**, then compile.

`_lightscaleHDR` supports point, spot and sun lights.
For sky ambient gain, use `_AmbientScaleHDR` on `light_environment` and another replacement slot.
A gain binding must contain one finite, nonnegative number. Zero is valid.
An absent gain keeps the normal value of 1. An unresolved token has no evaluated gain.

Use `replace01` through `replace10`. Root values have the form `$name literal`.
Nested helpers may use `$name $ParentName` to [forward one immediate-parent value](instance-authoring.md#forward-light-values-through-nested-references).
Names are case-insensitive, with 1–64 ASCII letters, digits or underscores; the first character cannot be a digit.
Use a whole value or embed a token, as in `lamp_$Wing`. Each containing reference must supply every used parameter.

Missing, duplicate or unused bindings fail. Invalid effective values also fail, including in Fullbright builds.
An unresolved child template can be edited and saved, but cannot compile alone.
Refresh **Instance contents** in the parent to preview the resolved lights.
The child alone reports unresolved lamps.

Point and spot lights support `_light`, `_lightHDR`, `_lightscaleHDR`, `_fifty_percent_distance`, `_zero_percent_distance`, `_constant_attn`, `_linear_attn`, `_quadratic_attn`, `_distance` and `_hardfalloff`.
Spotlights also support `_inner_cone`, `_cone`, `_exponent`, signed `pitch` and [a local target](#aim-a-child-spotlight). See [cone and focus bindings](instance-authoring.md#bind-spotlight-cones-and-focus) and [pitch bindings](instance-authoring.md#bind-spotlight-pitch).
Sun lights support `_light`, `_lightHDR`, `_ambient`, `_ambientHDR`, `_lightscaleHDR`, `_AmbientScaleHDR` and `SunSpreadAngle`.
See [light falloff bindings](instance-authoring.md#bind-light-falloff-distances) for the distance rules.
See [legacy attenuation bindings](instance-authoring.md#bind-legacy-light-attenuation) for coefficient rules and percentage-distance precedence.
Bindings apply to direct child brush materials and supported entity fields.
Nested references bind their own direct children. Explicit forwarding can pass a literal through each of the supported four helper levels, including same-name passthrough.
Every hop must declare its binding. Implicit ancestor search, same-helper slot lookup, and recursive substitution are unavailable.

## Names and parameters

1. In the child, give each `info_lighting` or `info_target` a unique **Name**.
   You can also name an `env_sprite`.
2. For a prop or spotlight, use the exact name of its helper. Save the child.
3. In the parent, select the reference. Enable **Advanced properties**.
4. Set **Entity Name Fix Up**. For a stable prefix or postfix, set **Fix Up Name**.

| Setting | Result for name `lamp` and reference `west` |
| --- | --- |
| **Prefix** (default) | `west-lamp` |
| **Postfix** | `lamp-west` |
| **None** | `lamp` |

To set a nested name and style from the outer map:

1. Open the middle map. Select the nested reference.
2. In **Advanced properties**, set `targetname` to `$Wing` and
   `fixup_style` to `$Order`. Save the map.
3. In the outer map, select the middle reference. Set **Fix Up Name**
   to `west` and **Entity Name Fix Up** to **Prefix**.
4. Set `replace01` to `$Wing deck` and `replace02` to `$Order 1`.
   The inner **Postfix** changes `lamp` to `lamp-west-deck`.

Use `0` for **Prefix**, `1` for **Postfix** or `2` for **None**.
Resolve each nested value in its immediate parent.

Leave **Fix Up Name** empty to use the legacy `name` value, if present.
With both fields empty, the compiler uses `InstanceAuto1`, `InstanceAuto2`
and so on. It counts visible placements, including named ones, one level
at a time. A nested automatic name starts a new scope.

Collapse reserves the old positions. If a nested name depends on an
unselected branch, set **Fix Up Name** or collapse all visible references.
Adding, removing or reordering references can change automatic names.
If a new fix-up name or style would cut off a link to an entity in the instance, the
editor refuses it. Point the link somewhere else first. It also refuses a new instance,
or another child file, whose entities would take over a link that works. A name, style or
`replace01` to `replace10` value that the build could no longer use is refused with the reason.
You can still choose another child file first and then give it the values it needs.

Nested explicit names inherit the outer scope. For example, an outer **Postfix**
`west` and inner **Prefix** `hall` give `hall-west-lamp`.
A leading `@` keeps a name unchanged. Use it for a shared runtime destination.
Lighting origins and baked spotlight targets must stay in the same child.
CS:S can match some digits to letters. For example, `wing0-gate` and
`wingP-gate` collide. Choose distinct names for each placement and the
parent map. You can still give several doors in one child the same name
to open them together.

Use ASCII letters, digits and underscores. Separate local name parts with
hyphens. Use one part for **Fix Up Name**. Final names must fit 127 bytes.

## Aim a child spotlight

1. Open the child and click **Place entity**. Create `info_target` and set **Name** to `aim`.
2. Select a `light_spot`. Set **Entity to point at** to `aim` and retain valid **Pitch**, cone and light values.
3. Save the child. Set **Entity Name Fix Up** to **Prefix** on each reference.
4. Refresh **Instance contents…**, then compile the parent.

To aim each copy at a different point, add a second `info_target` named
`door`. Set **Entity to point at** to `$Aim`. Use `$Aim aim` on one
reference and `$Aim door` on the other. The compiler adds the prefix or
postfix after it finds the local point.

A target must match one visible endpoint in the same child. Match the case.
Missing, duplicate, external, coincident and colliding targets stop the build. Keep both lamp and endpoint inside a lit compile region.
Enable **Entity helpers**. Select the reference to see the spotlight direction. The parent counts targets before region filtering.
Baked light uses the authored target position. It cannot track motion in the game.

## Source ownership

The open parent document is authoritative. Child files are read from their checked saved paths.
Builds retain dependency identities; changed or missing children make old output stale or unavailable.
A failed expansion preserves the previous published BSP.

## Limits

- Four helper levels, 256 occurrences and 32 normalized requested paths, plus shared source and geometry budgets.
- Each reference resolves from the saved root parent's tree. Child symlinks and outside paths reject.
- Source and intermediate positions must remain within ±16384.
- Use `--fgd <game.fgd>` with `hammerr-compile` for game-specific entity and input types.
- Use translation only for `env_embers`, `trigger_wind` and `trigger_impact`.
- Child `func_ladder` and `func_territory_respawn_area` are unavailable in this CS:S workflow.
- Keep [child regions](compile-regions.md) inside the assembly. Only parent regions add a seal.
- Child overlay and cubemap bindings cannot cross occurrence scopes or target unsupported owners.
- Child cubemaps accept case variants of `sides`; duplicate keys and unsupported aliases reject.
- Inspect the current diagnostic for exact class and material restrictions; admission differs by compiler consumer.

<!-- page-nav -->

---

[← Instance contents](instance-contents.md) · [Manual](README.md) · [Instance references →](instance-authoring.md)
