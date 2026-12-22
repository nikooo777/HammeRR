[← Manual](README.md)

# Final compiled details

Show the final models, cards and cross/tri shapes from a successful build.
The layer includes material-scattered details and uses their native BSP placements.
Show [Baked surfaces](baked-surfaces.md) at the same time to include compiled
brushes, terrain and static props. Channel and style controls remain separate.

1. Click **Compile**.
2. Open **Build details… → Compiled details…**. You can also use **Build → Inspect compiled map → Compiled details…**.
3. Click **Prepare details**. Use **Cancel preparation** to stop the reader.
4. Click **Show details**. A missing asset or unsupported material stops the complete layer.
5. Set **Preview lighting → Baked LDR** to show stored static colors. Use **Editor shading** for the normal preview.
6. Use **Refresh inspection**, **Previous records** and **Next records** to inspect placements and stored lighting.
7. Use **Hide details** to keep the preparation, or **Clear details** to release it.

![Final compiled cards and shapes in the editor](images/compiled-details.png)

Full and vertical cards and models face the camera. Plain cards mirror
horizontally on even BSP record numbers, starting at 0. Fast vertical cards
turn about the bottom centre. They have no visible width directly above or below.

**Prepare details** and **Clear details** reset lighting to **Editor shading**.

![Stored base colors on final model, card, cross and tri placements](images/compiled-detail-colors.png)

## Preview baked styles and HDR

1. Open **Build settings…** and choose **Direct LDR** or **Direct LDR + HDR**.
2. Compile, prepare and show the details.
3. Set **Preview lighting → Baked radiance**.
4. Choose **Lighting channel**. In Legacy display, set **Exposure (EV)**.
5. Select **Manual gains**. Select a **Style** and set **Style gain**. Repeat
   for other styles. To use the map's initial light patterns, select
   **Map-start styles** and enter **Time (s)**.
6. For **Map-start styles**, choose **Modulation → Editor linear** or
   **Native detail**.
7. Click **Apply lighting**. A failed update keeps the previous settings.

Enable **Settled dynamic lights** in **Map-start styles** to use up to four
active `light_dynamic` points or spotlights. Fast vertical cards keep their
stored colours.

**Editor linear** adds the direct contributions in compiled entity order.
**Native detail** uses the Source 1,024-entry lookup and the card or model
colour transfer before exposure.

### Set the spotlight fade and light order

For a hard edge, set **Inner (bright) angle** and **Outer (fading) angle**
to the same value. Aim with the angles or the separate **Pitch** control.

CS:S can leave the fade between two cones undefined. Light order can also
change the final colour. Leave both fields empty to stop on an uncertain
result and keep the previous settings.

1. For a spotlight with different inner and outer angles, set **Spot falloff**
   to a positive exponent. Use `1` for a linear fade between the cones or
   `2` for a faster decrease. This applies to all soft spotlights.
2. For three or four lights in **Native detail**, enter **Light order**.
   Number active lights from 1 in compiled entity order. Use each number
   once, for example `3 1 2`. Skip lights with **Do not light models** set.
3. Click **Apply lighting**. The VMF and BSP stay unchanged.

### Styles and exposure

Manual styles without a gain are off. Gains range from 0 to 2. Map-start
styles use the compiled patterns at 10 Hz. Exposure ranges from −8 to +8 EV.
The preview multiplies the linear material colour by stored light, then applies
exposure and Reinhard tone mapping in Legacy display.

For HDR scene display, use **Fog preview… → Scene display → Scene exposure EV**,
then click **Apply scene display**. This exposure controls details with the other
enabled scene contributors after linear fog and translucency. The stored
**Exposure (EV)** remains in use in Legacy, orthographic and diagnostic panes.
In HDR panes, the disabled field is labelled **Legacy EV (inactive)**. The note
shows the active Scene exposure.
Channel and style updates do not change scene exposure.

A new dual build retains separate static colours when LDR and HDR differ.
Choose **Lighting channel** to see each result. In **Manual gains**, static
light stays at full weight and **Style gain** controls styles 1–63. Inspection reports the static
source, raw records and effective colour for each placement. Older builds with
one shared base retain that base for both channels.
**Prepare details** and **Clear details** reset all preview lighting settings.

![Compiled cards, shapes and a model use the selected HDR style contributions](images/compiled-detail-radiance.png)

## Preview fade and sway

1. Prepare and show the details.
2. Enable **Distance fade (3D Textured)** to fade details from 800 to 1,200
   units by default. One `env_detail_controller` can reduce the 400-unit
   fade width and the 1,200-unit cutoff.
3. Enter **Sway time (s)** from 0 to 60 and **Amplitude (units)** from 0 to 32.
   A value of 0 for amplitude restores the rest shape.
4. For swaying crosses and tris, select **Shape direction**.
   - **Fixed** uses one **Angle (°)** from 0 to 180. Use 0 for +X or 90 for +Y.
   - **Per shape** uses a **Seed** from 0 to 4294967295. Use the same seed
     to repeat the directions for this build.
5. Click **Apply appearance**.

Sway moves the top edges of cards with stored sway. The seed affects only
the preview. CS:S chooses new directions when it loads the map.

For a fade that starts at zero, scalar cards, crosses and tris
stay fully opaque until the cutoff. Models and fast vertical cards still fade.

## Preview shape avoidance

1. Enable **Shape avoidance**.
2. Enter the start and end coordinates in **Player path (X Y)**. Use equal
   coordinates for a stationary player.
3. Enter **Draw updates** from 1 to 64 and set **Radius**, **Force**, and
   **Recovery / update**. Use at least two updates for a path that moves.
4. Click **Apply appearance**. Clear **Shape avoidance** and apply again to
   remove the player effect.

The preview starts at rest and moves the upper edges of crosses and tris.
Draw updates are evenly spaced along the path. They do not measure game time.

## Limits

- Compile again after map, build-setting or tracked asset changes. Then prepare the new output.
- Details do not affect authored selection, picking or Undo. Native ordinals belong to one build.
- Editing tools, geometry drafts and Faces mode hide the layer. Working boxes, camera-following and draw distance filter whole native props by their bounds. Camera-facing cards and models use a rotation envelope. Authored hide/show stays separate.
- An authored query filter suppresses the layer because native props have no authored object identity. Clear the filter to restore a requested layer.
- Only the current session's retained BSP is eligible. Arbitrary BSP import is unavailable.
- Models use skin 0 and body 0. Materials require supported static `UnlitGeneric` textures.
- **Native detail** needs a translucent static `UnlitGeneric` card atlas
  with vertex colour and vertex alpha. Models need plain opaque, alpha-tested
  or translucent `UnlitGeneric` materials. Click **Show details** first to
  resolve model materials. Exposure and tone mapping use the editor settings.
- **Baked LDR** uses the LDR static colour, including stored style 0 at full weight. A record with runtime light styles stops the complete mode; the previous mode stays active.
- **Baked LDR** clamps colours to an 8-bit display range. **Baked radiance** needs a lit build; HDR needs a dual-channel build. Missing selected style tables and invalid records reject.
- HDR scene display does not turn **Baked LDR** or **Editor shading** into an
  HDR lighting source. **Baked radiance** uses the explicitly selected channel.
  Unavailable or excessive HDR radiance reports an error; it does not replace
  the requested content with LDR. A Legacy pane can retain its valid display.
- Settled lights must be unnamed and unparented, with style 0 and no target.
  Use a 1/32-unit origin grid for spotlights. The inner angle must be from
  0° to the outer angle. The outer angle must be at most 180° and stay
  positive at network precision. Conflicting pitch settings stop the preview.
  Live light changes, player motion and automatic game exposure are unavailable.
- **Shape avoidance** uses one synthetic player and requires x86-64 for
  force at or above 0.1. Radius is 1–1,024 units. Force and recovery are 0–32.
- A changed model still in use requires **Reload models**, another build and preparation.
- The layer accepts at most 16,384 records, 64 model assets and 128 materials. Exceeded asset or geometry budgets fail explicitly.

Use `inspect_compiled_details` and `set_compiled_details` through MCP.

<!-- page-nav -->

---

[← Model detail props](model-detail-props.md) · [Manual](README.md) · [Build recipes →](build-recipes.md)
