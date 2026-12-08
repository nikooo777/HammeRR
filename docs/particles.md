[← Manual](README.md)

# Particle effects

Assign a named particle system to an entity and preview supported effects.

1. Select one or more `info_particle_system` entities.
2. Click **Browse…** beside **Particle System Name**, or open **Entity → Choose particles…**.
3. Search by system, particle file or material.
4. Select a result to inspect its definition and child systems.
5. Click **Apply** to assign the effect to every captured entity in one Undo
   step, or **Cancel** to discard the choice.

The browser lists each captured source value. Mixed values do not select an
asset automatically.

Use **Reload particles** after changing assets. Reopen the browser afterward.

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

1. Assign `water_trail_medium`, `water_splash_01_surface2` or `water_splash_02_surface2`.
2. Set **Display mode** to **Legacy** in **View → Fog preview… → Scene display**.
3. Click **Apply scene display**. Use **Particle time** to see the rings distort the scene.

`water_trail_medium` draws its additive child after the refractive rings.
`water_splash_01_surface2` emits for the first half-second.

## Add a second ember point

1. Assign `env_embers_tiny`, `env_embers_small`, `env_embers_medium` or
   `env_embers_large` to an `info_particle_system`.
2. Place an `info_target`. Set **Name** and enable **Transmit to client**.
3. Set the particle source's **Control Point 1** to that name.
4. Use **Particle time** to see embers spawn around the source and target.

The target can have fixed `info_target` parents. The preview uses its authored
pose. In CS:S, the target's transmission also depends on player visibility.

## Limits

- Up to 64 compatible whole entities per captured choice. Apply rechecks the current manifest and PCF definition before writing any entity.
- Preview up to 16 visible sources. Other supported water effects include `water_trail_medium_b`, `water_splash_01_surface4`, `water_splash_02_surface4` and `water_splash_02_froth`.
- Refractive rings require Legacy display. Fire and embers can share the same view.
- `fire_medium_burst` and `fire_small_02` use animated, camera-facing sprites. `fire_small_02` includes its `fire_small_flameouts` child. Fire fades near opaque surfaces and is hidden behind them. These effects require GPU support for reading scene depth.
- `burning_gib_01b` previews its pull toward the emitter and its position oscillation.
- Dry axial and radial fog tint translucent water particles and dim additive water particles. SpriteCards keep their color. Use a default far plane or set `farz` to at least 192 units. Underwater fog is unavailable.
- Fixed parents need unique visible `info_target` names. Preview supports up to 16 parents in a chain. Moving parents and model attachments are unavailable.
- The timeline plays from the start at each selected time. It applies the effect's draw distance. Runtime events and visibility do not pause it. Tinted particles use Source's standalone lighting state.
- Other child graphs, force operators, sprite sheet layouts, in-game lighting and further control points are unavailable.
- Discovery uses the active `particles/particles_manifest.txt` and mounted content order.
- Supported PCFs use DMX binary 2, format pcf 1.
- Map-specific manifests, unlisted files, include/base directives and external references are unsupported.
- Missing, corrupt or over-budget active data fails explicitly. Ambiguous system names cannot be chosen.
- Limits: 128 manifest files, 16 MiB per PCF, 64 MiB total and 16,384 systems.

<!-- page-nav -->

---

[← Sprite guides](sprite-guides.md) · [Manual](README.md) · [Material source →](material-source.md)
