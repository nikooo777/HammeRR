[← Manual](README.md)

# Prefab library

Save and reuse brush/entity assemblies as VMF files.

## Save an assembly

1. Select whole objects.
2. Open **Prefabs…**.
3. Click **Save selection as prefab…**.
4. Enter a **Name**.
5. Click **Save prefab**.

## Browse previews

1. Open **Prefabs…**. The pictures on the page are drawn for you.
2. Type in **Search names, categories and tags** to narrow the list.
3. Select a card to see a larger picture and its size.

Use **Previous** and **Next** for other pages. The [asset panel](asset-panel.md) shows the same prefabs under the view, ready to drag into the map.
Choose **Textured** and click **Render pictures** to see materials.
A material that cannot be shown gives an error instead of a picture.

Use **All categories**, **Uncategorized** or **Exact category** to filter the library.
Enter required tags under **Tags · one per line**. Each tag must match.
Search also matches categories and tags.

## Organize an assembly

1. Select a prefab.
2. Click **Category, tags…**.
3. Enter **Category** and **Tags · one per line**. Leave Category blank for Uncategorized.
4. Click **Save category and tags**.

Categories and tags stay with the library VMF. Rename keeps them.
**Cancel** leaves the file unchanged.

## Replace saved content

1. Select the new assembly objects in the map.
2. Open **Prefabs…** and choose the saved entry.
3. Click **Update from selection…**.
4. Review the entry name, then click **Replace prefab**.

Replacement keeps the name, category and tags. Placed copies stay unchanged.
Library edits are separate from map Undo. **Cancel** preserves the saved assembly.
If the source file changes, refresh the library and review it again before editing.

## Place an assembly

1. Select the prefab.
2. Click **Place in map**. The library closes and a preview appears in the map.
3. Click in the viewport to put the prefab there. The panel also has **Move by** and
   **Rotate and scale**.
4. Click **Paste**, or press <kbd>Enter</kbd>.

**Original place** uses the coordinates that the prefab was saved with.
Cancel discards only the pending placement.
If the placement ends, click **Place in map** again. To use the clipboard instead,
choose **Edit → Paste special…**.
Use **Rename…** or **Delete prefab…** to manage the library.

> [!WARNING]
> **Delete prefab…** removes the VMF from the library and is not part of map Undo. Review the selected name before confirming. Placed copies stay in the map.

![The same cottage prefab placed at three scales](images/prefab-assemblies.png)

## Limits

- 128 VMFs, 8 MiB per file and 64 MiB total.
- Plain point origins follow XYZ factors. Authored MDL models require uniform factors and supported native `modelscale` from 1/64 to 64.
- Static/detail model resizing, nonuniform model deformation and non-MDL model scaling are unsupported.
- One category: 48 UTF-8 bytes. Up to eight unique tags: 32 bytes each.
- Bad metadata remains visible and deletable. Filters report incomplete matches when metadata is unavailable.
- Unsupported references follow the [clipboard rules](clipboard.md#references).
- Thumbnails show supported editor geometry, not compiled game lighting.
- A changed file requires a new preview before Apply.

<!-- page-nav -->

---

[← Overlays](overlays.md) · [Manual](README.md) · [Cut, copy and paste →](clipboard.md)
