[← Manual](README.md)

# Entities and logic

Place game objects, edit their properties and connect outputs to inputs.

## Place an entity

1. Click **Place entity** in the tool rail, or open **Entity → Place entity…**.
2. In the **Entity** tab, choose a class. Search by name if it is not listed under
   **Recent** or **Common**.
3. Choose a **Model** or decal material when the class needs one.
4. Click in the viewport. The entity stands where you clicked.
5. Click again for another one, or click **Done**.

In a 3D view the entity lands on the surface under the pointer. Trigger volumes are
skipped, so you can place things inside a buy zone or bomb site. In a flat view it
keeps the depth of the selected entity. **Distance** keeps it away from the surface
and **Turn to match the surface** turns it with a wall or slope. **Place in the
center** uses the middle of the view.

The new entity is selected. Open the **Inspector** tab to set it up; the tool waits
until you return to its tab. Each placement is one Undo step.

For surface marks, see [Place a decal](overlays.md#place-a-decal).

## Edit properties

1. Select an entity.
2. Change labeled fields in the inspector.
3. Use sliders, color pickers and asset browsers where available.
4. Use **Advanced properties** for additional raw keys.

A typed value applies when you leave its field, press **Enter**, select
something else or use a command such as **Save** or **Duplicate**. It always goes to the entity
you typed it for. Press **Esc** to bring back the old value.
If the text cannot be used, the old value comes back, the status bar gives the
reason and the command does not run. Repeat it when the value is right.

If a key occurs more than once, check its stored spelling and values.
Resolve duplicates before editing that key. If the value changes while
the color picker is open, reopen the picker before applying a color.

If a choice list omits its declared default, select **(FGD default)** to
restore that value. A different unlisted value appears as **(stored value)**.

With several entities selected, click **Edit properties…** in the Inspector.
Blank mixed fields preserve each entity's value. Click **Apply properties** to commit the draft.

### Colors

1. Open a color picker in the inspector or **Edit selected entity properties…**.
2. Choose **RGB**, **HSV** or **HSL**, then adjust the channels. **Brightness** stays separate.
3. Under **Saved colors**, choose **Palette → My palette, for every map**, or **This map's palette** for colors carried in this VMF.
4. Enter a **Name**, then click **Save as new**. To change a selected entry, use **Replace**, **Rename** or **Delete**. Renaming uses the new text in **Name**.
5. Select an entry and click **Use** to load its exact color into the picker. Click **Apply color** to apply it, or **Cancel** to leave the entity unchanged. In a property draft, finish with **Apply properties**.
6. Save the map to keep its palette. **Undo** and **Redo** restore map palette changes independently of color/property changes. Your own palette is saved at once.

Cancelling a color or property draft keeps explicit palette edits. Switching **Palette** and using saved colors preserve brightness. Each source supports 16 colors, with exact case-sensitive names of 1–48 characters and at most 128 UTF-8 bytes, without surrounding whitespace or control characters.

Use **Reload** after another editor or an Undo changed the palette. Malformed or unsupported palette data stays preserved and unavailable; it is never replaced with an empty palette. Finish other drafts and viewport gestures before changing the map palette. Its own current property picker can save palette changes while retaining the pending property edits; ordinary history navigation can make those property edits stale.

## Lights and helpers

Place `light`, `light_spot` or `light_environment` for point, spot or sun lighting.
Set color, brightness, falloff and direction through entity properties.
Spot cones, resource icons and supported FGD guides show placement and orientation.
For `light_spot`, a blank or zero inner angle means 10°. A blank or zero outer
angle uses the inner angle. Set both to 180° for a point light.
For `light_dynamic`, a positive first angle points down. If you also set
a nonzero legacy `pitch`, use the opposite sign for the same angle.
If the guide cannot resolve the color, target or cone, check the preview warning.
For reusable child maps, see [light colors per reference](instances.md#light-colors-per-reference).

![A selected spotlight with its cone guide](images/spotlight-guide.png)

The **Entity icons**, **Sprites** and **Guide models** viewport switches control resource guides independently.
**Models** and **Entity helpers** control mesh and ordinary guide display.
Selection outlines, exact bounds and known error markers remain available.
See [Helpers and selection presentation](selection-presentation.md).

### Inspect property guides

1. Select an entity and enable **Overlays → Entity helpers**.
2. Enable **Advanced properties** to read the helper summary, defaulted fields and unavailable-guide reasons.
3. Edit the existing property fields, such as **Mins** and **Maxs** on `info_node_link_controller`, or **Path radius** on `path_track`.

![Path cylinders, a wire box and a spotlight cone beside brush and model geometry](images/entity-property-guides.png)

Wire boxes use offsets from the point origin or brush bounds center and remain
world-aligned. Typed `origin`, `vecline` and `axis` guides use absolute world
coordinates. Cylinders read each radius from its resolved endpoint entity.
Declared lines and typed property guides can accompany brush and model geometry.
Brush line endpoints use bounded brush centers. Typed-coordinate markers are
fixed wire crosses; edit their existing property fields. Visual guide bounds do
not change object bounds, picking or framing.

### Inspect a property radius

Place `env_firesensor`, set **Radius**, then select it to inspect its radius guide.
Zero or negative values suppress the guide with an explanation.

![A property-driven radius guide around an entity](images/entity-radius.png)

### Inspect a Source projector guide

1. Place and select `env_projectedtexture`.
2. Enable **Advanced properties**.
3. Set **FOV**, **NearZ**, **FarZ** and **Pitch Yaw Roll (Y Z X)**.
4. Check **Source projector guide** in the helper summary.

![A projector frustum shows direction and coverage](images/projector-guide.png)

The guide shows bounds, not a rendered projected light.
Supported FGD line, node-link, sphere, frustum, icon and model helpers follow their declared properties.
Line and cylinder targets use unique literal names, ignoring ASCII letter case.
Missing or ambiguous targets report errors rather than invented endpoints.
Zero-argument `studio()` and `studioprop()` use the normal authored-model
workflow and **Models** switch. An unset optional model stays unset.
Authored model fields, declared model properties and specialized helpers retain
precedence over literal FGD model guides. An authored-model error stays explicit;
another helper asset never replaces it.

## Load extended entity definitions

1. Create a root FGD that includes the game FGD and extensions.
2. Open **Entity → Place entity…** and click the folder button, **Load FGD…**.
3. Choose the root FGD.
4. Check the note at the bottom of the window. It shows how many classes were
   loaded, or what went wrong.
5. Search for the updated class.

After changing the root or included definitions, use
**File → Content refresh… → Reload content** to refresh the current content
configuration together. Use **Load FGD…** to choose a different root.
`@ExtendClass base(...)` uses the base members present at its declaration.
Earlier extensions can update those property values; later-added members and
base helper lists are not inherited. Direct extension helpers apply to the
target. Missing bases and replaced captured members report errors.
Invalid flag numbers and non-integer flag selectors stop FGD loading.
An omitted or zero selector leaves a flag off. A nonzero integer turns it on.
Give each concrete class a unique name, including when you ignore case.
An FGD map size is only information; it does not override compiler bounds.
FGDs without `@version`, including ordinary CS:S definitions, remain valid.
Declared versions are compared with the verified Hammer++ resource version 9
for freshness diagnostics. They do not select a different grammar or certify
compatibility with another game or editor.
Use MCP `get_entity_definitions` to inspect individual declarations, diagnostics
and source locations.

Loaded `@AutoVisGroup` entries appear in
[Working region → Categories and exclusions](working-region.md#categories-and-exclusions).
Loaded `@MaterialExclusion` directory rules are optional in the
[material browser](textures.md#use-fgd-directory-rules). Neither changes saved
map visibility or compilation. Unknown catalog directives report load errors
instead of being silently skipped.

## Brush entities

1. Select brushes.
2. Click **Tie to entity…**.
3. Choose a class, then click **Tie brushes**.

Use **Move to world** to return eligible brush entities to the world.
For class changes, model choices, connections and names across selected sets,
see [Bulk entity workflows](bulk-entities.md).
An `origin` material brush can define a supported runtime pivot; see [compilation](compile-and-play.md#brush-entities-and-pivots).

## Connections

1. Select an entity and open **Connections…**.
2. Click **Add connection**, or click a connection in the list to edit it.
3. Fill in **When this fires**, **Send to** and **Run this input**. Matching
   names appear while you type; the arrow shows all of them.
   Press <kbd>↓</kbd> and <kbd>Enter</kbd> to take one, or <kbd>Tab</kbd> to
   go on to the next field.
4. Set the parameter and delay.
5. Under **How often**, choose **Every time**, **Only once** or **Limited number of times**.
6. Click **Apply connection**.

Some VMFs store outputs as entity properties. **Connections…** lists
recognized property outputs first, then the outputs in the `connections`
block. Load the game FGD for custom outputs. Rename updates both forms.
An edit in **Connections…** saves the entity's outputs in a single block.

Names that only exist in an [instance](instances.md) are offered too and marked
**in an instance**. Hidden entities do not count as targets, because the build leaves them out.
If an instance cannot be read, or the map is too large for that, the window says so.
Links may then reach entities that are not listed.
Switch to **Incoming** to see what triggers this entity.
**Close** discards an unfinished connection.
FGD suggestions describe available names and parameters; they do not prove runtime support.

## Inspect connected logic

1. Select the entities to start from, or select nothing to see the whole map.
2. Open **Entity → Names and connections → Entity graph…**. The graph is drawn at once.
3. Under **Follow**, choose **Outgoing**, **Incoming** or **Both**, and set **Steps** to how far to follow (1 to 16).
   Turn on **Look inside instances** to include the objects of placed [instances](instances.md).
4. Click a box or a label to see its details. **Select in map** and **Show in view** act on the clicked entity.
5. **Select all shown** and **Show all in view** act on every entity in the graph.

The graph follows your changes to the map. To start from other entities, select
them and click **Use selected entities**, or click **Whole map**.

| To do this | Do this |
| --- | --- |
| Pan and zoom | Drag the background, and scroll |
| Move a box | Drag it. **Reset layout** puts all boxes back |
| Search | Choose **List** and type a name, class, output or input |
| Find broken targets | Choose **List → Unknown targets**. It always covers the whole map |
| Say who `!activator` and `!caller` are | Expand **Special targets** and enter an entity |

![A directed entity graph with read-only instance lights](images/entity-graph-canvas.png)

Name matches reach every matching entity before classname fallback is considered. Patterns follow installed CS:S byte matching, rather than general glob syntax. Each link shows how its target was found; separate connections and fan-out targets remain separate. Cycles are retained. `!self` and `!caller` use the scenario caller; `!activator` needs an explicit scenario identity. Player, picker and other live-game identities remain unresolved. The scenario describes lookup without executing inputs or simulating event propagation.

**Expanded instances** uses checked [instance preparation](instances.md), including child name fixups and source provenance. Selecting an instance helper as a root includes its prepared child entities. Child nodes are read-only; selecting them selects the original root helper. Framing uses prepared transforms and refuses unresolved brush-model pivots or missing model presentation. Unsupported child content refuses expanded inspection instead of falling back to the authored graph.

Saved **Hide** entities and unapplied drafts are excluded; temporary editor exclusions do not change connectivity. Finish geometry drafts and active viewport gestures before selection or framing. Box positions are not saved, and reset when the graph changes.

## Select by class

1. Open **Find objects…**.
2. Enter a class in **Entity class contains…**, for example `light`.
3. Enable **Exact class** to exclude classes such as `light_environment`.
4. Inspect the rows, then use **Select all matches**.

For multiple exact classes, enter one full name per line in **Classes (any exact)**,
for example `light` and `light_spot` on separate lines. Any listed name can match;
**Entity class contains…** and other filters still apply. Clear the field to
remove the set. Class sets do not expand inheritance or wildcard patterns.

Class matching ignores letter case. With **Exact class** off, it matches part
of the class name.

## Rename safely

For a quick rename, type the new name in the Inspector's **Name** field. Links that
use the old name follow in the same undo step. If a link needs your decision,
**References and rename…** opens.

To check the links first:

1. Open **References and rename…** for the selected entity.
2. Review incoming references and connections.
3. Enter the new name.
4. Check **What will change**.
5. Click **Apply rename**.

Exact references, including **Bomb Mount Target**, change in the same undo step.
Rename also checks the recipients of existing outputs and refuses a name that
would redirect one.

Rename cannot turn a spotlight or static prop link into an
[instance parameter](instances.md#names-and-parameters). To use a parameter,
edit **Entity to point at** or **Lighting Origin** directly.

## Share a name

Give several entities the same name to control them together. For example, one
output to `hall_lights` switches every light with that name. The **Name** field
says how many entities have the name.

| To do this | Do this |
| --- | --- |
| Add an entity to a group | Type the group's name in **Name** |
| Add a copy to a group | Press <kbd>Ctrl</kbd>+<kbd>D</kbd>. The copy keeps the name; only path nodes and trains get a new one |
| Take one entity out | Type a new name in **Name**, or clear it. Links stay with the others |
| Rename the whole group | Open **References and rename…** and tick **Rename all … entities** |
| Name several at once | Use [Rename selected entities…](bulk-entities.md#rename-several-entities) |

If something already points at the entity you add, **References and rename…**
opens first, because those links would then reach the whole group. A field such as
**Parent** uses only the first entity with that name. The window also opens if the
name has only one entity so far, or if the first one would change.
While it is open, other renames and commands such as **Save**, **Duplicate** and
**Compile** wait until you apply or cancel it.

Entities in [instances](instances.md#names-and-parameters) count too. The editor refuses a
name that the build needs for a light target in an instance.

Path nodes and trains need a name of their own. No other entity can take it, and an
entity that shares its name cannot become a path node or a train. The game mixes up some
digits and letters in names, such as `rail_1` and `rail_Q`, so the editor refuses those
pairs too.

A build supports 32 named light groups, and one surface can take light from three
of them besides unnamed lights. Share a name between lights that switch together.
They must also share **Light pattern** and **Initially dark**.

A spotlight or a prop's lighting origin aims at one entity. The build uses the
entity whose name is spelled exactly the same, even if another name differs only in
upper and lower case. If several entities have that name, the build stops and says so.
A brush entity counts when it has an origin: a typed one or an origin brush. Only the
build knows which materials make an origin brush, so the editor asks you to check such
a link when it cannot be sure.
Static props, overlays, cubemaps and other entities that the build puts into the map
itself do not count as targets of a light.
Static props, cubemaps, detail brushes, instances, **info_lighting** and **info_null**
are gone in the game, so outputs and parents cannot reach them either. If one of them
shares a name with such a target, links follow the target when you rename it. The build
also leaves out hidden entities, and areaportals and occluders without a visible brush.
Lights and decals stay only if they have a name, because an output could switch them.
An overlay also stays only with a name. It then belongs to the class
`info_overlay_accessor`, so an output to that class reaches it too.
An output finds entities by their class as long as nothing in the game has that name. The
last entity that such an output finds cannot get another class until you change the output.

See [Switchable lights](switchable-lights.md) for a complete light switch.
[Linked paths](path-authoring.md), ropes and parents need a name that only one entity has.

## World settings

Open **World settings…** to edit map-wide properties such as sky, water current and damping.
Click **Apply properties** to keep the draft, or **Cancel** to discard it.
A value that you have not finished, such as a single `-`, stays in its field, and
**Apply properties** waits until you correct it.

## Limits

- The graph describes authored or prepared I/O; it does not execute inputs, predict runtime spawning or establish input support.
- Graph admission caps the chosen source scope at 8,192 entities, 32,768 stored connections and 8 MiB of inspected source text. Individual labels/connection fields cap at 4,096 bytes. Expanded inspection also uses the existing instance preparation limits. Work and storage limits can refuse smaller maps explicitly.
- A traversal reaches at most 2,048 nodes and 8,192 relationships within the chosen depth, including boundary cycles. Actions recompute the complete traversal; a page is never treated as the full selection.
- The desktop **Canvas** admits at most 512 nodes and 2,048 relationships. Larger traversals remain available through **List** and connected selection/framing; no partial canvas is drawn. Zoom ranges from 10% to 400%.
- An instance containing only world brushes supplies no entity graph roots. Expanded framing requires bounds for every requested node and may refuse when inspection and selection are available.
- Custom classes and raw properties can be retained without being supported by the compiler.
- Helper images, meshes and bounds do not establish game collision or runtime appearance.
- Guides cover checked static properties, not parenting, animation, simulation or runtime I/O.
- Declared line guides support up to 64 declarations per source and 128 displayed lines per scene.
- Wildcard helper targets, unsupported binding aliases and malformed declarations remain unavailable with explicit reasons.
- Use **Reload material assets** for changed icons, **Reload models** for changed model geometry, or **File → Content refresh… → Reload content** for mounts and FGD definitions together.
- Changed source or replaced drafts require a fresh review before applying edits.

<!-- page-nav -->

---

[← Sounds](sounds.md) · [Manual](README.md) · [Switchable lights →](switchable-lights.md)
