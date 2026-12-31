[← Manual](README.md)

# Materials and textures

Apply materials and control their placement on brush faces.

## Apply a material

1. Click **Faces** in the toolbar.
2. Select faces. Use <kbd>Ctrl</kbd>+click to toggle a face.
3. Click **Browse materials…**.
4. Search, or choose a folder or category.
5. Select a thumbnail, then click **Use material**. The selection changes at once.

Or drag a material from the [asset panel](asset-panel.md) onto a face.

![Different materials on the faces of one brush](images/face-materials.png)

![Stone, crate, door and grass materials in the material browser](images/material-browser.png)

**Cancel** preserves the previous choice. Object mode applies the material to complete brushes.
The browser includes **Used in this map**, **Recently applied** and **Favorites**.

The browser opens on **Used in this map** when the map has materials. Typing a
search looks through every material. Scroll to load more results.
Double-click a thumbnail to use it at once.

Click **Filters** for more options. Use **Found in** to filter by the directory
or VPK that supplies each material. **Hide maps/ materials** hides all `maps/` paths, including authored
ones. A lower-priority source does not reveal a shadowed copy.
Source labels describe the current VMT lookup. Cached preview pixels do not
carry physical-source provenance; use **Reload material assets** after changes.

## Explore material names and shaders

1. Open **Browse materials…** and enter the material-name query. Results update after you stop typing. Press <kbd>Enter</kbd> to search immediately.
2. Click **Filters**. Choose **Name match → Substring**, **Prefix** or **Regex**. Prefix starts at the beginning of the material path. Regex supports expressions such as `^nature/blend.*(grass|dirt)`.
3. Optionally enter an exact **Shader**, such as `WorldVertexTransition` or `Water`. Leave it blank for all shaders.
4. Combine these choices with **Found in**, **Hide maps/ materials**,
   **Hide FGD-excluded folders**, folders, categories, used materials or favorites.
5. Read **Shader scan** while the browser classifies declarations in bounded batches. The scan continues while the browser is visible; counts and pages show confirmed matches so far.
6. Check unavailable-material errors before relying on the complete results. Repair sources and choose **Reload material assets** to retry them.

Name matching is case-insensitive by default. Regex uses the Rust regex syntax, including anchors, character classes and alternation; backreferences and look-around are unsupported. Invalid or over-budget patterns show an error. Queries are limited to 256 bytes, regex nesting to 32, and compiled-expression/DFA memory to 1 MiB each.

Shader matching resolves Patch includes through the same material loader as the editor. Each scan step attempts at most 128 materials and reads at most 16 MiB, with existing per-file and include limits. A completed scan can still report unavailable declarations; these are not assumed to match. Shader declarations and their original VMT identities stay cached until **Reload material assets**. The current source labels remain separate from that cached declaration and the preview pixels.

The scan reports the first 16 failures and the full failure count. Narrow the name or source filter to inspect further failures. The shader cache holds at most 250,000 entries and 64 MiB of text; an exceeded budget reports an error. Narrow the query and reload before retrying.

See [material source](material-source.md#inspect-image-layers-and-alpha) to inspect either blend image and its alpha channel before applying a material.

| Default display image | Actual second blend image |
| --- | --- |
| ![Native blend material display image](images/blend-layer-1.png) | ![Declared basetexture2 image](images/blend-layer-2.png) |

## Preview static material layers

1. Apply a material and choose **Textured** in the viewport header.
2. For a base texture transform, use an opaque `LightmappedGeneric` brush
   material or an opaque `VertexLitGeneric` model material. Set
   `$basetexturetransform` to `center U V scale U V rotate degrees translate U V`.
3. For a detail layer, use opaque `LightmappedGeneric` on a brush or world or
   `func_detail` terrain. Try `carpet/offflrb` or `de_dust/dutile9`.
4. Click **Reload material assets** after editing a VMT or VTF. If a declared
   effect is unavailable, open **Overlays** and read the note under **Surfaces**.

Base transforms act on the material UVs. They leave face texture axes and
model UVs as authored. The **Source…** window still shows the source image.

Detail mode 0 uses a repeat-sampled RGB detail texture before lighting. The
default scale is 4 and the default blend factor is 1. Use `$detailtint` for a
color tint. Detail needs an identity base transform. These previews require
static textures and exclude proxies, alternate modes and combined effects.

## Preview environment reflections

1. Apply an opaque `LightmappedGeneric` material with a named `$envmap` cube
   to a flat brush face. Try `shadertest/lightmappedenvmappedtexture`.
2. Choose **Textured** and move the camera. The cube follows the view direction.
3. Use **Reload material assets** after editing the cube or material.

Static LDR cubes use `$envmaptint` and `$fresnelreflection`. Runtime
`env_cubemap`, masks, bump layers, models and terrain are outside this preview.
For generated map reflections, use [Baked surfaces](reflections.md#preview-a-capture).

## Preview animated base textures

1. Apply a supported material. Try `effects/tp_eyefx/tp_eyefx_eli`.
2. Choose **Textured** in the viewport header and open **Overlays**.
3. Under **Surfaces**, enter seconds in **Material time** and press <kbd>Enter</kbd>.
   Try `0`, `0.125`, `0.25` and `0.375` for the example.
4. Click **Play** to advance time. Click **Pause** to hold the current frame.

Plain opaque `LightmappedGeneric` and `UnlitGeneric` use a fixed `$frame` or a
single looping `AnimatedTexture` proxy on a brush or world or `func_detail`
terrain. All panes share the clock. It also drives sprite frames and timed
Render FX. Playback stops at 3600 seconds. A different surface mode or
document pauses it.
The preview supports 0–3600 seconds, up to 64 frames and textures up to 512×512.
Other proxies, no-wrap animation and layered materials remain unavailable.

## Use FGD directory rules

1. Open **Entity → Place entity…** and load an FGD with the folder button, **Load FGD…**.
2. Open **Browse materials…**.
3. Check **Hide FGD-excluded folders** to apply the loaded
   `@MaterialExclusion` rules. The option starts off.
4. Read the rule-prefix and excluded-candidate counts beside the controls.
5. Turn the option off to include those directories again. Other name, source,
   shader, category and generated-map filters remain active.

Rules use a case-insensitive literal prefix of the relative material directory.
For example, `debug` also matches `debugger/...`; it does not hide a root-level
`debug.vmt` by filename alone. There is no wildcard or directory-boundary
expansion. A trailing slash stays literal: `debug/` hides `debug/sub/foo` but
leaves the direct child `debug/foo` available because its directory is `debug`.
Counts cover candidates after name, generated-map and source filters,
before shader/category filtering and paging.

Loading or failing to load definitions refreshes an open browser. If the option
requires an unavailable FGD catalog, the browser clears its rows and reports the
error. Turn it off to override the FGD filter. Browsing changes no materials,
map source, saved visibility, Undo history or compilation.

## Edit face textures

1. Open **Edit face textures…**. If brushes are selected, all their faces are selected.
2. Click a face to edit it. Hold **Ctrl** to add more faces.
3. Set the material, **Offset**, **Scale**, **Rotation** or **Lightmap** density. The faces show the change at once.
4. Click another face or press **Enter** to keep the change. Press **Esc** to discard it and close the tool.
   Drawing a selection box and painting keep it too. A click beside the brushes changes nothing.

**Turn 90°** adds 90° to each face's rotation. Faces at 10° and 40° turn to
100° and 130°. If an entry is invalid, the tool keeps your entries and the
selection. Correct the entry or press <kbd>Esc</kbd> to discard the edit.

The buttons under **Align** act at once:

| Button | Result |
| --- | --- |
| **Left**, **Center**, **Right**, **Top**, **Middle**, **Bottom** | Moves the texture to that edge or to the middle of the face |
| **Fit to face** | Stretches one copy of the image over the face |
| **To world** | Projects along the nearest world axis, so neighbouring faces line up |
| **To face** | Projects straight onto the face, for slopes and angled walls |

Each kept change and each button is one Undo step. An empty field means that the
selected faces have different values. They keep them unless you type a new one.
For direct projection control, open **Texture axes** in the panel.
See [atlas-region texturing](atlas-texturing.md) for padded pixel rectangles fitted independently or continuously across coplanar faces.

Zero scales and collapsed mappings stop compilation. Invalid imported faces
remain selectable as outlines; preview messages identify the face and error.
Use **Check map… → Review repair…** to repair supported mapping errors.

## Sample and wrap

1. Select one face and click **Sample face texture**.
2. Open **Brush → Materials → Wrap, copy or vary textures…** and click the target faces.
3. Click a button under **Copy from another face**. The faces change at once.

| Button | Result |
| --- | --- |
| **Material only** | Keeps the placement on the target faces |
| **Line up** | Copies the material and continues the placement of the sampled face |
| **Wrap the edge** | Folds the texture from the sampled face to each adjacent face |
| **Wrap connected** | Follows a strip of selected faces around corners |

**Sample** in the panel takes the texture from the selected face.

Inside corners made with [Hollow](brush-tools.md#hollow) work even when one
wall extends behind the other. The faces must meet along an edge. A single
point is insufficient.

For **Wrap connected**, include the walls between the sample and the last
face. If a closed loop cannot align, leave one face out to make a seam.
Select up to 256 target faces. Both wrap modes exclude terrain.

![A tilted brick pattern continues around three inside corners in CS:S](images/wrap-corner.png)

## Paint a stroke

1. Sample a face, then choose **Paint texture** in the tool rail.
2. Choose **Material only** or **Copy projection**.
3. Set **Radius** and drag over visible faces.
4. Release to apply the stroke.

Escape or **Cancel** discards the stroke. Each face is painted once per stroke.
Sampling another face cancels an open stroke.

## Vary texture offsets

1. Select the faces and open **Wrap, copy or vary textures…**.
2. Under **Vary the offsets**, set the U and V limits in **Up to**, in texture
   pixels. Use zero to keep one axis fixed. At least one limit must be positive.
3. Click **Shuffle**. Click it again for another variation, then press **Enter**.

If the first **Shuffle** fails, your other edits stay in place. Correct the
input and click **Shuffle** again to start the variation.

## Map faces together

If you chose **Floors** in [Hollow](brush-tools.md#hollow), start at step 3.

1. In **Faces** mode, click one floor or wall face.
2. Choose **Brush → Materials → Select connected flat faces**. To choose the
   other faces yourself, hold <kbd>Ctrl</kbd> and click each one instead.
3. Choose **Brush → Materials → Map textures together…**.
4. Under **Method**, choose **Fit flat faces** or **Project from the view**.
5. Choose a material and the number of **Tiles** across and down.
6. Check the preview, then click **Apply**.

| Editor with ceilings hidden | CS:S from the corridor |
| --- | --- |
| ![Thin outlines show the three selected floor faces.](images/connected-floors.png) | ![The wood pattern continues through the doorway into the brick room.](images/floor-through-door.png) |

**Select connected flat faces** follows full or partial edges in one plane, across material changes.
It stops at corners, gaps, hidden faces, terrain brushes and entity boundaries.
Hide a branch first to leave it out. The limit is 256 faces.

**Fit flat faces** needs faces that lie in one plane. The starting face sets
the texture direction for a connected selection. Use **Direction** to change it.
**Project from the view** uses your camera direction and rejects faces seen edge-on.
After moving the camera, click **Project from here**.

## Replace a material

1. Open **Replace materials…**.
2. Choose the source material and search scope.
3. Click **Find faces**.
4. Optionally enable **Include hidden faces**.
5. Choose the replacement.
6. Click **Preview replacement**, then **Replace faces**.

Texture placement and face lighting remain unchanged. Source changes require another search.

## Face lighting

1. Choose **Brush → Materials → Face lighting…**. The panel opens beside the view.
2. Click a face. Ctrl+click adds more.
3. Set **Lightmap** or click one of the common sizes.
4. Click the smoothing groups the faces should belong to.
5. Click **Apply**, or click another face to keep the changes and go on.

An outlined group number means only some of the faces are in that group.
**Show** colors the map by lightmap **Density** or by one smoothing **Group** while the panel is open.

Smaller lightmap scale adds samples and increases build work.
Faces that share a smoothing group can blend corner normals.
For unassigned faces, set **Brush smoothing angle** in **Build settings…**; 0° keeps them flat.

## Reload changed materials

1. Save changed files inside mounted content.
2. Open **Browse materials…**.
3. Click **Reload material assets**.
4. Check unavailable-preview details.
5. Repair reported assets, then reload again.

Reload refreshes thumbnails, viewport textures, model materials and sky faces.
It does not reload model geometry, remount content or refresh a running game.

## Reload mounted content and definitions

1. Save the changed assets, archives, `gameinfo.txt` or FGD files.
2. Open **File → Content refresh…**.
3. Optionally enable **Tell me when content files change** to report pending changes in the current mounted content and effective FGD sources.
4. Finish conflicting drafts and stop any managed build or game, then click **Reload content**.
5. Read the refresh status and watch-coverage errors. Repair failed sources before retrying.

| Before reload | After reload |
| --- | --- |
| ![Two panels use the original brick materials](images/asset-reload-before.png) | ![The same panels display updated loose-file and VPK materials](images/asset-reload-after.png) |

**Reload content** rebuilds the current mounts and FGD includes and clears the
dependent material, model, sound and particle caches. It retains the map, Undo
history, selection, cameras and requested build/launch settings. Failed, stale
or cancelled preparation retains the previous content with an explicit error.
**Cancel**, <kbd>Escape</kbd> or closing the dialog requests cancellation of an
active reload; wait for the worker to retire before starting another.

Mounts accept single-file VPKs and split archives. When both forms exist,
`name_dir.vpk` takes precedence over `name.vpk`. A broken preferred index
stops the mount. Each asset path must be unique within one VPK. Case and
slash direction do not distinguish two paths.

> [!NOTE]
> Use VPK version 2 for files stored inside the index. The Linux CS:S
> reader can start 16 bytes late in version 1. This does not affect
> numbered data files.

Watching starts off and lasts for the current document session. It reports
changes for review; it never applies them automatically. Successful reload
registers the updated mount and definition sources.

> [!NOTE]
> Native watching supports Linux and Windows. Errors, overflow and incomplete coverage remain explicit; there is no polling fallback. Reload does not refresh a running game's process-owned caches. Stop the managed game, reload, then choose **Run map** to build and play with the new content.

## Favorites

Use **Add favorite** and **Remove favorite** to save choices.
Use **Reload favorites** after another editor changes the saved list.
A stale or unreadable favorites file rejects writes until it is reloaded or repaired.

## Native texture files

A sampled VTF needs a complete mip chain or the `NOMIP` flag for native compilation and packing.
Errors name the material or texture. Correct the source VTF, then compile again.
Editor-only `%tooltexture` images can use only their stored levels.

## Limits

- A missing or broken chosen texture shows an explicit error and missing-texture display.
- Tool and untextured materials can be valid without a display image.
- Materials can use an intentional editor image that differs from the native shader.
- The viewport does not simulate every shader effect. See [normal maps](normal-maps.md) and [material source](material-source.md).
- Surfaces and models keep their base display when an effect cannot be previewed. **Overlays → Surfaces** counts these effects and names the first. MCP `render_view.preview_issues` lists each one.
- Reload ends affected paint, area and volume selection gestures. Start a new gesture afterward.
- Favorites are limited to 512 entries. Recent materials last for the current session.

<!-- page-nav -->

---

[← Merge brushes](merge.md) · [Manual](README.md) · [Atlas-region texturing →](atlas-texturing.md)
