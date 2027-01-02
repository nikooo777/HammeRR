# HammeRR

**An AI-first Counter-Strike: Source map editor and compiler for Linux and Windows.**

Edit VMF maps with native game assets. Build playable BSPs with integrated visibility, lighting and engine physics.
Humans and AI agents share the same editing operations, previews and Undo history.

[![107 of 107 capability groups complete within scope (100%)](docs/images/roadmap-progress.svg)](docs/status.md#group-completion)

![A HammeRR courtyard running in Counter-Strike: Source](docs/images/showcase-native-pool.png)

[Manual](docs/README.md) · [Status and limits](docs/status.md) · [MCP setup](docs/mcp.md)

## Quick start

[Download a tagged build](https://github.com/nikooo777/HammeRR/releases) or build from source with Rust 1.92+ and a C++20 toolchain. Requires a compatible GPU driver and Counter-Strike: Source installed through Steam.

```sh
cargo build --release -j8 -p editor -p editor-core -p compiler -p native-runtime
./target/release/editor path/to/map.vmf
```

Omit the map path for a new map, then click **Add a starter room** for a lit room you can run right away.
Game content is found through Steam.
See [Getting started](docs/getting-started.md) for custom content and launch options.
The compiler is experimental; see [Status](docs/status.md).

On Windows, use Rust MSVC and Visual Studio C++ Build Tools with a Windows SDK:

```powershell
.\run-windows.ps1
```

See [Windows setup and limits](docs/getting-started.md#windows).

## Ask AI and MCP

Use [**View → Ask AI**](docs/mcp.md#ask-ai) with your OpenAI, Claude, Grok or Gemini API key. Review a plan of MCP tools, then run it in the editor.

Connect to the live editor at `http://127.0.0.1:7377/mcp`:

```json
{"mcpServers":{"hammerr":{"url":"http://127.0.0.1:7377/mcp"}}}
```

Agents can edit, render, compile and launch maps. On Linux, use `hammerr-headless` for a private session without a window.
See the [tool index and setup](docs/mcp.md).

## The editor

![HammeRR at dusk with a lantern selected: menus, tool rail, lit viewport, Inspector and Agent activity](docs/images/editor-window.png)

Menus, a tool rail, a selection-driven Inspector and a live Agent feed. See [Editor basics](docs/basics.md).

### Tools beside the view

Tools open in the side panel, so the map stays visible while you work. Previews are live. **Enter** applies and **Esc** cancels.

| [Carve](docs/brush-tools.md#carve) | [Reshape](docs/components.md) |
| --- | --- |
| ![Three blocks cut window openings into a chapel wall, with the result outlined](docs/images/tool-carve.png) | ![A chapel roof raised from a flat block, with its height set in the Reshape panel](docs/images/tool-reshape.png) |
| See every cut before you make it. | Raise a roof ridge, move corners, cut and merge faces. |

| [Terrain](docs/terrain.md) | [Scatter](docs/repeated-placement.md) |
| --- | --- |
| ![A brush paints a dirt path from the lanterns to the graves](docs/images/tool-terrain.png) | ![Gravestones spread over a hill beside the chapel](docs/images/tool-scatter.png) |
| Sculpt and paint by dragging on the ground. | Spread copies over surfaces, or repeat them in rows and rings. |

| [Asset panel](docs/asset-panel.md) | [Four views](docs/basics.md#coordinated-views) |
| --- | --- |
| ![Tombstone models under the view, one of them placed beside the chapel](docs/images/asset-panel.png) | ![The chapel in a lit 3D view beside top, front and side wireframes](docs/images/coordinated-views.png) |
| Drag materials, models, sounds and prefabs straight into the map. | Edit in 3D and in flat views at the same time. |

| [Command search](docs/basics.md#search-commands) | [Entity graph](docs/entities.md#inspect-connected-logic) |
| --- | --- |
| ![Searching for a command by name over the dimmed viewport](docs/images/command-search.png) | ![Buttons, triggers and doors joined by labeled connections](docs/images/entity-graph-canvas.png) |
| Press **Ctrl+K** and type what you want to do. | See which entity triggers which. |

## Feature tour

### Shapes and textures

| [Brush shapes](docs/brushes.md) | [Connected rooms](docs/brush-tools.md#cut-a-window-beside-a-door) |
| --- | --- |
| ![An arch, cylinder, cone, sphere, wedge and prism under colored lights](docs/images/primitive-gallery.png) | ![A brick room with a raised opening to the left and a doorway into a blue corridor to the right](docs/images/hollow-window.png) |
| Build exact shapes or import block batches. | Cut doors and windows through both walls in one edit. |

| [Clip planes](docs/brush-tools.md#clip) | [Grid snapping](docs/brushes.md#snap-objects-to-grid) |
| --- | --- |
| ![A sculpted hill and brick wall clipped and pulled apart](docs/images/clip-planes.png) | ![Separate objects aligned to the grid](docs/images/independent-grid-snapping.png) |
| Cut brushes, planar surfaces and folded terrain. | Align objects together or snap each object separately. |

| [Materials](docs/textures.md) | [Atlas texturing](docs/atlas-texturing.md) |
| --- | --- |
| ![Different materials on one brush](docs/images/face-materials.png) | ![Face islands automatically packed into one Source trim sheet](docs/images/atlas-packing.png) |
| Browse materials, inspect blend layers and preview surface glow. | Pack face islands and fit named, padded atlas regions. |

| [Normal maps](docs/normal-maps.md) | [Overlays](docs/overlays.md) |
| --- | --- |
| ![Cyan and orange light catching normal-mapped cobbles on curved terrain](docs/images/normal-maps-on.png) | ![Ivy placed on the chapel tower from the overlay panel](docs/images/tool-overlay.png) |
| Preview normal detail on brushes, painted terrain and models. | Click a surface to add ivy, signs or stains, place decals and blend shorelines. |

### Props, entities and prefabs

| [Models and bulk editing](docs/bulk-entities.md) | [Surface placement](docs/placement.md) |
| --- | --- |
| ![Six barrels replaced by flower barrels together](docs/images/bulk-entities.png) | ![Barrels and a crate aligned with a wooden ramp](docs/images/slope-placement.png) |
| Choose models, skins and bodygroups. [Play model sequences](docs/models.md#play-a-model-animation). | Place objects on floors, ceilings or picked surfaces. |

| [Magnetic snapping](docs/placement.md#magnetic-translation) | [Arrange with physics](docs/placement.md#arrange-with-physics) |
| --- | --- |
| ![A dragged brush corner pulled onto a neighbor's corner by magnetic capture](docs/images/magnetic-snapping.png) | ![A posed ragdoll beside crates, a stool and an oil drum after simulation](docs/images/physics-arrangement.png) |
| Capture visible brush, terrain and model vertices while moving. | Pose ragdolls, drop props and bake the results you choose. |

| [Point-entity gallery](docs/entity-gallery.md) | [Entity property guides](docs/entities.md#inspect-property-guides) |
| --- | --- |
| ![Real FGD light, player and prop examples before placement](docs/images/entity-gallery.png) | ![Path cylinders, a wire box and a spotlight cone beside a cottage](docs/images/entity-property-guides.png) |
| Preview loaded classes and place reviewed batches in one Undo step. | Inspect bound properties and linked endpoints beside brush and model geometry. |

| [Linked paths and trains](docs/path-authoring.md) | [Particle previews](docs/particles.md#preview-in-the-viewport) |
| --- | --- |
| ![A directed path loop with a node move handle](docs/images/linked-path-handles.png) | ![A ripple ring and a patch of froth in a lit basin](docs/images/particle-preview.jpg) |
| Edit path nodes, configure trains and duplicate linked assemblies. | Seek particle effects, moving attachments and compiled tint in the viewport. |

| [Prefab library](docs/prefabs.md) | [Assemblies](docs/instances.md) |
| --- | --- |
| ![One cottage prefab placed at three scales](docs/images/prefab-assemblies.png) | ![Two references to one arch use different baked light colors](docs/images/instance-light-colors.png) |
| Organize saved assemblies, replace their content and place scaled copies. | Edit shared assemblies and give each copy its own names, links and settings. |

| [Editable instances](docs/instances.md#collapse-references-into-editable-geometry) | [Portable VMFs](docs/portable-maps.md) |
| --- | --- |
| ![Editable brush arches after instance collapse](docs/images/collapsed-assembly.png) | ![Custom brick walls restored from one shared VMF](docs/images/portable-map-assets.png) |
| Convert all references or a selected subset into editable map objects. | Share one VMF with compressed custom assets that mount on Open. |

### Sky, water and mood

| [3D sky terrain](docs/sky.md#add-terrain-to-the-miniature) | [3D sky models and materials](docs/sky.md#add-fixed-models-to-the-miniature) |
| --- | --- |
| ![A miniature hill fills the sky behind foreground props](docs/images/miniature-terrain.png) | ![Glass panes and a grate reveal miniature crates and sky](docs/images/miniature-glass.png) |
| Preview whole terrain patches with their authored mapping and smooth normals. | Preview models, grates and glass with miniature camera fog. |

| [Water and slime](docs/water.md) | [Ropes](docs/ropes.md) |
| --- | --- |
| ![A compiled reflecting pool](docs/images/water-native.png) | ![Ropes hung between lantern-lit posts](docs/images/rope-placement.png) |
| Build reflecting pools, move water, float props and push players. | Hang ropes between walls and models and preview their motion, materials and world contact. |

| [Fog](docs/fog.md) | [Color correction](docs/color-correction.md) |
| --- | --- |
| ![The chapel hill without fog on the left and with fog on the right](docs/images/fog-comparison.png) | ![The chapel hill in its own colors on the left and through a warm color table on the right](docs/images/color-correction-comparison.png) |
| See the fog while you edit it, and play its transitions. | Look at the map through a color table and blend its weight. |

| [Switchable lights](docs/switchable-lights.md) | [Sun, sky and terrain](docs/compile-and-play.md#lighting) |
| --- | --- |
| ![One room in CS:S with its main lights on, and with only the red emergency lights](docs/images/switchable-lights.png) | ![A gravel yard at dusk in CS:S, half of it in the shadow of a wall](docs/images/dusk-yard.png) |
| Turn off the power and let the emergency lights take over. | Build soft daylight and bounced light into your map. |

### Finding your way around

| [Selection modes](docs/selection.md#choose-the-object-selection-unit) | [Visibility profiles](docs/working-region.md#saved-rule-profiles) |
| --- | --- |
| ![One child brush selected inside a brush entity](docs/images/solid-selection.png) | ![A saved Architecture profile showing detail owners](docs/images/visibility-profile.png) |
| Pick groups, whole objects or individual brushes inside entities. | Save queries that isolate the parts of a map you need. |

| [Reference images](docs/reference-images.md) | [Spatial guides](docs/measurements.md) |
| --- | --- |
| ![A blueprint reference plane standing behind the compound](docs/images/reference-images.png) | ![An oblique reference grid and rulers beside a cottage](docs/images/spatial-guides.png) |
| Trace PNG references with shared pose and display controls. | Attach rulers to surfaces and snap picks to 3D reference planes. |

| [Document tabs and workspaces](docs/open-documents.md) | [Content profiles](docs/content-profiles.md) |
| --- | --- |
| ![A lit chapel scene open beside a second map tab](docs/images/document-tabs.png) | ![The same map rendered with a mod material profile](docs/images/content-profile-mod.png) |
| Keep independent maps open and restore saved content, cameras and layouts. | Switch content per document and restore it when reopening maps. |

| [Content refresh](docs/textures.md#reload-mounted-content-and-definitions) | [Map comparison](docs/map-comparison.md) |
| --- | --- |
| ![Updated loose-file and VPK materials on the same panels](docs/images/asset-reload-after.png) | ![Changed objects selected after an external-map comparison](docs/images/external-map-comparison.png) |
| Watch for changes and refresh mounts, definitions and assets. | Compare stored objects and select or frame current matches. |

### Compile and inspect

| [Lighting preview](docs/lighting-preview.md) | [Baked lighting](docs/compile-and-play.md#lighting) |
| --- | --- |
| ![A crate and pillar cast shadows beside a green doorway](docs/images/lighting-shadows.png) | ![Red and blue translucent terrain casts colored baked shadows](docs/images/texture-shadows-colored.png) |
| Preview shadows and light patterns, then render the view in CS:S. | Bake LDR/HDR, colored shadows, emission and brush/prop bounces. |

| [Compiled terrain](docs/terrain.md#compile-split-borders) | [Baked surfaces](docs/baked-surfaces.md) |
| --- | --- |
| ![Terrain running in CS:S](docs/images/terrain-native.png) | ![Baked lighting on arches, terrain, stairs and wooden props](docs/images/baked-surfaces.png) |
| Compile connected terrain with lighting and collision. | View final baked surfaces and locate exact prop-lighting samples. |

| [Compiler visibility](docs/visibility.md) | [Prop leaf bounds](docs/baked-prop-vertices.md) |
| --- | --- |
| ![Complete PVS destination bounds in a three-room map](docs/images/visibility-pvs.png) | ![Complete native static-prop leaf bounds](docs/images/prop-leaf-bounds.png) |
| Inspect native leaves, portals and complete PVS/PAS bounds. | Show every compiled leaf bound assigned to a static prop. |

| [Final compiled details](docs/compiled-details.md) | [Radar overview](docs/compile-and-play.md#radar-overview) |
| --- | --- |
| ![Final details use baked HDR style colours](docs/images/compiled-detail-radiance.png) | ![An indoor map cutaway with corridors and raised steps](docs/images/radar-overview.png) |
| Preview final models and cards with baked LDR/HDR styles. | Generate and pack a CS:S minimap during compilation. |

Counter-Strike: Source and its assets are not included.
