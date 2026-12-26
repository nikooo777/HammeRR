[← Manual](README.md)

# Merge brushes

Join adjacent or overlapping brushes into one convex solid.

1. Select the brushes and open **Merge brushes…**. The preview appears at once.
2. Clear the check box of any brush that should stay separate.
3. Click **Merge brushes**.

**Cancel** closes without changing the map. One Undo restores all the brushes.

## Limits

- 2–16 brushes, with at most 64 faces per source and result.
- Sources must share their world or brush-entity owner.
- Match the [pool overrides](water.md#set-current-and-damping) on all sources.
  An inherited value and an explicit value can diverge when world settings change.
- The complete filled volume must be convex. Gaps, cavities and concave unions reject.
  Brushes at odd angles can have gaps that are too small to see.
- If precision prevents a reliable volume check, merge fewer brushes at a time.
- Merge keeps overlays and manual cubemap bindings on the surviving faces.
  Rebind them first if a receiver would disappear or the bindings conflict.
- Terrain is unsupported.
- Outer faces retain their source settings. Coincident planes use the lowest brush ID, then face ID.
- The lowest source brush ID survives. Internal faces disappear.

<!-- page-nav -->

---

[← Terrain](terrain.md) · [Manual](README.md) · [Materials and textures →](textures.md)
