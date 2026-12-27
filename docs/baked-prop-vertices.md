[← Manual](README.md)

# Baked prop vertices

See which baked colors each static prop has, where it came from and which visibility areas hold it.
Use [Baked surfaces](baked-surfaces.md) to view these colors on final models and frame their mesh bounds.
For exact world positions, point framing and a normal guide, use
[Lighting samples…](baked-surfaces.md#locate-a-baked-prop-sample) after preparing **Static props**.

1. To read colors, enable **Bake static-prop vertex lighting** in **Build settings…**.
   Choose **Direct LDR** or **Direct LDR + HDR**.
2. Compile. Source addresses, framing and leaf bounds also work without baked colors.
3. Open **Build → Inspect compiled map → Baked prop vertices…**.
4. Choose a compiled prop. For colors, choose **LDR** or **HDR** and a part of the model.
5. Read where the prop comes from and its **Vertex colors**.
6. Click **Frame prop** to center its compiled position.
7. To find the prop in the map, click **Select source** or **Select containing reference**.
8. Click **Show visibility areas** to show every compiled leaf that holds the prop.
   Click **Hide visibility areas** to remove the purple guide.

![Complete native prop leaf membership bounds](images/prop-leaf-bounds.png)

Use **Previous** and **Next** under each list to page through long results.
Use **Refresh** after a new build or source change.

**VHV only** means vertex colors alone. **VHV + PPL** marks a single
[baked lightmap](static-props.md#bake-prop-lightmaps). For different images,
**VHV + LDR PPL** and **VHV + HDR PPL** link to the same source prop.
Select either row to see its image size, mip count, file and paired prop number.
Use the lower number to locate prepared samples. The preview shows vertex
colors once per placement. Choose **Run map** to see the lightmaps in CS:S.

Root sources show their authored entity ID. Instance sources show the outer helper,
every nested helper/file occurrence, the original leaf entity ID and the expanded
ID used by that build. Repeated references to the same child remain distinct.
Disabled props retain their source address even when they have no stored colors.
**At build time, placed by** means that the map changed after the build.

**Frame prop** centers a 32-unit point box. It keeps projection,
selection, history and ordinary drafts. It works for disabled or unbaked props
and does not need source metadata. It does not fit model bounds or select an
authored object. Finish active viewport work first. Refresh or compile again
after source changes.

**Select source** selects one root entity. For an instanced prop,
**Select containing reference** selects its outer root helper. Both replace
selection in **Objects** mode and keep the camera, map, Undo history and property
drafts. Finish geometry drafts and viewport work first. Selection does not expand
groups, reveal hidden objects or open child files. Missing source metadata blocks
selection; native framing keeps its separate rules.

**Show visibility areas** uses the compiled prop's native membership table. Purple boxes
show the complete set, regardless of the color channel or page size. The cyan
visibility guide has separate controls. Source changes suppress the prop guide
and show a status message. Refresh or compile again before showing current bounds.
Camera, selection, map, history and ordinary drafts stay unchanged.

## Limits

- Physical paths that cannot be reported show stale provenance and omitted path fields.
- Prop ordinals and hardware sections belong to one build. Source addresses identify captured authored entities; selection uses only a current verified capture.
- Missing or unverified source metadata is reported separately; valid native prop and color rows remain available.
- Captured prop metadata is limited to 8 MiB, including shared occurrence storage once. Source copies are admitted before allocation within 128 KiB per report; each report is limited to 256 KiB.
- Raw vertex pages do not require prepared model geometry or include model positions. **Lighting samples…** resolves each exact hardware occurrence through Baked surfaces.
- Leaf boxes are conservative native bounds. They do not show exact convex cells, prop mesh clipping or runtime visibility.
- A complete guide must fit 512 leaves and 256 KiB of bounds and renderer storage. An invalid or larger request keeps the previous guide. The bounds are never truncated.
- Leaf guides require the original tracked directory metadata. A directory change can suppress a guide even when its BSP is intact.
- Showing bounds requires the exact current build token. Missing source-association metadata does not block valid native bounds. Finish active viewport work first.
- Packed values are not an editor appearance preview or a screen-brightness measurement.
- Missing channels remain unavailable; they do not substitute another channel.
- Intact stale output is marked historical. Missing, replaced or corrupt build output is unavailable.
- Inspection does not alter the map or build settings.

<!-- page-nav -->

---

[← Baked surfaces](baked-surfaces.md) · [Manual](README.md) · [Visibility inspection →](visibility.md)
