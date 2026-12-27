[← Manual](README.md)

# Cubemap faces

Inspect reflection assignments for root-authored faces and author manual bindings to root `env_cubemap` samples. Automatic choices include samples from visible instances.

1. Place an `env_cubemap` sample. Save the map first if it contains visible instance references.
2. Open **Cubemap faces…**.
3. Select a root sample and inspect its face assignments. **Root faces · assembled sample choices** identifies the report's scope.
4. Use **Select in map** to inspect the faces.
5. Select eligible destination faces in the map.
6. Click **Add selected faces**, then **Apply**.

**Remove selected faces** removes only those manual entries.
**Remove all** returns the sample to automatic assignment.
**Cancel** discards the owned draft. Use **Refresh** after source changes.
An automatic choice from a child shows its helper and complete instance path.
Removing a root binding may select a child sample.
Carve and Clip carry manual bindings to all retained fragments of a bound face.
Removing every bound face rejects; rebind the helper first.

## Limits

- Manual bindings target visible world, detail and terrain faces.
  In a [compile region](compile-regions.md#include-terrain-and-liquids),
  all parts of a cut terrain or liquid face use one sample. Automatic
  assignment uses the original face center. A submerged cut keeps the
  binding on the original liquid surface.
- Missing, duplicate or unsupported targets reject before applying changes.
- Deleting a brush leaves its manual bindings marked as missing. New brushes
  cannot inherit those face IDs, even after saving and reopening the map.
- Duplicate, Repeat and clipboard copies require an automatic sample. To keep
  a sample's manual bindings intact, place a new `env_cubemap` separately.
- Bindings do not capture reflection textures. Enable [Generate reflections](reflections.md) for that.
- The report lists root-authored faces; it does not list every face in the assembly. Sample choices and validation use the complete assembled compiler plan.
- Child faces and helpers are read-only from the parent map. Open the child source to edit its own faces, including when it has nested references, then save it.
- Changes to referenced sources or material sources invalidate the draft. With visible instances, this also covers the saved parent. Refreshing an identical assignment does not make an old draft valid; preview it again.
- Unsupported or unavailable instance content rejects inspection and drafts without changing the map.
- Inspection uses the current **Brush texture shadows** build setting, including admitted child brush models with **Shadows** set to **Yes** and supported binary cutout materials. Changing this setting invalidates cached reports and drafts, including when it is changed back; refresh and preview again. This does not bake shadows or capture reflections.

<!-- page-nav -->

---

[← Generated reflections](reflections.md) · [Manual](README.md) · [Baked lightmaps →](baked-lightmaps.md)
