[← Manual](README.md)

# Cut, copy and paste

Copy objects within a map, or from one map to another.

1. Choose **Objects** in the toolbar and select the objects.
2. Press <kbd>Ctrl</kbd>+<kbd>C</kbd> to copy or <kbd>Ctrl</kbd>+<kbd>X</kbd> to cut.
3. Open the other map if required.
4. Press <kbd>Ctrl</kbd>+<kbd>V</kbd>.

The copy lands at the original place. If the original is still there, the copy moves
one grid step aside. It is selected, ready to move. Paste is one Undo step.
Text fields retain their normal text shortcuts.

## Move, turn or scale the copy

1. Open **Edit → Paste special…**. The copy appears as a preview.
2. Click in the viewport to put it there, or enter **Move by**. **Original place**
   moves it back.
3. If needed, open **Rotate and scale**. Leave **Around** at **Center**, or choose
   **Custom point** and enter it.
4. Set **Keep textures attached** as required.
5. Click **Paste**, or press <kbd>Enter</kbd>.

Scale and rotation use world XYZ axes around the source pivot, with positive scale first.
A custom point uses the coordinates of the copied map.
**Move by** is added last, in world units.
Saved face partitions transfer with their materials and texture plans.

![Source module and a rotated, scaled paste](images/clipboard-placement.png)

Left: source. Right: a 35° rotation and 1.25× scale with textures attached.

**Cancel** or <kbd>Escape</kbd> discards the preview; a completed Cut remains a separate Undo step.

## References

Links between the copied objects follow their new unique names. **New names** lists them.
Copied entities that share a name also share the new one, so a pasted group works on its own.
To add a copy to the original group, use **Duplicate** (<kbd>Ctrl</kbd>+<kbd>D</kbd>), which keeps the name.
Links to other objects stay as they are. Paste special lists them. Clear
**Keep links to objects outside the copy** to make sure that a copy has none; the
paste then stops at the first one.
When you cut and paste in the same map, the objects get their old names back, so links to them work again.
An intervening edit, Undo or definition reload invalidates that receipt.

## Between editors

Copy, Cut and Paste use the system clipboard with UTF-8 VMF text, so they work between HammeRR windows.
Hammer/Hammer++ keeps copied map objects in process; ordinary VMF text is not its native object-paste format.
Use a VMF file to hand objects between these editors.

> [!NOTE]
> System clipboard access can be unavailable on a headless display. A failed read preserves the retained session payload. Wayland requires ext-data-control or wlr-data-control; an unavailable backend does not switch to another clipboard.

## Limits

- Text is limited to 8 MiB; native reads time out after 5 seconds.
- Ambiguous, scripted and unsupported numeric references reject.
- Stale or opaque partition plans and invalid transformed projections reject.
  Valid skewed projections retain explicit native axes.
- MDL model entities require uniform scale. Static/detail model resizing and unsupported spatial metadata reject.
- A source edit does not change an already copied payload.

<!-- page-nav -->

---

[← Prefab library](prefabs.md) · [Manual](README.md) · [Groups →](groups.md)
