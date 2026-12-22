[← Manual](README.md)

# Extract an assembly

Export selected brushes and instance references to a child VMF. One reference
replaces them in the parent and preserves their placement and textures. A local
pivot sets the origin for later movement and rotation.

1. Save the parent map and create the destination directory.
2. Select eligible world brushes, complete ordinary `func_detail` owners or existing instance references in **Objects** mode.
3. Open **Entity → Instances → Extract selection to instance…**.
4. Click **Browse…** and name the new map, or enter a path relative to this map.
5. Choose a **Pivot**. **World origin (0, 0, 0)** keeps the original child coordinates. **Selection center** uses the center of the selected objects’ bounds. **Custom** uses the world-space **X**, **Y** and **Z** you enter.
6. Click **Prepare**.
7. Review the pivot coordinates, source IDs, counts and child file details.
8. Click **Extract**.
9. Save the changed parent map.

Use **Instance contents… → Load contents** to inspect the new reference.
**Cancel** releases the owned preparation. Cancel and prepare again to change a
reviewed pivot or destination. Cleanup errors remain visible.

![Transformed child references to one brush assembly](images/instance-assemblies.png)

Select all members of each affected group or visibility layer tree.
Extraction moves these trees and attached object notes into the child.
Map and region notes stay in the parent. A retained or hidden member
prevents extraction.

Moved references keep their root-relative paths, replacements and individual name
settings. The new reference uses **Entity Name Fix Up** **None**, so the current parent
keeps the names its selected references already generate. This scope boundary also
applies when you reuse the parent as a child. To give copies distinct prefixes or
suffixes, set a **Fix Up Name** and choose **Prefix** or **Postfix** on the new
reference. Names beneath a reference set to **None** and names beginning with
`@` keep their existing scope.

## Limits

- The destination must be new, inside the saved root tree, with an explicit `.vmf` suffix.
- Existing files and symlinks reject. Extraction does not create directories or overwrite children.
- **World origin (0, 0, 0)** remains the default. **Custom** requires finite coordinates.
- The pivot and both local and expanded brushes must fit Source compile bounds.
- Geometry, texture axes/scales and metadata must restore exactly after serialization and expansion. Native texture and lightmap projections must be bit-identical; authored decimal shift values can differ through rounding when the compiled mapping stays unchanged. If preparation rejects changed projections or bounds, use another pivot or **World origin (0, 0, 0)**.
- The selection must allow the new reference to preserve compiler object and
  plane order. Interleaved selections may have to be extracted separately.
- Direct selections exclude terrain brushes and runtime entities. Existing
  references can carry content admitted by the shared instance compiler.
- Existing references must resolve. Pose validation needs the materials for brush
  models and the model files for static props that move into the child. Inbound
  bindings to selected faces or reference helpers and unsupported metadata block
  extraction.
- Source, dependency, selection or path changes stale the preparation.
- If the parent path points to a different file or folder, reopen the intended
  parent or use **Save as** before you extract an instance.
- Undo restores parent objects, groups, layers and notes. The child stays on disk.
- To edit the shared file, use [Edit child](instance-contents.md#edit-a-child-in-the-parent).

<!-- page-nav -->

---

[← Map checks, notes and recovery](map-tools.md) · [Manual](README.md) · [Instance contents →](instance-contents.md)
