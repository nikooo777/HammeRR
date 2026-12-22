[← Manual](README.md)

# Particle effects

Assign a named particle system to an entity and preview supported effects.

1. Select one or more `info_particle_system` entities.
2. Click **Browse…** beside **Particle System Name**, or open **Entity → Assets → Choose particles…**.
3. Search by effect, particle file or material, or choose a group on the left.
4. Click an effect to see its files, limits and child effects.
5. Click **Use effect** to assign it to every selected entity in one Undo
   step, or **Cancel** to discard the choice.

To place an effect in one step, drag it into the view from the [asset panel](asset-panel.md).

**VALUES IN THE MAP NOW** lists the effect of each selected entity.

Use **Reload particles** after changing assets. Reopen the browser afterward.

## Use a map particle manifest

1. Save the map. In a mounted content root, put `<map name>_particles.txt`
   in `maps/`, using the map name without `.vmf`.
2. List the `particles/*.pcf` files in the manifest. Put the PCFs directly in
   the mounted `particles/` folder.
3. Click **Reload particles** and reopen the browser. A map definition takes
   precedence over a global definition with the same name.
4. Use **Check map… → Run checks**. Fix missing systems, materials or textures.

To use a manifest from a BSP, [attach the BSP](portable-maps.md).
The root `particles.txt` in the package takes priority over the map file.
Sharing, Save As and Compile keep the manifest with the map.

## Preview in the viewport

1. Choose **Perspective** and **Textured**.
2. Open **Overlays**. Under **Particles**, choose **Selected** or **All**.
3. Move the **Particle time** slider or enter a value from 0 to 20 seconds.
4. Choose **Off** to hide the preview.

Change the time to step through the effect. This does not change **Start Active** or the map.
Set **Pitch Yaw Roll (Y Z X)** in **Inspector** to aim fire that has a local
launch direction. Gravity stays aligned with the map.

Set **Parent** to a unique fixed `info_target` to preview an attached source
at its authored world pose.

In [HDR scene display](fog.md#use-hdr-scene-display), particles share the
scene's exposure setting.

![A ripple ring and a patch of froth in a lit basin](images/particle-preview.jpg)

### Preview refractive water rings

1. Assign `water_trail_medium`, `water_splash_01_surface1`,
   `water_splash_01_surface2` or `water_splash_02_surface2`.
2. Use **Particle time** to see the rings distort the scene.

`water_trail_medium` draws its additive child after the refractive rings.
`water_splash_01_surface2` emits for the first half-second.
`water_splash_01_surface1` emits two rings together at the start.
Rings, fire and embers can share a Legacy or HDR view.

Assign `water_splash_02_continuous` to preview rings, vertical spray, droplets
and froth together. Assign `water_splash_leakypipe_vertical` for vertical
spray and its droplet child.

### Set a bubble waterline

1. Assign `water_bubble_ambient_1` to an `info_particle_system`.
2. Place an `info_target` on the waterline. Set **Name** and enable **Transmit to client**.
3. Set **Control Point 1** on the particle source to that name.
4. Move **Particle time**. Raise, lower or tilt the target to move the plane
   that constrains the bubbles.

## Add a second ember point

1. Assign `env_embers_tiny`, `env_embers_small`, `env_embers_medium` or
   `env_embers_large` to an `info_particle_system`.
2. Place an `info_target`. Set **Name** and enable **Transmit to client**.
3. Set the particle source's **Control Point 1** to that name.
4. Use **Particle time** to see embers spawn around the source and target.

The target can have fixed `info_target` parents. The preview uses its authored
pose. In CS:S, the target's transmission also depends on player visibility.

### Spread embers along several paths

1. Assign `env_embers_small_spread` or `env_embers_medium_spread`.
2. Place named `info_target` points with **Transmit to client** enabled.
3. Set **Control Point 1** through **Control Point 7** in order. For each
   point's **Parent** index, enter `0` for the source or the number of
   another assigned control point. For example, set **Control Point 2's Parent**
   to `1` to send embers from Point 1 toward Point 2.
4. Move **Particle time** to see the paths grow and emit.

## Attach an effect to a fixed model

1. Place a `prop_dynamic` or `prop_dynamic_override`. Choose a rigid model
   with a fixed pose, then set **Name**.
2. Select the particle source or its `info_target`. Set **Parent** to the
   model's name. To use a model attachment, enter `name,attachment`.
3. Turn on the preview and set **Particle time**. Adding a fixed parent
   preserves the source's authored world pose.

### Follow a rigid animation

1. Place a `prop_dynamic` or `prop_dynamic_override`. Set **Name**, **Model** and
   **Default Animation**. For example, use `models/props_doors/doorklab01.mdl`
   with `open`.
2. [Place and parent](models.md#place-or-parent-a-child) the source or named point.
   For the door, choose `corkboard_attachment`.
3. Turn on **Models** and **Particles**. Move **Particle time** to see
   the model and particle source move together.

For a loop, use `models/props_combine/combinethumper002.mdl` with `idle` and
the `hammer` attachment. The loop repeats every 2.83 seconds.

For a rotating nozzle, use `models/props_lab/airlockscanner.mdl` with
`spray` and the `spray_attachment_M` attachment.

For an arm that moves a package, use
`models/props_combine/combine_dispenser.mdl` with `dispense_package`
and the `Package_attachment` attachment.

Object picking follows the displayed model. Placement, snapping and selection
bounds use the authored pose.

## Follow a rotating brush

1. Tie a `tools/toolsnodraw` brush to `func_rotating`. Set **Name** and
   **Origin (X Y Z)**, or include one `tools/toolsorigin` brush for the pivot.
2. Enable **Start ON** and **Not Solid**. Use **Solid Type** → **VPhysics**,
   zero initial angles and **Max Rotation Speed** up to 360°/s. Turn off
   **Tool textures**.
3. Set **Parent** on the source or a named control-point target. Move
   **Particle time** to see new particles follow the rotation.

To preview spin-up, enable **Acc/Dcc** and set **Friction (0 - 100%)**.
The startup follows the map-time delay and speed steps. Source uses full
friction when the value is zero.

## Follow a straight track

1. Place 2–64 `path_track` points on a straight line. Give each a **Name**
   and set **Next Stop Target** in travel order. Leave it blank on the last point.
2. Tie a nodraw brush to `func_tracktrain`. Set **Name**, **First Stop Target**
   and a positive **Initial Speed (units / second)**. Put the pivot at the
   first point plus **Height above track**.
3. Enable **No User Control**, **Passable** and **Fixed Orientation**. Set
   **Change Velocity** to **Instantaneously** and **Manual Train Speed** to
   **Off**.
4. Set the source or point's **Parent** to the train. Turn off **Tool textures**
   and move **Particle time**. The train stops at the last point.

## Follow a corner train

1. Make an open `path_corner` chain without waits. Center a nodraw
   `func_train` on its first corner. Set its **Name** and **Origin (X Y Z)**.
   Set `spawnflags` to `8` for a passable train.
2. In **Edit linked path… → Set up train**, set **Speed**, enable **Start moving**,
   then click **Preview** and **Apply**. Keep the startup helper visible in
   the working view.
3. Set the particle source or point's **Parent** to the train. Turn off
   **Tool textures** and move **Particle time**.

The train holds for 0.2 seconds, follows each leg at the set speed and stops
at the last corner. Additional I/O on the train or corners is unavailable.

## Use compiled light for particle tint

1. Build with **Direct LDR** or **Direct LDR + HDR**.
2. Open **Build → Inspect compiled map → Baked surfaces…**. Enable
   **Particle lighting**. Select **Particles only** to keep the authored
   surfaces visible. Select **Fixed strength** or **Light patterns of the map**.
   Click **Prepare**, then **Show**.
3. Choose **LDR** or **HDR**. In **Fixed strength**, set the strength of any
   listed non-Normal style. Click **Apply lighting**.
4. Turn on **Particles** and move **Particle time**. Effects such as
   `water_splash_01_surface4` take their tint from the compiled scene.

The tint uses indexed probes, point lights, spotlights, native surface emitters
and direct sun. In **Fixed strength**, Normal keeps gain 1 and the others stay
fixed as you seek.

Standalone splashwake and water droplet effects can use compiled tint with
the supported moving attachments. Tint refreshes at the first emission and
after the source moves 32 units. Each particle keeps its birth tint.
See [Baked surfaces](baked-surfaces.md#tint-particles).

**Light patterns of the map** also works at a fixed splashwake or droplet source.
The preview reads the initial patterns at 10 Hz and honors lights that
start off. A fixed source samples once. A `water_splash_02_continuous`
branch can use its parent's sampled tint at birth. Keep the source fixed
or attach it to a supported straight tracktrain.
Enable **Dynamic lights at rest** to include compatible fixed
`light_dynamic` entities. Gameplay light changes and transient lights are
unavailable.

## Limits

- Up to 64 compatible whole entities per captured choice. Apply rechecks the current manifest and PCF definition before writing any entity.
- Preview up to 16 visible sources. Other supported water effects include `water_trail_medium_b`, `water_splash_01_surface4`, `water_splash_02_surface4`, `water_splash_02_froth` and `water_splash_leakypipe_silo_froth2`.
- `fire_medium_burst` and `fire_small_02` use animated, camera-facing sprites. `fire_small_02` includes its `fire_small_flameouts` child. Fire fades near opaque surfaces and is hidden behind them. These effects require GPU support for reading scene depth.
- `blood_impact_synth_01_dust`, `smoke_small_01b` and `smoke_medium_01` use
  the original smoke atlas. They fade near the camera and opaque surfaces.
  Medium smoke uses box emission, XYZ gravity and two ordered twist axes.
- `smoke_medium_02c` uses two looping sheet tracks. The first supplies the
  alpha mask and the second supplies the zoomed smoke color.
- `blood_impact_green_01_droplets` and `blood_impact_green_02_droplets` use
  animated and static sprites in one effect. `blood_impact_yellow_01` uses
  each sequence's length for its frame timing and lifetime. For these
  effects, set **Pitch Yaw Roll (Y Z X)** to `0 0 0` and keep the source fixed.
- `burning_gib_01b` previews its pull toward the emitter and its position oscillation.
- Dry axial and radial fog tint translucent water particles and dim additive water particles. SpriteCards keep their color. Use the default far plane or set `farz` above 7 units. Underwater fog is unavailable.
- Visible 2D and 3D skies use far depth for soft fading. Solid surfaces still occlude particles.
- Fixed parents need unique names. Preview supports up to 16 parents in a chain. A model parent must be visible and unscaled.
- Rotators and trains use a direct nodraw parent. Trains use fixed speed.
  Collision, server tick timing and runtime I/O are unavailable.
- Model animation needs a direct named attachment and one supported
  [model sequence](models.md#play-a-model-animation). Parent bones can
  rotate. A single pose stays fixed. A nonlooping clip stops at its end.
  Parent loops need matching endpoints and a single timed clip.
  Keep **Particle time** within that clip.
- The timeline plays from the start at each selected time. It applies the effect's draw distance. Runtime events and visibility do not pause it. Tinted particles use Source's standalone lighting state by default.
- Preview supports compatible custom PCFs with authored sprite rates, fixed
  sequences, spread ember settings and child start delays. Up to five
  collections can span three levels. Repeated children count separately.
  Other force operators, sheet layouts and live lighting are unavailable.
- Supported PCFs use DMX binary 2, format pcf 1.
- Unlisted files, include/base directives and external element references are unavailable.
- Missing, corrupt or over-budget active data fails explicitly. Ambiguous system names cannot be chosen.
- Limits include 128 global files, 64 map files, 16 MiB per PCF, 64 MiB total and 16,384 systems.

<!-- page-nav -->

---

[← Sprite guides](sprite-guides.md) · [Manual](README.md) · [Material source →](material-source.md)
