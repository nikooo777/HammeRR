[← Manual](README.md)

# Compile and play

Build a CS:S BSP with integrated geometry, visibility, lighting and optional engine physics.
The compiler remains experimental. Check diagnostics before using a build.

## Build a playable map

1. Seal the playable area with ordinary world brushes.
2. Add a player spawn inside the sealed area.
3. Add lights, materials and any required entities.
4. Save the VMF.
5. Choose **Build → Build settings…**.
6. Choose **Build lighting → Direct LDR** or **Direct LDR + HDR**.
7. On Linux, choose **Physics bodies → CS:S engine physics** for physical collision. On Windows, use **No physics bodies** and leave **Generate reflections** off.
8. Click **Compile**. The window switches to **Results**.
9. Read **WARNINGS AND ERRORS**. Click **Show in viewport** to go to a problem.
10. Click **Play built map**.

![A courtyard compiled by HammeRR and displayed in CS:S](images/showcase-native-pool.png)

**Run map** builds, then launches the successful result.
Game launches use `-insecure` and LAN mode (`sv_lan 1`). Steam must be running.
Game installation paths must resolve to UTF-8 paths. Unsupported paths return an explicit error.
Play reserves its temporary BSP until cleanup. If another program replaces
that file, cleanup reports the change and leaves the replacement in place.

## Controls

| Control | Location | Action |
| --- | --- | --- |
| **Build settings…** | **Build** menu | Configure the next build, including before the first build. |
| **Build results…** | **Build** menu | Read progress, captured settings and diagnostics. |
| **Inspect compiled map** | **Build** menu | Open baked lightmaps, surfaces, prop vertices, lights, visibility or details. |
| **Compile** | Toolbar | Build without launching the game. |
| **Run map** | Toolbar | Build and play. |
| **Build results…** | Status bar at the bottom | Open the same **Results** view. |
| **Play built map** | Status bar at the bottom | Launch the last successful compatible output. |
| **Cancel build** | Status bar at the bottom | Cancel the owned job and wait for cleanup. |
| **Stop map** | Toolbar, while the game runs | Stop the owned game process. |
| **Game log** | Toolbar | Read game output. |

Changing settings does not change a running build. Failed or cancelled builds preserve the previous published BSP.
Builds use a captured source and settings snapshot.
The compiler tracks material inputs it reads, including ordinary builds with packing
and texture shadows off. It also tracks consumed detail dictionaries, models, materials
and sprite atlases, plus surface definitions consumed by engine physics.
Changed inputs require another build before **Play built map**.
Unused runtime assets are outside this guard.

## Frame a build diagnostic

1. Click **Compile** and wait for the build to finish.
2. Open **Build results…** in the status bar at the bottom.
3. Expand a grouped warning if shown. Find a diagnostic with a recorded world position.
4. Click **Show in viewport** to move the camera there.
5. Enable **Full report** to copy the complete retained report.

Framing preserves selection and map edits. Coordinates belong to that build;
they can refer to an older map state. Finish or cancel active viewport gestures
before framing.

Errors come first, then warnings. **Technical notes** at the end describe how the
map was built and need no action.

Only the latest finished job's first 100 diagnostics are retained. You can frame
leaks, warnings about an entity, lighting receiver errors, including
material-emission failures, missing-probe cell references, and point/spot source
diagnostics with valid world origins. Invalid or absent
origins, unclassified positions and model-local positions remain unavailable.
This action does not select or resolve an authored object.

Repeated reflection warnings share **Map reflections are not generated**. Expand
the heading to see each object and its **Show in viewport** action.
**Full report** keeps every individual message.

## Build settings

Options are grouped by topic. Click the help button beside an option to read
what it does. A greyed-out option says what it needs.

| Setting | Use |
| --- | --- |
| **Fullbright** | Geometry checks without baked lighting. |
| **Direct LDR** | LDR lightmaps and light records. |
| **Direct LDR + HDR** | Both lighting channels and required HDR map data. |
| **Terrain lighting normals** | **Authored smoothing** or **Native client normals**. Native mode requires a lit build. |
| **Fast (conservative)** visibility | Faster, conservative visibility. |
| **Detailed (portal clipping)** visibility | More precise portal visibility. |
| **Indirect light** | Direct only, or one to four diffuse bounces. |
| **Bounce switchable lights onto models** | Let models respond to reflected light in CS:S. Requires at least one bounce. |
| **Brush smoothing angle** | Smooth ungrouped brush corners from 0° to 90°. |
| **Sampling quality** | Fast (32 directions), Balanced (128 directions), or Detailed (512 directions). |
| **Postprocess order** | Run lighting before physics, or physics before lighting. |
| **Brush texture shadows** | Use supported cutout or translucent brush and terrain textures for light blocking. |
| **Colored texture shadows** | Tint baked light through admitted fractional textures; requires **Brush texture shadows** and lit mode. Default off. |
| **Bake static-prop vertex lighting** | Bake vertex colors and any [lightmaps requested on individual props](static-props.md#bake-prop-lightmaps). |
| **Generate reflections** | Capture and pack scene cubemaps with private CS:S clients. |
| **Reflection bounces** | Choose 1–4. Extra bounces let reflective faces show other reflections. |
| **Generate radar overview** | Draw a top-down cutaway and pack the CS:S overview into the BSP. |
| **Pack sky assets**, **Pack liquid assets**, **Pack static prop assets** | Pack supported material and model dependencies. |

**Lighting work limit (millions)**, under **ADVANCED**, bounds lighting preparation, ray searches and shading. Click **Apply work limit** after editing it.
Exceeding the allowance fails explicitly. Increase it only when the intended map and settings justify more work.
The highest limit is 1,000,000 million.
The settings of a map come back when you open it again. Use [build recipes](build-recipes.md) to share them between maps.

**Postprocess order** applies immediately to the next build. Read the effective
plan beneath it for stages skipped by the current lighting and physics settings.
Geometry and visibility stay first. Packing, radar generation, reflection capture and publication
keep their fixed order afterward. A failed stage stops the build and preserves
the previous published BSP. **Build results…** retains the job's captured plan.

With **Pack sky assets**, **Checking sky assets** validates dependencies before
lighting or physics; final packing and publication still follow those stages,
and an error preserves the previous BSP.

### Radar overview

1. Open **Build → Build settings…**.
2. Turn on **Generate radar overview**.
3. Leave **Radar ceiling Z** at `auto` to cut 64 units above the highest team
   spawn. For a different floor, enter a whole-number Z and click **Apply height**.
4. Choose **Compile** or **Run Map**. CS:S loads the player radar and spectator
   overview from the BSP. Keep the BSP's filename when sharing it.

![An automatically generated indoor overview with the roof removed](images/radar-overview.png)

The overview uses upward-facing world brushes and terrain below the cut, with
outlines at edges and height changes. It uses one layer in CS:S. Brush entities
and models are omitted. Solid 3D skybox scenery below the cut can appear.
Automatic mode needs a valid team spawn. If generation fails, the previous BSP
stays available.

### Terrain lighting normals

Choose the normal field used to bake terrain lighting.

1. Open **Build → Build settings…**.
2. Set **Build lighting** to **Direct LDR** or **Direct LDR + HDR**.
3. Under **Terrain lighting normals**, choose **Authored smoothing** or
   **Native client normals**. The setting applies to the next build.
4. Compile, then open **Build results…**. Read the captured mode and terrain
   normal input report. Native mode includes its CPU and arithmetic settings.

**Authored smoothing** is the default. It uses **Automatic**, **Hard borders**
or **Angle limit** and samples the triangles.

**Native client normals** uses the emitted CS:S grid and its shared border
normals. Direct light samples cell centers. Bounces sample the lightmap grid
points. Both use VRAD normal interpolation and bump directions. The setting
does not change the editing view.

For normal maps, use a plain `LightmappedGeneric` or `WorldVertexTransition`
material with a static `$bumpmap`. The second layer can use `$bumpmap2`.
If you omit it, both layers use the first normal map. Set
`$nodiffusebumplighting 1` to use only the base lightmap.

> [!NOTE]
> Native mode requires an x86-64 Intel or AMD CPU. Missing textures,
> unsupported normal-map effects and incompatible builds stop compilation.
> The normal calculation uses the CS:S Linux64 build 25338318 profile.
> HammeRR keeps its own light transport and filtering.

## World geometry and visibility

Structural brushes divide space and seal the map. `func_detail` contributes surfaces without structural splits.
Supported hint planes, areaportals, fading portal windows and occluders control visibility.
Use [visibility clusters](visclusters.md) only where their grouping is appropriate.

The compiler removes whole internal caps between opaque solid detail brushes.
It accepts exact reversed native boundaries, or exact containment by a flat
rectangle aligned to the world axes. Each face must come from one original
brush side. Both brushes need supported drawn opaque materials on all original
faces. For containment, the larger face stays intact. Partial overlaps are not
split; this does not form a general union of detail brushes.

For a basic areaportal:

1. Put a sealing brush across each opening. Select the brushes that need one control.
2. Use **Tie to entity… → func_areaportal**.
3. Choose **Initial State**, and name it if logic must control it.
4. Compile and inspect **Visibility areas**, **Areaportals** and diagnostics.

In a child VMF, place the portal across the final opening. Keep its
rendered and foreground models in that child. The compiler scopes these
names per copy and checks the area boundaries in the assembled map.

For a fading portal window:

1. Use **Tie to entity… → func_areaportalwindow**. Set **Rendered Window** to the
   name of its rendered brush model. **Foreground bmodel** is optional.
2. For a nonzero initial rotation, use `func_brush` models. Select the controller
   and each bound model in turn. Under **Advanced properties**, enter `angles`
   in **Property key**, enter the same three values in **Value**, then press <kbd>Enter</kbd>.
3. Use the resulting **Rotation → Pitch**, **Yaw** and **Roll** fields to adjust
   the matching rotations. They rotate about Y, Z and X. Each value must be
   between −360 and 360 degrees. Keep the controller and bound models unparented.
4. If used, give the foreground model the same **Position** as the rendered model. The posed
   **Rendered Window** bounds must enclose the complete portal volume. The
   foreground bounds must enclose the rendered model bounds.
5. Set **Fade Start Distance**, **Fade End Distance** and **Translucency limit**.
   Compile and inspect diagnostics. The foreground does not fade; use a frame or grille.

![Rotated portal window with a visible foreground frame](images/rotated-portal-window.jpg)

Use unique literal model names. Native matching accepts case variants and some
other character aliases. Multiple matches fail, including matches to point
entities. Wildcards and procedural names are unsupported. Mismatched initial
rotations, parenting, unsupported portal shapes or invalid bindings stop the build.
Runtime model movement is unsupported.

One controller can cover multiple coplanar openings between the same two areas.
Each connected portal volume must reach both areas. The compiler preserves separate
convex interface fragments, including gaps between openings. Touching controls can
use separate keys when both separate the same two areas. Overlapping controls,
serial touching volumes and noncoplanar interfaces under one key stop the build.

A closed areaportal draws no wall. Close it behind an opaque door or other cover.
Areas remain connected while any parallel portal is open.
Portal visibility in water reflections can be incorrect in CS:S.

Each build supports at most 191 plain and window portal controllers combined.
Exceeding this limit stops compilation before publication.
Each compiled interface fragment supports at most 32 corners. A controller supports
up to 4096 visible source brushes, subject to native record, vertex and work limits.

Failed BSP splits report the captured plane and volume bounds. Source candidates
are listed separately; a shared plane does not identify one brush as the cause.
Visibility-limit errors include refused work and input geometry counts.
Repeated unsupported-material warnings show affected brush/side totals and
bounded source examples.

On ordinary materials, `%compilepassbullets` produces **GRATE** contents and
retains the authored drawing and alpha settings. GRATE does not seal the map;
CS:S shots use grate penetration logic.

Clip flags take precedence over `%compilepassbullets`, as in Valve's stock
**toolsplayerclip** material. Player clips block players and pass bullets;
NPC clips block NPCs. They stay invisible, do not split visibility and retain
their dedicated collision contents in BSP and engine physics. Other unsupported
special-content combinations reject. Existing texture-shadow limits apply.
`%compilenochop` retains the native surface flag.

## Lighting

Point and spot lights support color, brightness, falloff and checked directions.
Use **50 percent falloff distance** and **0 percent falloff distance** for controlled attenuation.
Named lights can use supported switching and built-in patterns. Custom or unsupported appearances reject.
These point/spot styles can coexist with **Bake static-prop vertex lighting**.
The VHV base stores style 0. The game adds direct light as the style changes.
[Per-texel prop lightmaps](static-props.md#bake-prop-lightmaps) require static
lighting inside the model bounds. Keep switchable lights outside that range.
Enable **Pack static prop assets** for different LDR and HDR images.
Each face supports four styles, including Normal. If this limit is exceeded,
the build error identifies the source side, sample position and light groups.
Remove unnecessary light names or reduce overlapping groups.

For spotlights, set **Pitch Yaw Roll (Y Z X)** and cone angles.
For sun, place one `light_environment` and set **Pitch**, direction, **Brightness** and **Ambient**.
For both lights, a zero or absent `pitch` uses the first value in `angles`.
Positive values aim up. A spotlight with a target aims at that target.
Set **SunSpreadAngle** for soft sun shadows. Only sky-visible rays admit the sky contribution.

![Baked lighting and shadows in the compiled courtyard](images/courtyard-native-shadows.png)

Use [material emission](material-emission.md) to bake light from supported
world/detail surfaces through **World settings… → Emission file**.
The default-off [**Exact emission visibility**](material-emission.md#exact-brush-terrain-and-prop-shadows)
World control supports uniquely owned world/detail and eligible stationary
**Shadows → Yes** `func_brush` emitters with certified ordinary native outward
fans and a simple convex projection. Eligible fans can be planar or nonplanar.
Each native triangle uses its actual plane. Nonplanar textures require exact
coverage per original fan triangle before colour groups combine, including black.
Texture colour selection keeps nearest mip0 RGB and binary64 UV semantics.
The whole emitting BSP face excludes its own emission; receiver grids stay
unchanged. Other receivers retain all owning-hull shadows. Converted binary64
kernel vertices must stay on each actual source triangle plane, with all
converted coverage inside the exact visible region.
Shadow casters use certified closed convex opaque or binary-cutout brush hulls,
including oblique hulls, and actual opaque or binary-cutout terrain and admitted
static-prop triangles. Uncertified fans or projections, primitive overrides, displacement
sources and failed required texture coverage remain unsupported.
Unsupported sources, geometry or numeric bounds stop the build.
The default-off **Native direct emission** World control adds a separately
described runtime centroid approximation; static previews remain static.

### Lightmap boundary sampling

On planar brush faces, each lightmap sample covers a one-luxel square. A fully
covered square keeps its exact grid point. At a boundary, the compiler clips the
square to the face and samples the covered area's centroid. For valid
padding with no covered area, it first centers the square at the nearest face
point, then clips it.

This rule applies before origin clearance in direct and bounced lighting.
On planar faces, clearance tries the native normal first. If that direction has
no valid placement, it can check a bounded set of directions outward from the
source, based on real blocking planes. Each candidate must pass the same geometry
checks within a 0.5-unit radius. Separate blockers stay active. Invalid geometry,
unsupported arithmetic, exhausted search and resource limits remain errors; cancellation
stops the build.

Buried samples receive no direct or bounced light only when same-owner opaque
shadow hulls with exact opposite cap planes enclose them. Exposed edges still
need a certified origin. Texture-transmitting and sky hulls do not qualify.

### Bounced light

Choose one to four diffuse bounces under **Indirect light**.
World and terrain surfaces reflect light using their material properties.
Unlit surfaces keep the shadow behavior of their materials.
Eligible stationary **Shadows → Yes** `func_brush` models also reflect their
baked maps into world, terrain, same/other brush models, ambient, details and
opted-in static-prop vertices. Root models and assembled children use their
compiled initial pose, including admitted opaque and enabled cutout, fractional
and colored material forms.

1. Select an eligible unnamed, unparented stationary `func_brush`.
2. Enable **Advanced properties**, set **Origin (X Y Z)** and set **Shadows** to **Yes**.
3. Choose **Direct LDR** or **Direct LDR + HDR** in **Build settings…**.
4. Choose one to four bounces under **Indirect light**. Enable **Brush texture shadows** for admitted alpha materials and **Colored texture shadows** when needed.
5. For a child model, save the child and compile its parent. For a root model, compile the current map.
6. Inspect the result through **Build results… → Baked surfaces… → Prepare → Show**.

Enable **Bake static-prop vertex lighting** for static-prop receivers.
Map and vertex receivers keep the chosen zero-to-four bounce depth. Ambient and
detail receivers retain filtered sampling of final baked maps.
Stored prop vertex colors remain style 0; supported runtime point/spot styles are separate.
Enable [**Reflect light from static props**](static-props.md#reflect-light-from-static-props)
with **Bake static-prop vertex lighting** to include eligible root-LOD static-prop
sources in the same bounce depth. The option defaults off; ambient and details
sample the final output.

![A stationary green brush model reflects light onto the floor and a separate brush](images/stationary-model-reflection.png)
Moving, parented and unrequested brush-model sources remain unavailable.
Other MDL source families remain unsupported.
Direct and bounced light share **Lighting work limit (millions)**.
Exceeding it stops the build and preserves the previous BSP.
Unsupported material effects report diagnostics rather than fabricated reflectance.

### Bounce switchable lights onto models

1. Open **Build → Build settings…**.
2. Set **Build lighting** to **Direct LDR** or **Direct LDR + HDR**.
3. Set **Indirect light** to one to four bounces.
4. Enable **Bounce switchable lights onto models**. Click **Compile**.
5. Use **Run Map** to see the light change on models.

CS:S approximates each lit surface triangle with a light at its center.
The game checks world geometry for shadows and can blend surplus lights into
ambient light. Baked probes, prop vertex colors and the editor preview stay static.

Use opaque reflectors with measured or authored reflectivity. The build stops
if no switchable light reflects from the map, a reflector is unsupported or
the combined light count exceeds 8,192 in either channel.

### Normal-map lighting

Supported normal maps alter baked lighting. Material albedo and declared reflectivity also affect transport.
Normal-map lighting uses four maps per baked face. Sun and sky visibility is shared across them at each surface sample.
The compiler evaluates a checked material subset; it does not simulate every native shader.
Missing required texture metrics and malformed material declarations fail the build.

### HDR channels

**Direct LDR + HDR** writes separate LDR and HDR lighting data.
The game must enable full HDR to display the HDR channel.
See [exposure controllers](hdr-exposure.md), [sky assets](sky.md) and [reflections](reflections.md).

### Brush texture shadows

Enable **Brush texture shadows** for supported alpha-tested or translucent
`LightmappedGeneric` materials on world/detail brushes and terrain, plus eligible
stationary brush models. Base-texture alpha affects direct and indirect lighting,
sky, ambient probes, detail/prop vertex receivers and material-emission transport.
Coverage adds across casters up to full blocking. Enable **Colored texture shadows**
to use base RGB for per-channel coverage through fractional textures; white,
clear, opaque and binary-cutout behavior stays unchanged.
Open **Build → Inspect compiled map → Baked surfaces…**, then **Prepare** and **Show** to inspect
the compiled receiver lighting and supported texture opacity.
See [brush texture shadows](brush-texture-shadows.md) for setup and limits.
See [prop mesh shadows](prop-shadows.md) for static models.

### Model ambient lighting

Ambient probes support model illumination.

A point below terrain can be used when its upward ray meets a fully blocking
world-brush entry before the terrain. This uses the selected texture shadow
settings. Sky and brush models do not certify cover; enabled texture shadows
reject partial coverage. Terrain remains a sheet; it does not seal a map.

Placement first checks the existing centre and coarse grid. If none is accepted,
it checks two bounded shells near cell boundaries and keeps the first accepted
point. The shells add up to 448 attempts, for a maximum of 513 total. This runs
in all lit sampling modes, without **Refine ambient probes**. The extra search does not change a nonempty initial pool. Every extra
point uses the same cell, brush, prop and terrain checks.

1. Open **Build settings…** and choose **Direct LDR** or **Direct LDR + HDR**.
2. Set **Sampling quality** to **Balanced (128 directions)** or **Detailed (512 directions)**.
3. Enable **Refine ambient probes**, then compile.

Refinement evaluates up to twice as many candidate positions while keeping the
retained sample count and spacing. Balanced retains up to four probes per open
world leaf; Detailed retains up to eight. It can increase build work and does
not guarantee an improvement.

If no candidate is accepted, diagnostics identify the channel, leaf and cluster.
They count first rejections by cell bounds, world brushes, prop bounds and terrain
above. Up to eight leaf locations are shown per channel; the summary reports any
omitted locations. **Show in viewport** goes to the cell's reference point,
not to a valid probe. The warning does not prove that every possible native grid
position is blocked.

Per-vertex static-prop lighting is a separate option; see [static props](static-props.md).

## Physics

Choose **CS:S engine physics** to generate supported world, terrain and brush-model collision.
**No physics bodies** omits those bodies explicitly.
See [physics](physics.md) for mass controls and [water](water.md) for fluid behavior.

## Brush entities and pivots

Supported brush entities retain runtime geometry and lightmaps.
Use an `origin` material brush to author a local pivot where supported.
The compiler consumes that helper instead of displaying or colliding with it.

1. Give each parent a unique name. Set the child's `parentname` to that name.
2. Set the door's **Spawn Position** or the platform's start settings.
3. Run [Check map](map-tools.md#spawn-clearance). Check the chain at round start in CS:S.
4. Use [connections](entities.md#connections) to start or stop motion.

The compiler moves children with their parents from the authored pose to the
initial pose. It uses that pose for lighting, reflection selection and compiled
surface display. The brush and pivot stay local to the model during play.

Use up to 16 parent links. Supported parents include doors, rotators, buttons,
platforms, triggers, `info_target` and rigid props. Use a fixed parent origin.
Bone attachments, parented physics bodies and path-driven motion are outside
this calculation. A bake does not follow later movement.

## Terrain (displacements)

Supported powers 2–4 compile with baked lighting, native neighbors, LOD snapping and optional physics.
Full and exact half-edge links can connect mixed grid sizes.
Terrain sheets do not seal the map. Holes and runtime brush-model terrain remain unsupported.
Supported texture opacity uses **Brush texture shadows**; painted terrain blend
values do not control opacity or remove collision geometry.
See [terrain](terrain.md).

## Water

Horizontal structural-world water supports depth metadata, inward surfaces and optional fluid physics.
Set [current and pressure damping](water.md#set-current-and-damping) for the map or for one pool.

## Static props

Supported `prop_static` models produce static-prop records, leaf references, collision choices and ambient lighting.
Optional vertex lighting and asset packing have stricter material and model requirements.
See [static props](static-props.md).

## Cubemaps

`env_cubemap` helpers define reflection samples; records alone are not captured reflections.
Enable **Generate reflections** for packed LDR or LDR+HDR textures.
See [reflections](reflections.md) and [manual face binding](cubemap-faces.md).

## Overlays

Supported overlays bind to compiled world/detail and terrain surfaces.
The viewport shows authoring outlines; the game shows the material projection.
See [overlays](overlays.md).

## Referenced assemblies

For [assemblies](instances.md), keep each child VMF under the saved parent.
Load the game FGD before you build. After a definition change, load the
contents again and rebuild.
See [instances](instances.md) for supported entities and limitations.

## Compile regions

Use **Compile region…** to save named boxes. Use **Build a set** to
compile up to eight together. Keep required surfaces and bindings inside.
See [compile regions](compile-regions.md).

## Coordinate limits

Keep compiled positions within **±16,384 units**.
The editor can retain larger coordinates, but that does not make them compilable.
Geometry, split, lightmap, visibility and lighting work budgets also apply.
Over-budget builds fail and preserve previous output.
If the compiler cannot reconstruct a crossed brush split, the build stops with an error.

## BSP limits

The compiler checks these CS:S limits across the world and all brush models.

| BSP records | Maximum |
| --- | ---: |
| Models, including the world | 1,024 |
| Brushes | 32,768 |
| Brush sides, including bevels | 655,360 |
| Planes, nodes, leaves and leaf brush references | 65,536 each |
| Texture records | 2,048 |
| Texture mappings | 32,768 |
| Areas | 256 |
| Directed area portals | 1,024 |

One brush can cross many leaves. To reduce leaf brush references,
reduce splits through brushwork. Reflection materials also use texture records.

## Leaks and pointfiles

A leak connects the playable interior to outside space.
Close gaps between world brushes, even if a player cannot pass through.
Leak checks and visibility keep narrow portal fragments with an area
greater than 0.0001 square units after BSP clipping.
Terrain, detail brushes and brush entities do not seal a map. Put a world brush
behind them; a `tools/toolsnodraw` floor under terrain is enough.

1. Open **Build results…**. The error gives the narrowest opening on the way out. This is usually the gap.
   If every opening is beyond the [coordinate limits](#coordinate-limits), it gives the entity where the path starts.
2. Click **Show in viewport**. The view turns to that opening and shows the leak path. If the space around it is too tight, or fog ends the view before it, the message says that a surface or fog may hide it.
3. If the opening belongs there, follow the path outward to the gap.
4. Close the gap and compile again. Hide the line with **Leak path** in the **View** menu.

For an external pointfile, open **Pointfile…**, click **Load**, then **Show whole path**.
Use **Previous**, **Next** and **Go to point** to inspect points. **Unload path** removes the guide.

## Inspect baked output

Open **Build results…** after a lit build:

- [**Baked lightmaps…**](baked-lightmaps.md) shows face samples and source contributors.
- [**Baked prop vertices…**](baked-prop-vertices.md) shows vertex colors and identifies each packed prop lightmap by size, mip count, path and hash.
- [**Compiled lights…**](compiled-lights.md) shows emitted light records.
- [**Compiled details…**](compiled-details.md) shows final detail placements.

Changed source or settings can make inspection stale. Build again before treating it as current.

## Standalone compiler

```sh
cargo run -j8 -p compiler --bin hammerr-compile -- \
  map.vmf --game /path/to/cstrike/gameinfo.txt
```

Use `--radar-overview auto` to pack an overview, or pass a whole-number Z
instead. Use `--help` for all settings. CLI, editor and MCP builds use the
same compiler.

For a [portable VMF](portable-maps.md), the compiler mounts the embedded
files first. It checks the listed base files against the CS:S archives.
The CLI stops if a loose file overrides a base file. It checks the file list
for brush and entity materials, sky faces, detail files, models, sprites,
physics break models and direct sound files. Use `--fgd` for fields defined
by your game. Each model needs matching VVD and DX90 VTX files.
Physics files must also match the model build.

After an external edit, open and save the VMF in HammeRR before you compile.
Save also resolves named sounds, particles and their dependencies.
The CLI does not rebuild these catalogs.
Use `-o` to rename the BSP and its map scripts together. A script conflict
stops the build.

<!-- page-nav -->

---

[← Instance references](instance-authoring.md) · [Manual](README.md) · [Material emission →](material-emission.md)
