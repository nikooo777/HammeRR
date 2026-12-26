[← Manual](README.md)

# Status

HammeRR supports brush-map authoring through the editor and MCP.
The integrated compiler is experimental. Editing, file operations, rendering, BSP publication and game launching support Linux and Windows. Engine physics, native reflection capture and headless stdio MCP require Linux. Sign in to Steam before you capture reflections.

Release tags use `vYYYY.M.PATCH`, such as `v2026.11.0`. The patch counter starts at zero each month.
Successful tag builds publish Linux and Windows x86_64 packages, SHA-256 checksums and a complete commit changelog. Windows executables use timestamped, self-signed signatures; Windows trust warnings can remain. See [download instructions](getting-started.md#download-a-build).

## Portable maps

**Works:** Import custom assets from a BSP or folders. Open mounts them from
the VMF. Save updates the package atomically. Export a plain VMF or a ZIP of
assets. Checks and sharing follow physics break models and ragdolls. Older
packages with complete DX9 base models can open without legacy mesh files.
Portable maps include water links and the detail assets used by brush materials.
An attached BSP is protected from build output across open documents.

**Not yet:** portable external instances, arbitrary dynamic resource discovery,
or automatic mounting by Hammer. See [Portable VMFs](portable-maps.md).

## Group completion

![Estimated implementation: 96.92% across 107 equally weighted capability groups](images/roadmap-progress.svg)

The bar averages the [per-group implementation estimates](progress.csv).
Each group has equal weight: a 10% implemented group contributes 0.1 of a complete group.
Scores reflect supported workflows and open gaps. Amber counts only the implemented part of partial groups; grey is unfinished scope.

Three groups use fixed workflow counts. Each complete workflow contributes
1 / total workflows to its group. Open workflows contribute zero.
Other partial-group scores remain estimates.

| Group | Complete | Total | Implemented |
| --- | ---: | ---: | ---: |
| G07 · Plane clipping | 21 | 21 | 100% |
| C05 · Displacements | 13 | 17 | 76.47% |
| P02 · Source material fidelity | 16 | 16 | 100% |

<details>
<summary>C05 · Displacement workflows</summary>

| ID | Workflow | State |
| --- | --- | --- |
| C05-01 | Compile world/detail power 2–4 terrain with its geometry, UVs and materials | Complete |
| C05-02 | Bake LDR/HDR terrain lightmaps | Complete |
| C05-03 | Compile terrain collision and surface properties | Complete |
| C05-04 | Connect reciprocal full-edge neighbors | Complete |
| C05-05 | Connect half-edge and mixed-power neighbors | Complete |
| C05-06 | Connect displaced corners | Complete |
| C05-07 | Preserve native LOD masks and snapped grid positions | Complete |
| C05-08 | Remove triangles and compile native-patch holes | Complete |
| C05-09 | Clip and carve terrain with retained fields and neighbor checks | Complete |
| C05-10 | Share border shading across parent/child and mixed-density terrain | Complete |
| C05-11 | Choose authored or native client normals for baked lighting | Complete |
| C05-12 | Preview authored LDR/HDR lighting on plain two-base terrain | Complete |
| C05-13 | Preview normal maps on single-base terrain | Complete |
| C05-14 | Match native bumped terrain shader selection | Open |
| C05-15 | Match native VRAD receiver and bump-basis conversion | Open |
| C05-16 | Qualify broader native player-hull contact behavior | Open |
| C05-17 | Qualify rendered terrain lighting agreement | Open |

Workflows use the supported geometry, material and resource limits in
[Terrain](terrain.md). Native displacement grids remain world-owned.

</details>

<details>
<summary>P02 · Material preview workflows</summary>

| ID | Workflow | State |
| --- | --- | --- |
| P02-01 | Display supported static base textures | Complete |
| P02-02 | Display alpha-tested cutouts | Complete |
| P02-03 | Display static translucent materials | Complete |
| P02-04 | Display painted two-base terrain blends | Complete |
| P02-05 | Preview tangent-space normal maps on flat brushes | Complete |
| P02-06 | Preview tangent-space normal maps on single-base terrain | Complete |
| P02-07 | Preview two-base terrain normal maps | Complete |
| P02-08 | Preview model normal maps | Complete |
| P02-09 | Preview specular material response | Complete |
| P02-10 | Preview named static environment reflections | Complete |
| P02-11 | Preview material emission | Complete |
| P02-12 | Preview fixed base frames and looping AnimatedTexture | Complete |
| P02-13 | Preview static above-water reflection and refraction | Complete |
| P02-14 | Preview detail texture layers | Complete |
| P02-15 | Preview SSBump and linear half-float normals | Complete |
| P02-16 | Preview extended material texture transforms | Complete |

Completed workflows retain the limits in [Materials](textures.md) and
[Normal maps](normal-maps.md). They do not establish full native shader parity.

</details>

## Editor

| Area | Works | Not yet / limits |
| --- | --- | --- |
| [Arrange with physics](placement.md#arrange-with-physics) | Pose a prop or ragdoll with joint corrections, simulate selected objects and bake chosen results in one Undo step. | Unit scale, no parents, selected supports only. Ragdolls with joint friction must stay fixed during simulation. No limb self-contact. |
| [MCP](mcp.md) | Live desktop and private headless sessions; shared editing, rendering and builds. Explicit empty edit targets and unknown compile/run argument names reject. Object bounds identify their source; repeated reflection warnings share a group. | Select a document explicitly when two maps are open. |
| [Documents](open-documents.md) | Two persistent tabs, silent selection, explicit saved workspace restoration, reviewed Quit all, named Close blockers and per-map Save results. | Two live maps; workspace saving needs clean named sources and valid content. Restoration opens current files at saved paths. |
| [Content profiles](content-profiles.md) | Up to 32 profiles with checked mounts, FGD, build and game paths. Asset reads report broken links and ambiguous case matches. Apply validates each document before switching. Detached mods use the selected CS:S root for native physics. | Installed CS:S client required. Profiles do not relocate external assets. |
| [Changed content](textures.md#reload-mounted-content-and-definitions) | Explicit current-mount and FGD refresh with dependent cache invalidation, atomic failure retention and optional native change watching. | Changes require explicit Reload content. Watch coverage/errors remain visible; running games require stop/restart. |
| [Workspace layout](workspace-layout.md) | Save dock, Agent feed, [asset panel](asset-panel.md) and tool-rail visibility and preferred sizes; save 13 [preview defaults](preview-defaults.md), including surface view. Shared live changes and explicit Save/Apply/Reload/Reset. | Preferred sizes fit the window; window placement stays with the operating system. |
| [Coordinated views](basics.md#coordinated-views) | Single, two-column, two-row and four-pane layouts; independent cameras, shared selection/editing, linked orthographic navigation and Frame all views. | Session-local configuration; four panes and 16,777,216 physical canvas pixels. |
| [VMF and recovery](map-tools.md) | Preserved imported fields, draft protection on New, Open and recovery, checked Open/Save, plane-defined brush geometry and retained editor vertex caches, selected-camera validation, bounded VPK mounting, recovery snapshots and map checks. | Unsupported external-editor extensions; general automatic repairs. |
| [BSP limits](compile-and-play.md#bsp-limits) | Visible source counts include instances. Compilation checks collision, brush models, texture records and area limits. | Runtime entity use depends on the game. |
| [Spawn clearance](map-tools.md#spawn-clearance) | Standing hulls, player clips, world and detail brushes, open doors and their brush children, terrain after LOD snapping, static, dynamic and physics props. Includes visible instances. | Other parents, bone followers, later motion and runtime placement. |
| [Asset dependencies](map-tools.md#asset-dependencies) | Mounted materials, models, sky faces, sprites, smoke frames, particles, ropes, detail scripts, sound cues and nested soundscapes. Child issues identify the source VMF and parent helper. | Runtime scripts and playback. |
| [CS:S objectives](map-tools.md#css-objectives) | Trigger brushes, buy teams, hostage rescue pairs, bomb mounts and radar position limits. | Runtime team changes, navigation labels and playability. |
| [Design notes](map-tools.md#design-notes) | Bounded map, object and region notes; shared drafts, source-change status, Undo and checked segmented VMF storage retained by the Hammer++ format. | Other editors must retain all segments. External compilers can emit the storage keys. |
| [Recent maps](recent-maps.md) | Frozen content/FGD/build/launch context, guarded background reopen, cancellation, link checks and explicit relocation with preserved source routes. | Assets do not move with the map. Old records retain compatible legacy build context. |
| [History](history.md) | Shared Undo/Redo, document-bound navigation and change summaries. | Persistent history and full property diffs. |
| [External map comparison](map-comparison.md) | Bounded authored world-brush/whole-entity comparison by stored IDs, categorized pages and complete filtered current selection/framing. | No merge, map-settings comparison, recursive-instance expansion or geometric-equivalence claim. |
| [Selection](selection.md) | Groups/Objects/Solids, owner-preserving child-brush edits, type filters, independent tint/outlines and complete selection bounds, startup defaults, named profiles, overlap cycling, area, volume and paint selection. | Whole-object commands require complete brush owners. |
| [Working region](working-region.md) | Temporary boxes, camera-following, draw distance and shared object-query rules for display and picking; one Clear restores the view. | Whole owners; unresolved spatial bounds stay visible. Authored query rules suppress native compiled layers. |
| [Keyboard shortcuts](keyboard-shortcuts.md) | 36 commands, including file/clipboard and physical-key defaults for movement and framing; logical/physical keys, Ctrl/Shift/Alt/Meta, two-stroke sequences and shared MCP resolution/navigation. | Two slots per command; camera directions use one stroke. Focused controls and the operating system may consume combinations. |
| [Brushes](brushes.md) | Shapes, checked block creation/import, handles, exact transforms, grid snapping, fixed/attached pivots, terrain mirror/shear and supported point-placement transforms. | Unknown point semantics and unrepresentable model/instance deformation; general surface interpolation. |
| [Brush tools](brush-tools.md) | Hollow ordinary brushes; carve brushes and terrain with retained convex cutters; clip flat, curved, folded and overhanging terrain. Shared previews preserve qualified native geometry, UVs, paint, labels, unchanged neighbors and the material’s detail scatter type. | One terrain face per world/detail brush. Native representation, topology and work limits apply. Terrain cutters, terrain hollowing and concave merging remain unsupported. Unrepresentable fields or unauthorized neighbor changes refuse. |
| [Components](components.md) | Move, rotate, scale, weld, split and ridges; free face cuts with interior endpoints and crossings, saved triangle plans, explicit piece UV axes, convex materialization and supported cubemap/order remapping. | Terrain cuts, holes, nonmanifold topology and other face-binding remaps. |
| [Materials](textures.md) | Grouped browsing with search after typing pauses, prefix/regex and resolved-shader filters, actual second blend-image inspection, plain self-illumination, winning-source filters, maps-path exclusion, favorites, mapping, relative face rotation, [random texture offsets](textures.md#vary-texture-offsets), painting, wrapping, replacement, saved named atlas regions, automatic face-island packing, padded image fitting with coplanar continuity, face lighting, [animated texture playback](textures.md#preview-animated-base-textures), checked native texture mip chains and located projection errors. | Full native shader preview. |
| [Normal maps](normal-maps.md) | Flat brushes, curved world/detail terrain with painted blends, and supported static or reference-pose models. | Special encodings and unsupported material effects. |
| [Lighting preview](lighting-preview.md) | Unshadowed LDR/HDR point, spot, sun and optional constant sky ambient on supported opaque brush, terrain and model surfaces. | Baked emission, shadows, sky visibility, bounce, styles, native exposure adaptation and brightness match. |
| [HDR scene display](fog.md#use-hdr-scene-display) | One manual scene exposure for enabled lighting, sky and fog, with linear fog and translucency before the editor's Reinhard display curve. Shared UI/MCP settings and temporary render overrides. | Perspective Textured panes only; other panes retain component exposures. Missing content, excessive radiance and GPU limits report errors. No native adaptation or pixel parity. |
| [Color correction](color-correction.md) | One explicit Source RGB8 `.raw` LUT, shared enable/weight controls and complete viewport display-color preview. | Native HDR, tone mapping, entities/volumes and multiple-LUT composition. |
| [Terrain](terrain.md) | Native grid-attached UVs, creation, exact XYZ/Z vertex batches, height CSV import, sculpting, blending, masks, handles, resizing, sewing and subdivision through coherent full/full and whole/half chains with checked work limits. Carve openings or remove selected triangles through native patches, with shared Preview/Apply/Cancel and Undo. | Triangle removal retiles whole retained cells within 128 patches; small holes in larger grids can exceed the limit. General fractional joins. |
| [Bulk entity workflows](bulk-entities.md) | Captured class/model/sound/effect choices, source-qualified connection batches, simultaneous names, shared names and reference swaps, and whole brush entities to world; shared plans and one-step Undo. | 64 entities per ordinary batch; 256 per rename. Changed sources, incompatible members and unsupported bindings refuse without partial writes. |
| [Entities](entities.md) | Typed properties, stale selection checks for Inspector edits, spotlight guides that use compiler rules, exact/substring class selection, user/map color palettes, static FGD box/radius/line/cylinder and typed-coordinate guides, extended catalogs with sourced automatic visibility groups and optional material-directory exclusions, connections, directed I/O canvas, shared layouts, caller/activator lookup scenarios, prepared-instance graphs and connected selection/framing, batch edits, safe rename and shared names. | Runtime I/O simulation; unsupported child preparation. Canvas limits: 512 nodes/2,048 relationships. |
| [Linked paths](path-authoring.md) | Ordered corner/track chains, class and loop conversion, move handles, brush-train setup and reference-safe assembly duplication. | Simple unparented paths; zero-angle brush trains. |
| [Reference images](reference-images.md) | Editor-only PNG planes with pose, opacity, flips, per-projection display, guarded reload and Undo. | Static PNG; external source files. |
| [Helper display](selection-presentation.md) | Independent authored-model, sprite, FGD-resource and helper controls; declared lines and typed property guides alongside brush/model geometry; complete mixed-selection counts and bounds. | Editor-only visual guides retain source-object picking/framing bounds. Runtime effects remain unavailable. |
| [Magnetic movement](placement.md#magnetic-translation) | Pointer Move capture to visible brush, terrain and model vertices; individual child-brush support. | Explicit flat-brush source corner; bounded world-unit radius and first-visible target. |
| [Point-entity gallery](entity-gallery.md) | Paged FGD point classes, actual helper/icon/model examples and reviewed bulk placement with one Undo step. | 1–32 distinct loaded classes per preview; static/reference-pose visual support and mounted asset limits. |
| [Models](models.md) | Source filters, mesh, skin and bodygroup choices, reference poses, [single poses and weighted skeletal playback](models.md#play-a-model-animation), bone masks, named pose controls, fixed and timed blends, [sequence changes](models.md#preview-a-sequence-change), snap sequences, automatic aim layers, Default Animation, scale, tint, [opacity, timed FX, Distort, Hologram and Explode](models.md#sample-render-fx), [attachment placement and parenting](models.md#place-or-parent-a-child), including mounted model attachments. | Model warps need one rigid root. Overlapping fades, procedural animation outside manual ragdoll poses, live pose controllers and child-prop motion. |
| [Resource previews](sprite-guides.md) | Sprite spawn visibility, [frame playback](sprite-guides.md#play-an-animated-sprite), [glow occlusion](sprite-guides.md#preview-a-glow), tint, opacity, additive blending, timed FX and HDR scale, [rope placement between surfaces and fixed models, playback, static textures, fixed anchors, world contact and pose-aware bounds](ropes.md), [world fog with radial distance, directional colors, an explicit official-map initial rule, fixed point-parent angles, mixed controller inputs and interrupted player switches, explicit authored fog-trigger touches, prepared underwater context and recorded radial setup history](fog.md), and [LDR/HDR backgrounds and 3D skies with independent static camera fog, whole terrain patches, fixed static props, flat alpha surfaces and guarded consumed asset sources](sky.md). | Complete native effects; runtime sky-camera history, automatic native render-pass history, automatic volume selection, camera/physics trigger contacts, general game I/O and live game-map context. |
| [Particles](particles.md) | Mounted and packaged map manifests, water, fire, dust, two-track smoke, bubbles, impact droplets and embers. Includes timed branches, animated attachment chains, rotators and trains. Compiled tint uses map-start styles, settled dynamic lights and regular terrain shadows. | Broader operators and sheets, gameplay light changes and rays that can hit unsupported terrain. |
| [Sounds](sounds.md) | File/script browsing, short audition and atomic multi-entity assignment with source guards, common-field selection and explicit diagnostics. | Game mixing, soundscapes and sentence synthesis. |
| [Organization](layers.md) | Groups, native layers, automatic kind/class categories, current exclusions, map-local saved query profiles, prefabs, notes and saved views. | Prefab assets stay external. |
| [Clipboard](clipboard.md) | Whole-object Copy/Cut/Paste with reviewed XYZ offset, rotation, positive scale and custom pivot; groups, layers, notes and saved face partitions transfer. Shared UI/MCP and one-step Apply Undo. | Stale/opaque partitions and unrepresentable texture plans reject. MDL models require uniform scale; static/detail resizing is unsupported. Hammer/Hammer++ handoff uses VMF files. |
| [Prefab library](prefabs.md) | Portable assemblies, byte-checked content replacement and placement, explicit restart after preview loss, persistent categories/tags, filtered preview pages and brush/point/model-aware scaling. | Dynamic MDL models require uniform scale. Native static/detail models keep unit scale; assets stay external. |
| [Repeated placement](repeated-placement.md) | World/source-local arrays, brush/point/model-aware scale, configurable names and internal/external links, and seeded area-weighted scatter on authored brush/terrain faces. Shared preview, Apply/Cancel and one-step Undo. | Uniform factors for MDL models; static/detail model resizing is unsupported. No overlap avoidance, physics settling, model/instance targets or live surface attachment. |
| [Transform pivots](brushes.md#attach-the-pivot-to-a-vertex) | Fixed, picked and grid-snapped pivots; live point-origin/local-frame and brush, terrain or model vertex anchors; explicit array pivot sources and reusable applied settings. | Session-local bindings; topology, grid, model-body or asset-context changes can require rebinding. Arbitrary surface-point interpolation, parenting and animated/deformed mesh anchors are unavailable. |
| [Spatial guides](measurements.md) | Saved rulers with brush/terrain and origin/local entity attachments; configurable 3D reference planes and plane-coordinate snapping. | Surface topology changes can require rebinding. Model surface anchors, parenting and animated bones. |
| [Instances](instance-authoring.md) | Extract nested references with groups, layers, notes and local pivots. [Edit shared objects](instance-contents.md#edit-a-child-in-the-parent) and name scopes from the parent. [Set parameters](instance-authoring.md#set-values-for-one-placement) for materials, props, lights and sprites. Place [dynamic and physics props](instances.md#runtime-props-per-reference) and preview one water pool across the assembly. Choose a [spotlight target](instances.md#aim-a-child-spotlight) or [prop lighting origin](instances.md#static-props-per-reference) for each copy. Preview textured brushes, terrain joins, overlays, props, lights, [sprites](instance-contents.md#show-child-sprites), [point markers](instance-contents.md#show-markers) and visibility helpers. Set [entity values](instances.md#entity-values-per-reference) per placement. | Whole fields only. Type hints supply no defaults. |

## Compiler

| Area | Works | Not yet / limits |
| --- | --- | --- |
| [Build recipes](build-recipes.md) | Saved settings, lighting-first or physics-first postprocessing, explicit skipped passes, captured job plans and requested sky-asset validation before postprocessing. | Geometry/VIS preparation and final packing, reflection capture and publication retain their dependency order. External commands and arbitrary stage ordering are unavailable. |
| [World and visibility](compile-and-play.md) | Structural/detail geometry, removal of whole internal caps by exact matching or axial rectangle containment between supported opaque detail brushes, GRATE materials, native clip/pass-bullets precedence, Fast and Detailed visibility, hints, narrow openings in leak checks and visibility, located split failures and visibility work/input counts. | Each cap needs one original brush side. No general detail-brush union or partial-cap splitting. General unsupported portal/model combinations. |
| [Build diagnostics](compile-and-play.md#frame-a-build-diagnostic) | Structured messages, a copyable full report and recorded world-position framing through UI/MCP. | Latest finished job, first 100 rows and certified world positions only. Invalid, absent and unclassified coordinates remain unavailable; recorded positions do not resolve current authored objects. |
| [Radar overview](compile-and-play.md#radar-overview) | Automatic or fixed-height cutaway from compiled world and terrain, with CS:S assets packed into the BSP. | One layer. Brush entities and models are omitted. |
| [Visibility inspection](visibility.md) | Owned world-leaf/cluster joins with native area and liquid-region IDs, original portal rings, native PVS/PAS pages, stored source clusters for native point/spot/surface lights, world-position/Perspective-camera lookup, framing, selected guides and complete bounded PVS/PAS destination bounds. | Potential visibility does not show native light winners, falloff, ray occlusion or exact finite-area visibility. Declared f32 classification has no engine boundary bit-parity claim; destination guides cap at 512 leaves and native bounds are not exact cells; no compiled-cell picking or PRT import; freshness guards consumed compiler inputs, not a complete runtime material closure. |
| [Lighting](compile-and-play.md#lighting) | LDR/HDR lights, sun/sky, styles, probes, directional maps and up to four bounces. [Uniform or texture-driven area emitters](material-emission.md) support stationary brush models. Exact emission uses original opaque, cutout and scalar/RGB coverage with native axial and bounded rational oblique kernels. Opt-in native centroid emission and reflected stationary brush/static-prop sources. | Production prop texel lightmaps, switched indirect/model ambient and HDR reflection precision/repeatability. Moving, parented or unrequested brush emitters, terrain/MDL emitters and general shader transport. Exact source, material, hull and topology admission and numeric/resource caps apply. Native centroid records remain point approximations. Direct and bounced light share the configured search and shading work cap; exceeding it stops publication. |
| [Material lighting](compile-and-play.md#normal-map-lighting) | Checked normal maps, albedo, reflectivity and [cutout or partial-transparency texture shadows](brush-texture-shadows.md), including opt-in [colored transport](brush-texture-shadows.md#colored-texture-shadows), for world/detail brushes, terrain and eligible stationary root/child brush models, with shared direct/indirect coverage, covered planar boundary samples, certified occlusion at buried opaque contacts, bounded directional clearance at exposed contacts and strict original-material/Patch admission. | Self shadows need a lit receiver in the same model. Invalid covered geometry and exhausted origin searches remain build errors. Alpha modulation, blend shaders, animated effects, ambiguous materials, physical absorption and native VRAD parity are unsupported. |
| [Physics](physics.md) | Engine world, terrain and supported brush-model collision, contact materials and derived mass. Builds track consumed surface definitions. | Custom density and broader moving-body behavior. |
| [Brush entities](compile-and-play.md#brush-entities-and-pivots) | Checked pivots, initial rotation, moving models and attached lightmaps. | General parenting, arbitrary model classes and initial poses. |
| [Terrain](terrain.md) | Full/half neighbors with reciprocal stored-coordinate near-edge matching, displaced-corner links, shared compiled/viewport LOD and interpolated edge/corner border shading, lighting, collision, native-patch openings and opt-in base-texture alpha shadows. Shading retains the graph approved before LOD snapping. Choose authored smoothing or native client normal inputs for unbumped terrain lighting. | Order-dependent near-half matches refuse. Exact topology edits need matching native contacts. Painted-alpha opacity remains unsupported. Predictive arithmetic does not establish the observed game's generation-time FP state or shader/VRAD parity. Native displacement grids stay world-owned; moving brush entities need other geometry. Hard/Angle choices affect HammeRR previews and Authored smoothing builds. The checked CS:S Linux client uses fixed runtime smoothing. Native mode rejects Fullbright, bumped terrain and unsupported kernel inputs without fallback; VRAD sampling and pixel parity remain unclaimed. Native representation and work limits apply. |
| [Water and slime](water.md) | Flat structural-world pools, inward surfaces, depth, fluid physics, current and damping for structural pools, and static liquid asset packing. Use up to two stationary `func_water_analog` or `func_water` boxes across the map and its [instances](instances.md#include-an-invisible-water-box). Region cuts keep the pivot and original water level. | Sloped or detail/model liquids, per-pool controls and moving rendered water. Generated Water envmaps require explicit surface-root declarations and named/static bottom and overlay graphs. Slime requires supported static materials and matched named or generated LDR/HDR envmaps; other dynamic effects and extra resources remain unsupported. |
| [Static props](static-props.md) | Per-mesh convex hulls for leaf membership, collision choices, shadows, opt-in [exact byte-coverage emission shadows](static-props.md#cast-exact-emission-shadows) from body 0, LOD 0 and the selected skin, ambient/vertex lighting, a static style-0 VHV base alongside supported runtime point/spot styles, opt-in root-LOD reflected sources, and nested material edits. Packing and baked vertex lighting support two-sided foliage cutouts and authored alpha thresholds. Builds track consumed shadow assets even when packing and vertex lighting are off. | Exact opaque prop shadows require plain VertexLitGeneric or supported Patch chains; cutout and fractional scalar/RGB transmission reuse the supported static sampler and original model texture-shadow request, with unchanged geometry/resource limits and explicit coplanar refusals. Switched indirect ambient, animated VHV, per-texel prop lightmaps and general materials/bodygroups. |
| [Detail props](material-detail-scattering.md) | Models, cards, cross/tri shapes, rectangular atlases, dictionary editing and tint inheritance. Scatter uses retained side area after [regional terrain cuts](compile-regions.md). The [compiled preview](compiled-details.md) supports camera-facing models, card mirroring, three model blend modes, up to four settled lights, explicit spot falloff and light order, controller fade, fixed or seeded sway and single-player avoidance. | Preview inputs cannot predict live light or player state, the game's random sequence or automatic exposure. |
| [Reflections](reflections.md) | Private LDR or paired LDR/HDR captures on supported Linux builds, including 27426680, at 128×128 by default or up to 256×256, progress across all selected channels, verified packing, [baked surface reflections](reflections.md#preview-a-capture), root-face bindings with assembled sample choices, enabled child cutout casters, native physics/dynamic props, sprites, ropes and used final detail assets guarded from their original sources. | Recursive reflection bounces and unsupported capture scenes. Included model references, external animation files, local animation events and authored scripts. Detail capture requires supported static model materials and the atlas used by emitted cards/shapes. |
| [Overlays](overlays.md) | Coplanar, joined and sculpted terrain fitting; projected texture preview; binding updates after cuts; native decals and authored or imported water transitions. | Complex preview shaders, preview fades and child overlay display. Decals project in CS:S. Brush-model overlays require client support. |
| [Assemblies](instances.md) | Checked transforms, stationary brush models, [automatic names and nested name bindings](instances.md#names-and-parameters), light bindings, [static](instances.md#static-props-per-reference) and [runtime props](instances.md#runtime-props-per-reference); collapse all visible references or any selected subset across the compiled child catalog. Shared review, retained order and placement through Save/Open and nested reuse, source guards and one-step Undo. | Unsupported runtime entities, hidden child contents, unpreservable metadata, scripting and general target lookup. Other compilers may ignore HammeRR ordering and placement metadata. |
| [Visibility helpers](occluders.md) | Coplanar multi-opening portals, independent touching controls, portal windows with matching unparented initial model rotations, source/native-certified global occluder boundaries with oblique contacts, checked shallow overlaps and preserved control records, and multi-brush visibility-cluster unions across dry, wet and portal leaves and areas. | 191 portal keys; 32 corners per native fragment. Unrepresentable occluder conversion, uncertain membership, overlapping or serial portal controls, noncoplanar interfaces under one key, native reflected-view clipping, runtime model movement and dynamic child control. |
| [Baked surfaces](baked-surfaces.md) | Final world/detail, terrain and initial-pose brush-model geometry with supported plain cutout/translucent materials; optional static-prop vertex lighting with exact skins, hardware LODs and cutouts, prepared sample positions/colors, point framing and normal guides; LDR/HDR, exposure, mode-0 detail layers and unmasked cubemaps; display alongside final details, with explicit capacity refusal and bounded failure recovery. | Prop lightmaps, runtime poses, animated effects, intersecting translucent-batch ordering, native adaptation and exact game appearance. |
| [Inspection](baked-lightmaps.md) | Owned face lightmaps, prop vertex bytes and native lights with captured point/spot, sun/sky, emitting-face/material and prop sources, including exact instance routes; [frame current light origins and surface centroids](compiled-lights.md), select a root source face/entity or containing reference, frame compiled faces and [native prop origins](baked-prop-vertices.md), and show complete native prop leaf bounds. | Surface lights remain centroid point approximations; directional sky has no frameable native point. Ambiguous or unavailable metadata stays explicit. Unreportable paths show stale provenance; routes describe captured sources only. |
| [Publication](compile-regions.md) | Linux/Windows output writes and private game launch. Save up to 64 regions. Build up to eight together. The compiler checks the exact seal and open space for every box. Cut joined floors, ramps, walls and ceilings in maps and instances. Keep rows of whole neighbors and joins between different powers. Keep up to eight rectangles per terrain brush. Cut L-shaped terrain and stepped pools. Keep overlays across seams and reflection bindings on cut terrain and pools. Submerged cuts keep the original water level. Builds track used materials and support cancellation. | Cuts through terrain thickness or the top of stationary invisible water. Windows engine physics and native reflection capture. |

Unsupported input and exceeded resource budgets fail explicitly.
A failed build preserves the previous published output.

<!-- page-nav -->

---

[← Visibility clusters](visclusters.md) · [Manual](README.md)
