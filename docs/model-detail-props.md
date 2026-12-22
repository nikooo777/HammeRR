[← Manual](README.md)

# Model detail props

Compile decorative models without collision or runtime entities.

1. Use **Place entity** to place `prop_detail` (**Detail Prop**).
2. Choose a compatible static model through **World model → Browse…**.
3. Keep **Skin** at 0 and the default bodygroups.
4. Set **Position** and, if required, `angles` under **Advanced properties**.
5. Choose **Build lighting → Direct LDR** in **Build settings…**.
6. Compile and inspect **Detail props**, **Model assets** and **Diagnostics**.
7. Play the built map to inspect the decoration.

For example, the installed `models/props/de_inferno/bushgreensmall.mdl` uses the supported decorative model path.
Use **Baked lighting tint · linear RGB** to reduce the baked lighting.

## Face the camera

1. Under **Advanced properties**, set `detailOrientation` to `1` for yaw and
   pitch, or `2` for yaw only. Use `0` for the authored angles.
2. Compile and open [Final compiled details](compiled-details.md).
3. Move the camera to see the model rotate. The bake still uses the authored
   lighting origin.

The same `detailOrientation` values work on model entries in a detail dictionary.

## Choose a lighting origin

Set the supported named lighting-origin reference in **Advanced properties**.
The target must resolve uniquely; missing or ambiguous references fail explicitly.

![A decorative model compiled as a noncolliding detail prop](images/detail-model-native.png)

## Limits

- Static-prop models with supported `UnlitGeneric` materials, skin 0 and default bodygroups only.
- Camera-facing models use unit scale and must fit their full rotation bounds.
- No collision. Detail records are client decoration, not ordinary runtime props.
- Tint attenuates baked lighting; it does not add a new material effect.
- LDR+HDR stores independent static colors in each channel’s style-0 table. Legacy shared-base records remain supported.
- Unsupported assets, transforms or lighting controls stop the build.

<!-- page-nav -->

---

[← Visibility inspection](visibility.md) · [Manual](README.md) · [Final compiled details →](compiled-details.md)
