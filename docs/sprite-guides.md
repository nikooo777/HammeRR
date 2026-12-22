[← Manual](README.md)

# Sprite guides

Show a sprite image at its authored size while editing.

1. Use **Place entity** to place `env_sprite`.
2. Click **Browse…** beside **Sprite Name**.
3. Choose a supported Sprite material, then click **Use material**.
4. Under **Advanced properties**, enter a positive **Scale**.
5. Enable **Sprite resources** in **Overlays**.
6. Check the helper status for resource or sizing errors.

## Preview the authored appearance

1. Select a sprite. Set **Render Mode** explicitly.
2. Turn on **Overlays → Sprite appearance**.
3. For **Color**, **Texture** or **Solid**, set **FX Color (R G B)**
   and **FX Amount (0 - 255)**. **Additive** uses the material color
   and texture alpha.
4. Choose **Render FX**. [Sample a time or fade](models.md#sample-render-fx).
   A zero blend hides the sprite. A positive blend keeps its brightness.
   **Distort** and **Hologram** use **FX jitter**. Move the camera to
   check Hologram visibility. Model warps do not change sprites.
5. In HDR Perspective view, set **HDR color scale.** to change the
   brightness before scene exposure.

![Static additive sprite guides in front of a brick wall](images/sprite-guides.png)

## Play an animated sprite

1. Select an `env_sprite`. Try `sprites/gunsmoke.spr` in **Additive** mode.
2. Enable **Sprite resources** and **Sprite appearance**.
3. Set **Framerate** from 0 to 60. Use **Start on** if the sprite has a name.
4. Under **Surfaces**, set **Material time** to 0. Click **Play**.
   Click **Pause** to check the frame.
5. Enable **Play Once** to hide the sprite after the last frame.

Without **Play Once**, a loop needs at least three frames. Its period in
frames is the last frame number, counted from zero. At 4 fps, a 13-frame
sprite reaches frame 12 at 3 seconds and frame 1 at 3.375 seconds.

## Preview a glow

1. Set **Sprite Name** to `sprites/glow01.spr` on an `env_sprite`.
2. Choose **Perspective**. Enable **Sprite resources** and **Sprite appearance**.
3. Set **Render Mode** to **Glow** or **World Space Glow**.
4. Set **Size of Glow Proxy Geometry.** to control how much of the
   scene the visibility check covers. Move behind a wall edge.
5. Use **Render FX → Constant glow** to keep the world size and replace
   the distance fade with **FX Amount (0 - 255)**.

The preview uses the visible fraction of a small rectangle near the
sprite. The radius defaults to 2 units and uses whole units from 1 to 64.
**Glow** grows with distance to keep its screen size. **World Space Glow**
keeps its world size. Both fade beyond 1200 units.

## Limits

- Use a centered `Sprite` material with `vp_parallel` orientation and 1–64 LDR frames.
- Modes 5 and 7 use the current whole frame. Both ignore vertex tint and opacity when visible.
- Missing or unsupported resources show a diagnostic and retain the editable helper box.
- The default guide shows the first frame as an unlit RGBA image. If an appearance is unavailable, the Inspector gives the reason and identifies the raw image.
- The preview samples one interval from spawn. It omits server tick history, interpolation, fog and runtime inputs.
- Glow uses settled scene depth. It omits the visibility delay and player zoom.
  Other views show the raw image. The GPU must support compute.
  All glow rectangles together can cover up to 64 Mi pixels per view.
- Each texture axis has a 512-pixel limit. Raw images need a positive **Scale**.
- For `env_sprite` appearance, absent **Framerate** and **Scale** start at zero.
  Multiplayer scale goes from 0.25 to 64 in steps of 0.25.
- Selection and framing use the entity box. Images are not placement or snap targets.

<!-- page-nav -->

---

[← Models](models.md) · [Manual](README.md) · [Particle effects →](particles.md)
