[← Manual](README.md)

# Asset panel

Browse materials, models, sounds, particles and prefabs in a strip under the viewport, and drag them into the map.

1. Click **Asset panel** at the right end of the toolbar, choose **View → Asset panel**, or press <kbd>Ctrl</kbd>+<kbd>B</kbd>.
2. Choose a tab: **Materials**, **Models**, **Sounds**, **Particles** or **Prefabs**.
3. Type in the search field, or choose a folder on the left.
4. Drag an item into the view, or click it and use the buttons below the list.

![Tombstone models under the view, one of them placed beside the chapel](images/asset-panel.png)

Drag the upper edge of the panel to change its height.

## What each tab does

| Tab | Click | Drag into the map | **Use on selection** |
| --- | --- | --- | --- |
| **Materials** | Makes it the current material for new brushes. An open texture, overlay or decal tool takes it too. | Paints the face under the pointer | Paints the selected faces or brushes |
| **Models** | Chooses it. An open **Place entity** tool takes it. | Places a prop on the surface | Changes the model of the selected entities |
| **Sounds** | Plays it. Click again to stop. | Places an `ambient_generic` | Sets the sound of the selected entities |
| **Particles** | Chooses it | Places an `info_particle_system` | Sets the effect of the selected entities |
| **Prefabs** | Chooses it | Shows the prefab there. Press <kbd>Enter</kbd> to add it. | — |

**Place…** opens the matching tool with the item filled in, so that you can place several and change their settings first.

A model that CS:S allows as a static prop becomes `prop_static`. Any other model becomes `prop_dynamic`.

A sound file that loops plays from the start of the map. Any other sound waits for a **PlaySound** input. Change this with **Start Silent** in the Inspector.

## Limits

- The panel lists what is mounted in the current [content profile](content-profiles.md). Model and material pictures appear as you scroll.
- For filters by shader or source, use the filter button beside **Materials**. For skins, body groups and sound variants, use the browsers under **Entity → Assets**.
- Playing sounds needs FFmpeg. See [Sounds](sounds.md).
- To start with the panel open, save the [workspace layout](workspace-layout.md#save-the-layout) as the default.

<!-- page-nav -->

---

[← Workspace layout](workspace-layout.md) · [Manual](README.md) · [Open documents →](open-documents.md)
