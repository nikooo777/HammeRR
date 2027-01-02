[← Manual](README.md)

# Editor basics

Use the viewport to inspect the map. Use the Inspector to change the selection.

![The HammeRR editor window with a lantern selected in a lit chapel scene](images/editor-window.png)

## The window

| Area | Contents |
| --- | --- |
| Menu bar | Every command and dialog: **File**, **Edit**, **View**, **Select**, **Brush**, **Entity**, **Map**, **Build** and **Help**. |
| Toolbar | New, open, save, undo, redo and history; **Objects** or **Faces** selection; **Grid**, snapping and grid display; **Compile**, **Run map** and the game log. |
| Options bar | Settings for the active tool, such as handle axes, area rules or brush depth. |
| Tool rail | Select, move, rotate and scale handles; paint tools; brush, clip and reshape tools; entities, overlays, measuring and paths. |
| Viewport header | Projection, shading, **Overlays**, frame and saved views. |
| Inspector | The selection: transform, terrain, material, brush tools, placement and entity properties. |
| Outliner | World brushes and entities grouped by class, with counts and a filter. |
| Agent | Recent actions, MCP tools and times. Select [**Ask AI**](mcp.md#ask-ai) to send a request, **Review plan** to check a sequence of tools or **Review edit** for a single edit. |
| Status bar | The latest message, map counts, camera position and MCP state. |

Commands that open a dialog end with "…". Hover a toolbar or rail icon to see its name.

## Search commands

1. Press <kbd>Ctrl</kbd>+<kbd>K</kbd> anywhere in the editor window, or click **Search commands** in the toolbar.
2. Type part of a command, menu name, object ID, class, name or material.
3. Use the arrow keys to choose a result, then press <kbd>Enter</kbd>.

![Searching for a command by name over the dimmed viewport](images/command-search.png)

Commands run exactly like their menu items and show their current keyboard shortcut. Unavailable commands appear dimmed.
Objects select and frame the chosen object. <kbd>Esc</kbd> or a click outside closes the search.

## Browse objects

1. Open the **Outliner** tab next to **Inspector**.
2. Click **World brushes** or a class to expand it.
3. Click an object to select and frame it. Right-click it for the same menu as in the viewport.

Type in the filter to match an object ID, class, name or material; matching groups expand.
Highlighted rows contain the current selection. Large groups show their first 500 objects.

## Navigate

| Action | Control |
| --- | --- |
| Fly | Hold the right mouse button to look. Move with the physical <kbd>W</kbd> <kbd>A</kbd> <kbd>S</kbd> <kbd>D</kbd> positions, and <kbd>Q</kbd> / <kbd>E</kbd> for down and up. Change them in [Keyboard shortcuts](keyboard-shortcuts.md). The cursor locks and hides until you release the button. |
| Fly faster | Hold <kbd>Shift</kbd> while flying. |
| Planar pan / zoom | Right-drag / mouse wheel. |
| Change projection | Use the projection menu in the viewport header: **Perspective**, **Top · XY**, **Front · XZ**, **Side · YZ**. |
| Frame the selection | The physical <kbd>F</kbd> position, or **Frame selection** in the viewport header. With no selection, frame the map. |
| Select / toggle | Click / <kbd>Ctrl</kbd>+click. A flat view takes the smallest object under the pointer and skips sky brushes. |
| Select an area | Drag on empty space; release to select. |
| Open a menu | Right-click without dragging. The object or face under the pointer is selected first; over empty space the menu acts on the current selection. See [Selection](selection.md#use-the-viewport-menu). |
| Duplicate / delete | <kbd>Ctrl</kbd>+<kbd>D</kbd> / <kbd>Del</kbd>. |
| Undo / redo | <kbd>Ctrl</kbd>+<kbd>Z</kbd> / <kbd>Ctrl</kbd>+<kbd>Y</kbd>. |
| Cancel an active tool | <kbd>Esc</kbd>. |

These keys are factory bindings. See [Keyboard shortcuts](keyboard-shortcuts.md).
Set **Fly speed** under **Overlays → Camera**, or scroll while flying.

## Coordinated views

1. Open **View → View layout**.
2. Choose **Single**, **Two columns**, **Two rows** or **Four views**.
3. Set each pane's projection in its header.
4. Click a pane to make it active. An orange outline marks it, and its header adds shading, **Overlays**, framing and saved views. Edit, pick or navigate there.
5. Choose **View → Frame all views** to frame the selection in each visible pane. With no selection, frame the map.

![The chapel in a lit 3D view beside top, front and side wireframes](images/coordinated-views.png)

All panes share map edits, selection, Undo and display switches. Each pane keeps its own camera.
Top, front and side views start as wireframes, so the sky and ceilings do not cover the map.
The shading menu of a flat view changes all flat views. The 3D view keeps its own shading.
Enable **View → View layout → Link orthographic pan and zoom** to move and zoom orthographic cameras together. Perspective cameras stay independent.

Finish or cancel a captured drag or pick before changing panes or layouts.
If a pane has not refreshed, wait before picking.

Layouts are session-local. New/Open keeps the layout and reseeds cameras; the active pane uses the loaded map camera.
Up to four panes share one scene. The visible canvas is limited to 16,777,216 physical pixels.

## Apply a preview

1. Select the objects.
2. Open the required tool.
3. Set its values.
4. Click **Preview**.
5. Inspect the result.
6. Click **Apply** to keep it, or **Cancel** to discard it.

Applied map edits create one Undo step. A conflicting edit invalidates the preview.
Users and agents share the selection, previews and Undo history.
Handle and area previews show their **Apply** and **Cancel** buttons at the bottom of the viewport.
A transform preview made by an agent is labelled **Agent preview**. You can still apply or cancel it.

## Grid and snapping

1. Set **Grid** in the toolbar to the required spacing.
2. Toggle **Snap to grid** (the magnet) for viewport placement and dragging.
3. Toggle **Show grid** to display the grid.

Grid spacing is 0.125–4096 units. A brush drag or polygon click uses the
spacing in **Grid**. Invalid input stops the action. A change of plane
can reset pending values. Press <kbd>Enter</kbd> before you switch views.
To align existing objects, use **Transform → Preview snap to grid** in the Inspector.
See [Brushes and transforms](brushes.md#snap-objects-to-grid).

## Viewport modes

Choose a mode in the viewport header, or under **View → Shading**.

| Mode | Result |
| --- | --- |
| **Textured** | Mounted game materials. |
| **Flat shading** | Solid geometry without textures. |
| **Wireframe** | Brush edges and terrain triangles. |
| **Lightmap density** | Authored lighting sample spacing. |
| **Smoothing groups** | Membership in the selected smoothing group. |

The 3D view and the flat views remember their own mode. Flat views start in **Wireframe**.

| Flat shading | Wireframe |
| --- | --- |
| ![Courtyard geometry without textures](images/courtyard-flat.png) | ![Courtyard brush edges](images/courtyard-wireframe.png) |

## Overlays

**Overlays** in the viewport header holds camera speed and display switches:
tool textures, leak path, grid, selection highlights, entity guides, surface
previews, authored lighting, sky, ropes and instance contents. The most common
switches are also in the **View** menu. Click outside the panel to close it.

Clear **Tool textures** to hide tool brushes from display and picking.
Enable **Slope shading** to make slopes easier to see.
This fixed editor light does not show baked lighting.

## Selection outlines

1. Select an object or face.
2. Clear **Selection outlines** in **Overlays** to hide its edge lines.
3. Enable **Selection outlines** to restore them.

The selection and its surface tint remain active. Tool guides remain visible.

## Saved camera views

1. Move the camera to the required view.
2. Click **Saved views** in the viewport header.
3. Enter a name.
4. Click **Save current as new**.
5. Select a saved view.
6. Click **Go to view**.

Saved views are stored in the map. Use **Replace with current**, **Rename** or **Delete** to manage them.
Each map supports 64 views, with names up to 80 characters.

## Saved defaults

**Edit → Preferences…** holds the startup settings for the workspace, preview,
navigation, grid, transform pivot, selection and keyboard shortcuts.

1. Choose a page on the left. The table compares the current value with the one used at startup.
2. Click **Save current as defaults** to save the current settings.
3. Click **Apply saved defaults** to use saved settings now.
4. Click **Reload defaults** after an outside change or storage error.

**Reset saved defaults** saves factory settings. Apply them separately.
Ordinary viewport changes do not save defaults.
Unreadable or changed storage blocks writes until Reload succeeds or you explicitly Reset.
A write-verification error can mean the file was written. Reload before retrying.
A preferences entry that needs attention says so in its menu title.

## Closing the editor

1. Use the window close control.
2. Review **Unsaved changes and drafts** when it appears.
3. Choose **Yes** to discard them, or **No**/**Cancel** to continue editing.

Save or apply anything you need before Close.
Changed state requires another review. Busy work can require waiting or cancellation.
Closing stops game launches and sound previews started by the editor. Cleanup errors remain visible.
See [Open documents](open-documents.md) for multiple maps.

## Limits

- Preview modes do not reproduce all game rendering.
- Lightmap density shows authored spacing, not compiled samples.
- Ordinary camera movement and view settings belong to the session. Saved views belong to the map.
- Preference files are limited to 4 KiB. Symlinked or nonregular preference files reject.

<!-- page-nav -->

---

[← Getting started](getting-started.md) · [Manual](README.md) · [MCP setup and tool index →](mcp.md)
