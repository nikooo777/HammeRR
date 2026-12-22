[← Manual](README.md)

# Material detail scattering

Generate noncolliding detail models and sprites from exposed ground materials.

1. Put a detail dictionary in mounted game content.
2. Add `%detailtype` to the ground VMT, naming one dictionary type.
3. Open **World settings…**.
4. Set **Detail.vbsp file**, then click **Apply properties**.
5. Apply the material to exposed world/detail faces or terrain.
6. Compile with **Build lighting → Direct LDR** or **Direct LDR + HDR**.
7. Inspect **Detail props**, **Model assets**, **Sprite entries** and diagnostics.
8. Use [Final compiled details](compiled-details.md) to inspect placement, or play the built map to inspect native appearance.

The absent dictionary path uses `detail.vbsp`.
A declared type must exist exactly once in that dictionary.

## Edit a mounted dictionary

1. Set **Detail.vbsp file** in **World settings…**. Click **Apply properties**.
2. Open **World settings… → Edit applied detail dictionary…**.
3. Edit the text and click **Save dictionary**. Compile again to use the changes.

Save replaces the mounted file. Other maps can use the same file. Map Undo
cannot restore it. VPK and packaged dictionaries open read-only.

## Dictionary structure

A named type contains `density` and groups. Groups contain `alpha` and weighted entries.
Model entries specify `model`; sprite entries use the [detail atlas fields](detail-sprites.md).
Model details require static-prop models with supported `UnlitGeneric` materials.
For a fixed plain card, `spritesize` anchors can extend outside 0–1. For
example, `0.5 -0.5 20 40` places the lower edge 20 units above the origin.

## Terrain blends

Paint the terrain blend with the **Paint** brush of [Sculpt and paint terrain](terrain.md#sculpt-and-paint).
The material's detail dictionary groups determine how that alpha affects generated choices.
Geometry, source materials and authored blend rows remain unchanged by compilation.
For a [compile-region cut](compile-regions.md#include-terrain-and-liquids),
the compiler calculates the candidate count from the retained base area of
each source side. It then distributes the candidates across the pieces.
Slope, paint and model choices still determine which candidates appear.

## Generated lighting tint

1. Open **World settings…**.
2. Set **Generated detail lighting tint · linear RGB** to three integer channels from 0 to 255, for example `255 128 64`.
3. Click **Apply properties**, then compile again.

If the field is absent, enter `_generated_detail_lighting_tint` in **Custom property key**,
enter the triple in **Value**, then click **Stage value** before applying.

White (`255 255 255`) preserves baked lighting. A value of 128 approximately
halves a linear channel. The world tint multiplies the closest
`_detail_lighting_tint` in the dictionary. Set it on the root, type, alpha group
or entry. White clears the inherited dictionary tint at that level. Explicit
detail entities keep their own tint. Use **Remove override** and **Apply properties**
to restore the default world tint.

## Capture details in reflections

1. Configure [Generated reflections](reflections.md) and place the required cubemap samples.
2. In **Build settings…**, choose **Direct LDR** or **Direct LDR + HDR** and enable **Generate reflections**.
3. Compile to include supported final detail models, cards and shapes in the captures.

Capture uses mounted original assets. Detail model materials must be supported
static `UnlitGeneric` with an explicit static base texture; animated inputs,
proxies, ambiguous material/Patch declarations and other runtime effects reject.
Missing or unsupported inputs stop the build before lighting or capture, and
changed consumed assets stop publication.

## Limits

- Generation runs during compilation. [Compiled details](compiled-details.md)
  shows final placements, map-start styles, settled lighting, distance fade
  and sway for cards, crosses and tris.
- Hidden geometry is excluded. Placement and output use bounded deterministic sampling.
- Missing types, malformed dictionaries, unsupported assets or exceeded budgets fail explicitly.
- The dictionary editor accepts up to 2 MiB of UTF-8. Save checks the file's
  structure and source. Compile checks the used types and referenced assets.
- Changes to consumed dictionaries, models, materials or sprite atlases require a new build.
- A mounted HL2 material can name a detail type absent from the CS:S dictionary; inspect and correct that mismatch.
- Dual-channel builds keep separate static LDR and HDR lighting.
- Native detail lighting uses a quantized gamma lookup, and sprites use 8-bit vertex colours. Separate HDR storage does not imply floating-point rendering precision or editor/game colour parity.
- Reflection generation checks **Detail material file** when cards or shapes use it. The default is `detail/detailsprites`. Use one static [2D atlas](detail-sprites.md) up to 4096 pixels per side with [native mip levels](textures.md#native-texture-files). Procedural textures, render targets and animations are unavailable.
- Decoration has no collision and does not replace structural geometry.

<!-- page-nav -->

---

[← Detail sprites](detail-sprites.md) · [Manual](README.md) · [Occluders →](occluders.md)
