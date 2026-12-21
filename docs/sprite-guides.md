[← Manual](README.md)

# Sprite guides

Show a sprite image at its authored size while editing.

1. Use **Entity…** to place `env_sprite`.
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
5. In HDR Perspective view, set **HDR color scale.** to change the
   brightness before scene exposure.

![Static additive sprite guides in front of a brick wall](images/sprite-guides.png)

## Limits

- Static centered `Sprite` materials with `vp_parallel` orientation and one LDR texture only.
- Missing or unsupported resources show a diagnostic and retain the editable helper box.
- The default guide is an unlit RGBA image. If an appearance is unavailable, the Inspector gives the reason and identifies the raw image.
- No animation, glow visibility, fog, runtime I/O or game pixel match.
- Textures are limited to 512 pixels per axis. Scale must be positive and finite.
- Selection and framing use the entity box. Images are not placement or snap targets.

<!-- page-nav -->

---

[← Models](models.md) · [Manual](README.md) · [Particle effects →](particles.md)
