[← Manual](README.md)

# Ropes

Hang a rope or cable between surfaces and models. Preview its material, motion and supported
contact with the world.

## Place a rope

1. Choose **Textured**, then open **Entity → Place rope…**.
2. In the 3D view, click the wall, floor or model where the rope starts, then the one
   where it ends. The rope appears between them.
3. Set **Slack**, **Width** and **Material**. To move an end, click **Start** or
   **End** in the panel and click another surface.
4. Click **Add rope**, or press <kbd>Enter</kbd>.
5. Click the start of the next rope, or press <kbd>Escape</kbd> to close the tool.

![Ropes placed between lantern-lit posts](images/rope-placement.png)

This creates a `move_rope` and a `keyframe_rope` that are linked by **Next
KeyFrame**. One Undo removes both. The [rope preview](#preview-a-rope) turns on so
that the new rope stays visible.

The ends stay at fixed world positions. They do not follow the objects you clicked.
Clicks go through trigger volumes, because nothing can hang on one.
Add or cancel the rope before saving, compiling or playing.

The panel starts with `cable/rope`, Slack 150 and Width 2. Use `cable/cable` or
`cable/chain` when the mounted game supplies them. If an agent is placing a rope,
click **Take over** to go on with it.

**Slack** is the native length setting. Its nominal extra length is
`Slack − 100` units. A value of 100 adds no nominal length; larger values allow
more sag. The spring length also rounds to whole units per segment. Slack is
not a force or a tension measurement.

## Build a chain

1. Use **Place entity** to place `move_rope` and `keyframe_rope` entities.
2. Give each endpoint a unique **Name**.
3. Set **Next KeyFrame** to the next endpoint's name. Leave this field empty
   on the final `keyframe_rope`.
4. In **Inspector**, set **Slack**, **Width (1-64)**, **Type**,
   **Subdivision**, **Rope Material** and **Texture Scale**.
   Set **Collide with world**, **Start Dangling** or **Disable Wind** to
   **Yes** when needed.

## Preview a rope

1. Choose **Textured**, then open **View → Previews → Rope preview…** and enable
   **Enable rope preview**.
2. Click **Prepare preview**. Read **Spans**, **Material**, **Attachments**,
   **Physics** and any **Needs attention** messages.

![Textured cable, rope and chain spans with a model attachment](images/rope-span.png)

For child ropes, load and enable [Instance contents](instance-contents.md#show-runtime-objects)
before **Prepare preview**. Each copy uses its own endpoints. Select the
outer reference in the parent. Edit endpoints in the saved child.

Edit rope fields in **Inspector**, then prepare again. An unavailable source
or asset makes the requested preview unavailable. Each outgoing span simulates
independently, including self links and cycles.

An `info_target` can also be an endpoint. With `Dangling` set to `1`, an absent
or empty `NextKey` uses an initial end seed at world origin `0 0 0`, with derived
rope length 0 and no target. The list shows **World-origin end seed**. A nonempty
unresolved `NextKey` still reports an error.

## Play or inspect a time

1. Click **Play**. Click **Pause** to stop automatic playback; current work
   finishes before the timeline stops.
2. Release the **Time** slider at a new time, or enter seconds and click
   **Seek**. Seeking pauses playback.
3. Click **Reset** to pause and return to the initial pose.
4. Use **Cancel work** to stop pending work and clear the prepared
   pose. Prepare again to resume.
5. Use **Refresh** to read shared state after another interface changes it.

The initial pose includes five seconds of gravity settling before time 0.
The window shows the published pose time separately from a pending requested
time. Playback suspends while its document tab is inactive.
**Close** and <kbd>Escape</kbd> pause playback before closing the window.

To change the editor acceleration, expand **Environment**, set **Gravity**
and **Wind** X/Y/Z, then click **Apply environment**. Changing these values
pauses playback and invalidates the prepared pose; prepare again. These
settings do not change entity fields or saved startup defaults.
Map `env_wind` is not evaluated.

## Parent an endpoint

1. Give an unparented `info_target`, `prop_dynamic` or
   `prop_dynamic_override` a unique **Name**.
2. Place the rope endpoint at its desired world position.
3. Set **Parent** to the parent's name. For a supported fixed model
   attachment, use `parentName,attachmentName`.
4. Prepare again and read **Attachments**.

The binding preserves the authored world offset; it does not snap the rope to
the attachment. Attachment tokens are names, including numeric names.
Model parents require a supported fixed model at scale 1. Parent chains and
animated models are unavailable.

## Frame and select a span

1. Enable **Rope preview** and prepare a pose.
2. Click a span to select its source entity.
3. Press <kbd>F</kbd> to frame that source's helper and complete outgoing span,
   including its width.
4. Use a marquee or **Select in a box…** around the curve to select its source.
   Choose **fit inside it** to require the complete helper and span,
   or **touch the box** to accept overlap. Marquee uses **Fully inside**
   and **Intersects**.

Rendering, picking and presentation bounds use the same prepared pose.
Framing, object inspection and area/volume selection use conservative
axis-aligned boxes around that pose and half its **Width**. These boxes can
include empty space; they do not test exact tube intersection.

Incoming spans do not enlarge their target. Disabled, unavailable, hidden or
working-region-excluded spans keep ordinary endpoint behavior. Changing the
displayed rope state retires pending marquee and volume reviews.
Transform pivots, snap anchors, placement, paint and raw map statistics keep
ordinary endpoint-helper bounds.

## Limits

- A rope end accepts visible world and `func_detail` brushes, terrain and
  models that stay in place. It keeps its place in the map, so doors, animated or
  physics props, parented models, brush entities and instance contents are refused. **Add rope** checks the map, surfaces and
  material again and refuses stale placement. Click the start
  again when the map changed in between.
- The placement span uses five seconds of settling with gravity 1500 units/s²,
  zero wind and no collision. Set **Collide with world** to **Yes** in
  **Inspector**, then prepare the placed rope when world contact is needed.
- At most 512 source spans and 72 visual segments per span; coordinates within
  ±65536. Slack: −2048–2047. Width: 1–64. TextureScale: 0.1–10. Derived rope
  length: 0–16383.
- Time: 0–60 seconds; physics uses 0.02-second steps with interpolated poses.
  Gravity: 0–3000 units/s².
  Each wind component: −1000–1000 units/s². Wind applies after initial settling;
  native gust randomness and view-distance behavior are unavailable.
- `Type` uses 10 nodes for Rope, 4 for Semi-rigid and 2 for other values;
  omitted `Type` uses 5. `Subdiv` accepts 0–15 and clamps values above 7 to 7.
  Omitted values use Slack 0, Width 2, Subdiv 2 and TextureScale 4.
- World contact uses a fixed ±2 node box against supported static world and
  `func_detail` brushes and terrain. Width does not change this box. Brush-model
  entities and model props are excluded. Temporary editor visibility and
  working regions do not remove world collision sources. Only nodes collide;
  the drawn tube can cross a surface between nodes.
- Mounted static `Cable` and `UnlitGeneric` base textures support cutout and
  translucent alpha on an editor tube. Cable bump mapping, native lighting,
  billboard antialiasing and optional `_back` materials are not rendered.
  Cutout tube display requires a 0.5 reference; other cutoffs report unavailable.
  Unsupported or animated materials report unavailable.
- No runtime inputs, breakage, animated parents, player interaction or native
  frame/lighting/pixel match. Preview controls preserve map bytes, selection,
  camera and Undo history.

<!-- page-nav -->

---

[← Sky previews and assets](sky.md) · [Manual](README.md) · [Models →](models.md)
