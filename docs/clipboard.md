[← Manual](README.md)

# Cut, copy and paste

Copy objects within a map, or from one map to another.

1. Choose **Objects** in the toolbar and select the objects.
2. Press <kbd>Ctrl</kbd>+<kbd>C</kbd> to copy or <kbd>Ctrl</kbd>+<kbd>X</kbd> to cut.
3. Open the other map if required.
4. Press <kbd>Ctrl</kbd>+<kbd>V</kbd>.

The copy lands at the original place. If the original is still there, the copy moves
one grid step aside. Objects that you cut return to their old place, unless you changed
the map since. The pasted objects are selected, ready to move. Paste is one Undo step.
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
The preview follows when the file of an instance changes. If that happens just before you click **Paste**, it shows the new preview first. Check its links and new names, then click **Paste** again.
Opening Paste special also replaces a preview that an agent left. While its panel is open with a preview, <kbd>Ctrl</kbd>+<kbd>V</kbd> returns to that preview instead of reading the clipboard again.

## References

Links between the copied objects follow their new unique names. **New names** lists them.
Copied entities that share a name also share the new one, so a pasted group works on its own.
If a copied link also reaches objects outside the copy with the same name, also in instances, the pasted link reaches only the pasted objects. The status bar says so when you copy and paste, and Paste special says so above its buttons.
To add a copy to the original group, use **Duplicate** (<kbd>Ctrl</kbd>+<kbd>D</kbd>), which keeps the name. Path nodes and trains get a new name there too. **Duplicate** is refused if a link that uses only one entity, such as a parent, would lead to the copy instead of the original, and if a light or prop needs the original to be the only one with its name. Copy and paste it instead.
**Paste special** lists links to other objects. Clear **Allow links outside the copy**
to stop the paste if it contains any of these links.
Use **Restore cut object names** to keep the original names after a cut.
When you cut and paste in the same map, the objects get their old names and their old order back, so links by name work again. Pasted brush faces get new IDs, so an overlay that you did not cut loses the faces of a cut brush. **Cut** is refused, and nothing is removed, if the objects could not be pasted back. If the file of an instance changes before you paste, its new entities may not take over or join a link that the paste restores, and neither may one that moved to the file of another cut instance; undo the cut or paste with new names then.
An intervening edit, Undo or definition reload invalidates that receipt.

## Between editors

Copy, Cut and Paste use the system clipboard with UTF-8 VMF text, so they work between HammeRR windows.
What an agent copies reaches your Paste only if it copies with `destination: system`.
Paste is refused if the clipboard holds anything else than map objects that HammeRR can read.
Hammer/Hammer++ keeps copied map objects in process; ordinary VMF text is not its native object-paste format.
Use a VMF file to hand objects between these editors.

> [!NOTE]
> System clipboard access can be unavailable on a headless display. Copy and Cut then stop with a message and change nothing. Wayland requires ext-data-control or wlr-data-control; an unavailable backend does not switch to another clipboard.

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
