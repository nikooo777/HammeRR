[← Manual](README.md)

# Linked paths

Draw a path of linked nodes and set up a brush train on it.

## Draw a path

1. Click **Draw path** in the tool rail, or open **Entity → Draw path…**.
2. Choose what the path is for: **Trains** makes `path_track` points, **Other movers** makes `path_corner` points.
3. Set **Name**, and **Height** if the path runs above the surfaces you click.
4. Click the points in order. <kbd>Backspace</kbd> removes the last one.
5. Turn on **Closed loop** to link the last point to the first.
6. Click **Create path**, or press <kbd>Enter</kbd>.

## Edit a path

1. Select a path node and open **Entity → Edit linked path…**. The window shows that path.
2. To switch to another path, select one of its nodes and click **Load selected path**.
3. Change the point coordinates. Use **Add point**, **Remove point**, **Move up** and **Move down** to set the order.
4. Set **Closed loop**. Do not repeat the first point.
5. Click **Preview**. Cyan arrows show the link direction. Inspect the nodes, then click **Apply** or **Cancel**.

To convert an existing path, change **Class** or **Closed loop** under **Edit path**.
Class conversion requires neutral node behavior and no attached train.

## Move a node

1. Preview the path.
2. Click **Move…** beside a point.
3. Drag an axis or plane in the viewport. Grid snapping applies.
4. Click **Finish moving**, then **Apply**. Press Escape during a drag to restore that point.

Use **Pick…** to place a point on a visible surface. **Cancel position pick** keeps its preceding position.

![Move handles on a linked path loop](images/linked-path-handles.png)

## Configure a train

1. Create the train brushes. Use **Tie to entity…** to make a `func_train` for `path_corner`, or a `func_tracktrain` for `path_track`.
2. Give the train a unique name.
3. Select a path node. Open **Entity → Edit linked path…**.
4. Click **Set up train**.
5. Enter the entity ID under **Train**, or select the train and click **Use selected train**.
6. Set **Speed** and **Start moving**.
7. Click **Preview**, inspect the train and any startup helper, then **Apply**.

A named `func_train` uses an explicit `logic_auto` helper for automatic startup. The preview lists helper creation and removal. Each Apply is one Undo step.

## Duplicate a path

1. Open the path and click **Duplicate path**.
2. Set **Name suffix** and **Offset**.
3. Turn on **Copy the train too** if you need it, and set **Train**.
4. Under **Other links**, choose whether to stop or keep links to other entities.
5. Click **Preview**, inspect new names and links, then **Apply** or **Cancel**.

If links can now find other entities in an instance than at the preview, **Apply** stops. Click **Preview** again.

**Duplicate** (<kbd>Ctrl</kbd>+<kbd>D</kbd>) also copies a path when all of its nodes are
selected. It refuses a part that leads to a node you did not select.

Internal links point to the copies. External incoming controls keep their original targets and appear in the preview report.

## Limits

- 2–64 distinct, visible, unparented nodes within ±65536; one simple chain or loop.
- No branches, alternate paths, ambiguous names or dynamic link scripts.
- Class conversion rejects behavior that the new class cannot preserve.
- Train setup requires visible, unparented, zero-angle convex brush entities. Speed: greater than zero, up to 4096.
- Duplication supports one complete path, one associated train and its managed startup helper.

<!-- page-nav -->

---

[← Point-entity gallery](entity-gallery.md) · [Manual](README.md) · [Overlays →](overlays.md)
