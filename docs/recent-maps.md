[← Manual](README.md)

# Recent maps

Reopen a map with its remembered content, entity definitions, build settings and game paths.

For a quick start, choose a map under **File → Open recent**. Use the window
when the current map has unsaved changes, a map has moved, or you want to see its settings first.

1. Choose **File → Recent maps…**.
2. Select a map. Its full path and what it **Opens with** appear.
3. If needed, select **Discard the unsaved changes in the current map**.
4. Click **Open map**, or double-click the entry. Use **Cancel operation** to stop background validation.

The map and saved context load together. A failure keeps the current map,
content and drafts. Later changes to a named profile do not change this saved context.
New edits or drafts invalidate an earlier discard acknowledgement.

![A map using its remembered mod material](images/content-profile-mod.png)

## Locate a moved map

1. Select its old entry.
2. Click **Locate moved map…** and choose the existing `.vmf` file.
3. Review the new path, then click **Open map**.

Locate keeps the saved context. It does not move files or open the map.
Copy relative instance files and assets yourself. The selected source path
remains the base for relative references, including when it is a symbolic link.
A destination already listed under another path requires resolving that duplicate first.

## Manage the list

- **Reload the list** reads outside changes and checks availability.
- **Remove from list** forgets the chosen entry.
- **Remove every map → Clear list** forgets all entries. If the list changes in between, select **Remove every map** again.
- **Close** closes the dialog and cancels its pending work.

These actions do not delete map files. Successful Open/Save moves the path to the front.
**Open…** keeps your current game files. If they match the saved context,
it restores the map's build settings.
Use **Recent maps…** to restore the full context. Saving the map or changing its
content, definitions, game paths or build settings updates the saved context.

## Limits

- The list holds twenty maps. Missing maps remain listed until relocated or removed.
- Full context restoration requires an installed CS:S client. Wait for builds, managed games and content workers before restoring it.
- Old entries without content metadata keep current mounts and FGD. They restore compatible build settings only while no build is active.
- If a symbolic link changes while a map is open, the editor stops updating its entry. Reopen the intended file or use **Save as…**.
- A missing file needs **Locate moved map…** or an explicit **Open…**.
- A storage conflict requires **Reload the list** before another change.
- A map can save successfully even when updating its recent-list entry fails.

MCP: `get_recent_maps`, `open_recent_map`, `relocate_recent_map`, `clear_recent_maps` and `cancel_recent_map`.

<!-- page-nav -->

---

[← Measurements](measurements.md) · [Manual](README.md) · [Content profiles →](content-profiles.md)
