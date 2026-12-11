[← Manual](README.md)

# Compile regions

Build a sealed part of a map without deleting other source objects.

1. Open **Compile region…**.
2. Enter **Minimum** and **Maximum** coordinates.
3. Or click **Use selection / map bounds**.
4. Enable **Enable region for builds**.
5. Click **Preview region**, then **Frame region**.
6. Inspect the box and inclusion summary.
7. Click **Apply region**.
8. Compile and inspect **Compile scope at build start** in **Build details…**.

**Cancel** discards the preview. Region bounds are separate from the editor's [working region](working-region.md).

## Return to full-map builds

Clear **Enable region for builds**, preview and apply the change.
Use **Preview clear** to remove stored bounds entirely.

## Include terrain and liquids

Keep full terrain parents and structural-world water or slime inside the region.
Up to four world displacements can each cross one lateral boundary.
Place each boundary at the exact grid midpoint for power 3, or the exact
midpoint or quarter line for power 4. Use an axis-aligned rectangular XY
footprint and vertical offsets. An isolated base can slope along the boundary.
Fractional coordinates must pass the native grid check. For a connected strip,
use horizontal bases with integer corners and a complete shared edge across
the same plane. A strip with both powers uses the midpoint. Leave clearance
from other visible terrain bases, including terrain outside the build region.

Each isolated horizontal cut can keep one whole power-3 or power-4 world
neighbor inside the region along its complete far retained edge. For a short
power-4 quarter, use a flat power-4 neighbor. The build divides that neighbor
into four exact patches in its private copy and keeps the whole surface.
Both bases need integer corners and clearance from other terrain. Detail props
scatter on the retained pieces.

Cuts require a map without expanded instances or affected overlay and
manual cubemap side bindings. Other terrain crossings report a build error.

## Include overlays and visibility helpers

Retain complete overlay projections, all required target surfaces and supported visibility helpers.
A marker position alone does not establish that the helper is included safely.

## Limits

- Builds capture the committed region at job start.
- Drafts, source changes and incompatible bindings require another review.
- Region builds retain source data outside the box.
- Missing retained dependencies, unsupported intersections or leaks stop publication.

<!-- page-nav -->

---

[← Build recipes](build-recipes.md) · [Manual](README.md) · [Generated reflections →](reflections.md)
