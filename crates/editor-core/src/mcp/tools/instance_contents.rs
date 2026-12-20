use super::super::*;
use crate::session::instance_contents::{ChildChange, Request};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
enum ContentsToken {
    Number(u64),
    Text(String),
}

impl ContentsToken {
    fn value(self) -> Result<u64, String> {
        match self {
            Self::Number(value) => Ok(value),
            Self::Text(value) => parse_token(&value),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum SourceAction {
    Objects,
    Preview,
    Save,
    Discard,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceSourceArgs {
    action: SourceAction,
    /// Token from the latest instance contents. Preview returns a new token for Save or Discard.
    token: ContentsToken,
    /// Exact path from stats.dependencies. Required for Objects and Preview.
    file: Option<String>,
    /// Objects only. Pages contain up to 64 eligible child objects.
    offset: Option<usize>,
    /// Preview only. Use child-local solid: or entity: IDs.
    ids: Option<Vec<String>>,
    change: Option<ChildChange>,
    background: Option<bool>,
}

impl EditorServer {
    fn run_instance_refresh(&self, request: Request, background: bool) -> Result<Value, String> {
        let token = request.token();
        if background {
            let shared = self.session.clone();
            let spawned = std::thread::Builder::new()
                .name("instance-contents".into())
                .spawn(self.worker(move || {
                    let result = request.run();
                    let _ = lock(&shared).finish_instance_contents_refresh(Actor::Agent, result);
                }));
            if let Err(error) = spawned {
                return self.session().fail_instance_contents_refresh(
                    Actor::Agent,
                    token,
                    format!("Could not start instance refresh: {error}"),
                );
            }
            Ok(json!({"token":token.to_string(),"background":true}))
        } else {
            let result = request.run();
            self.session()
                .finish_instance_contents_refresh(Actor::Agent, result)
        }
    }
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectInstanceContentsArgs {
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstanceContentsAction {
    Refresh,
    Cancel,
    Clear,
    Frame,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceContentsArgs {
    action: InstanceContentsAction,
    token: Option<ContentsToken>,
    ids: Option<Vec<String>>,
    aspect: Option<f32>,
    background: Option<bool>,
}

#[tool_router(router = instance_contents_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Inspect the explicitly refreshed nested func_instance world/detail reference layer, including real displaced power 2–4 terrain and counts for strictly admitted unnamed point/spot lights with built-in appearances, through four helper levels without loading child bytes or initializing graphics. Static unnamed unparented child env_fog_controller entities support literal nonblend/nonradial LDR fog, use_angles and transition time zero, neutral HDR/zoom gains and no names, I/O or DX/Master flags. Their transformed origins use ordinary root region/flood rules and multiple controllers retain ordinary entity order; stats.instances.fog_controllers counts before regions. Parent reference fog, icons, bounds, picking and framing are unavailable. Valid version-1 editor-only atlas catalogs may stay in child files, including preserved opaque catalog extensions; catalog metadata is not expanded or emitted, and original child bytes remain in source custody. Unknown top-level child metadata still rejects. Reports disabled/empty/not_loaded/loading/ready/stale/cancelled/failed/context_suppressed/model_unavailable, requested/displayed availability, owner-only bounds/transforms, root-relative references, root owner versus leaf source provenance, saved-parent source and transitive child identities, bounded diagnostics and CPU/GPU limits. Terrain bounds and root-helper picking use the displaced mesh. Terrain face_provenance rows add terrain:true, power, vertices and displayed triangles beside root owner, true leaf file and original brush/side IDs. Optional stats.terrain_patches and terrain_vertices omit zero counts and describe generated patches and authored grid vertices before neighbor LOD adjustments. Optional stats.point_lights and spot_lights omit zero values and count expansion before compile-region filtering. Child vrad_brush_cast_shadows:1 explicitly requests opaque stationary global shadows at Compile; Refresh remains source-only and does not certify materials or baked casting. Optional stats.brush_models counts whole visible unnamed unparented brush models before regions and omits zero. These include stationary func_water and func_water_analog boxes with explicit pivots and upright references at 90-degree yaw increments. Child func_brush models require checked finite Source initial angles, neutral installed-FGD defaults and checked convex source solids. Nonzero initial poses are baked into private stationary body geometry before helper transforms; emitted angles are zero. Compile requires a finite explicit origin or one visible resolved origin volume with remaining ordinary body geometry; a volume overrides a valid explicit origin and is consumed before transforms. Present malformed/out-of-bounds origins still reject. brush_model_preview reports unavailable geometry/icons/bounds/picking/framing, preparation:deferred and deferred_checks for effective_pivot, initial_pose, model_local_bounds, materials and native_compilation. brush_model_preview.consumed_origin_brushes is null, explicitly unknown; reference stats omit this unresolved count, while compiled stats.instances.consumed_origin_brushes counts consumed volumes per expanded occurrence before regions and omits zero. These entities add no detail or reference geometry. Refresh remains material-free: it checks canonical properties and source/intermediate geometry/UV/world bounds, but cannot determine the effective pivot, consumed volume or final local bounds, even when an explicit origin exists. Helper-only models retain dependencies/counts with null bounds and Frame refusal; mixed world/detail preview is unchanged. Optional stats.static_props uses the same pre-region count policy. Strict child prop_static supports ordinary solid0/2/6 and absent/default6. Refresh validates header-independent fade/DX options without reading MDL/VVD/VTX/PHY assets or certifying runtime visibility. Refresh and inspection leave model assets unread. A model-only refresh can be source-ready with static_prop_preview.state=not_loaded, available:false and null owner bounds until display, picking or framing prepares its model geometry. Those operations lazily load admitted child meshes through the same shared model cache, selected skins and model rendering path as root props, including repeated and nested poses. Picking selects only the outer root reference; framing uses combined posed model and brush/terrain bounds. static_prop_preview reports not_loaded/ready/unavailable, bounded rows with original child IDs and full occurrence routes, selected skins, posed bounds and shared resource limits. A model read, pose or budget failure reports model_unavailable and hides the complete reference layer; root helper markers can remain, with source readiness separate from display success. Hidden child content is omitted; editor visibility filters select whole root owners and working regions test combined content bounds. Child models do not receive authored-lighting preview or simulate animation, collision, runtime fade or DX restrictions. Reload models and Reload material assets refresh the shared assets. Optional stats.player_spawns counts expanded canonical info_player_terrorist/info_player_counterterrorist children before compile-region filtering and omits zero. player_spawn_preview returns available:false with an explicit reason: no child spawn models/icons, bounds, picking or framing are available. Spawn-only references can be ready with checked identities/counts, available:false, zero geometry and null owner bounds. No player model assets are loaded. An unnamed child light_spot may target one canonical visible info_target in its immediate child, using exact local spelling. Endpoint targetname and lamp target use the same instance name rules as lighting origins. Missing, duplicate, external, coincident or colliding targets stop compilation before region filtering. Original endpoints and every intermediate position/direction use shared ordinary validation. spotlight_targets counts endpoints before regions; spotlight_target_preview explicitly reports unavailable target geometry, bounds, picking, framing and child targeting. Ordinary origin-based regions apply; a retained lit lamp without its endpoint fails rather than inventing a direction. Child light_environment supports an unnamed static global sun/sky source with normal FGD defaults and preserved scalar casing, including _AmbientScaleHDR and SunSpreadAngle. Required origin and every transformed position are finite/compile-bounded; optional finite angles defaults to zero and retains existing angular semantics. Explicit pitch is in [-90,90], angle is absent/zero, and pitch0 requires angles.x0. Both LDR/HDR sun/ambient/sentinel/scale/spread fields validate even in Fullbright through the ordinary compiler parser; no viewport radiance-headroom rule is added. Names/references/patterns must be absent or exactly empty, style/defaultstyle/spawnflags zero; brushes/I/O/opaque blocks/unknown fields/duplicates reject. Optional omit-zero stats.environment_lights counts visible expanded child helpers before regions, distinct from point/spot counts and native SKY/SKY_AMBIENT records. Existing static_light_preview returns available:false with the shared explicit sun/sky illumination/icon/bounds/picking/framing reason when environment count is positive; the point/spot-only reason is unchanged. Light-only references can be ready with identities/counts, zero geometry/null bounds and ordinary camera-preserving Frame refusal. Mixed brush display/bounds/picking/Frame and root drafts stay unchanged. Open the child normally for existing create_entity/set_entity_properties/save/reference operations. One retained baked global source covers root and children; regions retain it independently of marker, repeated/root+child suns fail the existing bake rule, and Fullbright keeps its no-bake semantics with no new eager cap. Parent world sky/material settings stay authoritative; no child illumination, new tool or setting. Child info_overlay helpers admit unnamed projections with 1–64 positive distinct direct visible world/func_detail side IDs from that same occurrence: ordinary sides on brushes without terrain or actual displacement-bearing sides at powers 2–4. Mixed ordinary/terrain target lists retain authored order. Non-displaced terrain cage sides, runtime-model/helper/foreign targets and child transitions reject; authored and rewritten side lists each fit 512 bytes. Keys retain the normal shared writer casing, including BasisOrigin/BasisNormal/BasisU/BasisV, RenderOrder and StartU/EndU/StartV/EndV. Optional angles/angle must be zero, spawnflags/mindxlevel/maxdxlevel integer0, and names/references absent or exactly empty (whitespace rejects). I/O, opaque blocks, unknown keys and duplicate case aliases reject. Optional omit-zero stats.overlays counts expanded visible child helpers before compile-region filtering, separately from emitted root/child overlays and surface references. overlay_preview returns available:false with the shared reason: child projections/icons and overlay-specific bounds, picking, framing and editing drafts are unavailable. The actual target brush mesh, owner bounds/picking and overall Frame behavior remain unchanged; the count never suppresses physical reference geometry or root-face overlay drafts. Refresh checks the admitted projection frame and direct local source targets; retained/emitting targets, materials, CSG and global limits remain compiler checks. Open the child as a normal map to use existing overlay operations. For terrain, preview/review/apply on an ordinary world quad first, then create/sculpt terrain on that stable side, optionally tie its brush to func_detail, save/reopen and refresh its parent. Direct terrain fitting, refit, rebind and corners accept one isolated planar displacement with straight quad borders, disjoint terrain base bounds and no visible instances; underlying displaced geometry/bounds/picking/Frame stay available. Cubemap manual targets still exclude every side of terrain-bearing solids. Child func_occluder helpers preserve 1–16 visible ordinary convex brushes as one unnamed stationary helper. StartActive keeps its installed-FGD spelling and accepts 0/1 with absent/default1; optional origin stays absent or finite and compile-bounded, angles/angle stay absent or zero, and runtime names/references must be absent or exactly empty. Hidden helpers and all-hidden helper brushes omit expansion; truly empty helpers reject. Optional omit-zero stats.occluders counts visible expanded child helpers before compile-region filtering, separately from retained compiler occluder/polygon counts. occluder_preview returns available:false with its shared reason: no child helper reference geometry, icons, bounds, picking or framing is available. Occluders add no physical detail brushes or reference mesh; helper-only assemblies can be ready with identities/counts, zero geometry and null owner bounds, and Frame refuses without moving the camera. Refresh checks bounded source shape and every transformed pose; retained material, CSG, native rounding, area and global1024-helper checks remain compiler-owned. Regions select each whole helper. Child func_viscluster helpers add optional omit-zero stats.visclusters, counting visible expanded helpers before compile-region filtering; hidden helpers and all-hidden helper brushes are omitted. viscluster_preview returns available:false and its shared reason: no helper reference geometry, icons, content bounds, picking or framing is available. Helpers never add physical detail brushes or substitute reference geometry. Helper-only references remain ready with source/dependency identities, zero mesh and null owner bounds. Refresh checks bounded source and transformed hulls; shared certified membership, ambiguity and regional checks remain compiler-owned, preserving per-leaf area and water metadata. Child env_cubemap samples require finite compile-bounded source/intermediate origins and ordinary cubemapsize0–9 (absent/default0). An absent or trim-empty sides list selects automatic assignment; nonempty lists require positive distinct IDs from visible ordinary world/func_detail brushes directly in that same child occurrence. Nested children bind their own direct geometry; parent/descendant/sibling/repeated/root/generated targets, terrain-bearing solids and runtime-model sides reject. Authored and rewritten lists each have a 512-byte limit. Brushes, I/O, opaque blocks and runtime behavior reject. Optional stats.cubemaps counts visible expanded child samples before compile-region filtering and omits zero. cubemap_preview returns available:false with the shared reason: child sample reference geometry, icons, bounds, picking and framing are unavailable. Sample-only references can be ready with source/dependency identities, zero mesh, no face provenance and null owner bounds. Refresh does not capture or verify reflections: retained root plus child samples separately share the ordinary 1024-sample BSP cap or 32-sample capture cap after regions, and capture checks supported edge sizes and quantized-origin collisions. Refresh checks direct local target admission; retained target eligibility and unique manual ownership remain compiler checks when Generate reflections is enabled. Root manual bindings still name original root faces only. Scoped child info_lighting helpers add omit-zero stats.lighting_origins before regions (including unreferenced helpers) and lighting_origin_preview:{available:false,reason}; no helper geometry, icons, bounds, picking or framing is shown. limits.lighting_origin_name_bytes is 127. Helper-only assemblies can be ready with identities/counts, available:false, zero geometry and null owner bounds. Child prop lightingorigin resolves in the same occurrence. Use fixup_style 0 (Prefix, default), 1 (Postfix) or 2 (None). Give 0 and 1 an explicit targetname. A leading @ preserves the local name. Names must be unique and fit 127 bytes. Missing/hidden local bindings are checked only for retained props during compilation; ready reference resolution does not prove them usable. Outside-region helpers remain available; root props keep exact final-name lookup. Child point/spot lights admit the installed FGD Light pattern IDs 0–11 through existing set_entity_properties on the open child; save/reopen and refresh its parent. Environment lights remain Normal-only; custom patterns, Initially dark, names and runtime references stay unavailable. Child lights add no icons, illumination, pick surfaces, content bounds or animated preview to the reference or authored-lighting preview; existing point_lights/spot_lights counts include patterned lamps. A light-only assembly can report ready with available:false, zero geometry counts, no face provenance and null owner bounds, retaining checked dependency identities but no reference geometry to display, pick or frame. limits reports terrain_source_vertices:65536, terrain_expanded_vertices:262144, terrain_grid_work:2097152, terrain_context_vertices:262144 and terrain_parent_lod:must_match_ordinary_context. Owners paginate with offset and limit 1–64. Defaults off. set_view.instance_contents and render_view.instance_contents display only a current refreshed child-VMF snapshot; display, picking and framing can lazily load its supported model assets. Refresh child VMFs explicitly with set_instance_contents; changed model assets use Reload models or Reload material assets. Use edit_instance_source for child edits. No root face/placement identities. Refresh does not capture reflections; existing compile operations can capture supported assembled geometry with root samples and automatic or direct local manual child env_cubemap samples. Authored cubemap binding inspection/drafts remain unavailable with visible references.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn inspect_instance_contents(
        &self,
        Parameters(args): Parameters<InspectInstanceContentsArgs>,
    ) -> ToolResult {
        run(|| {
            self.session()
                .inspect_instance_contents(args.offset.unwrap_or(0), args.limit.unwrap_or(64))
        })
    }

    #[tool(
        description = "Manage the same reference layer as Instance contents… in the viewport. Static unnamed unparented child env_fog_controller entities support literal nonblend/nonradial LDR fog, use_angles and transition time zero, neutral HDR/zoom gains and no names, I/O or DX/Master flags. Their transformed origins use ordinary root region/flood rules and multiple controllers retain ordinary entity order; stats.instances.fog_controllers counts before regions. Parent reference fog, icons, bounds, picking and framing are unavailable. Valid version-1 editor-only atlas catalogs may stay in child files, including preserved opaque catalog extensions; catalog metadata is not expanded or emitted, and original child bytes remain in source custody. Unknown top-level child metadata still rejects. action=refresh freezes the in-memory parent and resolves bounded relative .vmf world/func_detail children outside the Session lock; background=true returns the request token immediately, default false waits. Refresh evicts the previous effective layer; any missing/unsupported/stale dependency fails the whole request. action=cancel/clear/frame requires the current inspection token. Cancel requests worker cancellation; Clear frees the ready layer. Frame accepts root instance ids (omitted uses selection, empty selection frames all) and positive finite aspect; it changes only the camera and preserves it on failure. Refresh/cancel/clear do not change the checkbox. Nested references support four helper levels with root-relative filenames and leaf source provenance. Unnamed light/light_spot children pass the same strict compiler admission, including absent style or offered Light pattern IDs 0–11, absent-or-zero defaultstyle/spawnflags and legacy angle, empty runtime names/targets/custom patterns and explicit spotlight pitch in [-90,90]; zero pitch requires the first angles component zero, and the -90 downward default is supported. Author styles through existing set_entity_properties on the open child, save/reopen and refresh the parent; environment lights remain Normal-only and Initially dark stays unsupported. Optional point_lights/spot_lights counts precede compile-region filtering and omit zeros. Child player spawns support only canonical lowercase info_player_terrorist/info_player_counterterrorist with an explicit finite origin and finite source/intermediate poses. Optional angles defaults to zero; legacy angle must be absent/zero. spawnflags must be absent or integer0; names/targets/parents must be absent/empty. Brushes, I/O, opaque blocks, duplicate/case aliases and extra keys reject; no enabled/team fields are supported. Optional stats.player_spawns counts expansion before origin-based region filtering and omits zero. Spawn models/icons/reference bounds/picking/framing are unavailable; no native spawn-selection, team-balancing or player-clearance claim. Strict child prop_static supports unit-scale/body0 normal-white scenery with ordinary solid0/2/6 and absent/default6. Skin is a nonnegative integer with absent/default0. Compilation validates its model family range after compile-region selection; model display validates the selected skin when it loads the shared asset. ignorenormals/disableshadows/disablevertexlighting/disableselfshadowing accept integer0/1 (absent0), reusing ordinary lighting consumers. Vertex-bake opt-out excludes only that receiver and never bypasses required MDL/PHY. fademindist/fademaxdist/fadescale accept finite native-f32 values with defaults -1/0/1; end and scale must be nonnegative. A negative start inherits a positive end; end0 emits start0 and disables the authored fade interval. screenspacefade accepts integer0/1 (default0), interpreting start/end as distance or screen pixel width; no start-end ordering is imposed. mindxlevel/maxdxlevel accept u16 integers (default0); minimum must not exceed a nonzero maximum. Zero DX bounds use the ordinary unrestricted defaults. Shared header-independent visibility validation runs during reference refresh without model reads. Other non-neutral flags/body/scale remain unsupported; refresh does not certify model families or runtime fade/DX appearance. The opt-in vertex bake retains its ordinary unrestricted-DX receiver requirement. Optional static_props counts also precede region filtering and omit zero. Refresh and inspection leave model assets unread. A model-only refresh can be source-ready with static_prop_preview.state=not_loaded, available:false and null owner bounds until display, picking or framing prepares its model geometry. Those operations lazily load admitted child prop_static meshes through the same shared model cache, selected skins and model rendering path as root props. Repeated and nested occurrences retain the admitted final pose and validate source/intermediate model boxes. Picking selects only the outer root reference; framing uses combined posed model and brush/terrain bounds. static_prop_preview reports not_loaded/ready/unavailable, bounded model rows with original child IDs and full occurrence routes, selected skins, posed bounds and shared geometry/memory limits. A model read, pose or budget failure reports model_unavailable and hides the complete reference layer; root helper markers can remain, with source readiness separate from display success. Hidden child content is omitted; editor visibility filters select whole root owners and working regions test combined content bounds. Child models do not receive authored-lighting preview or simulate animation, collision, runtime fade or DX restrictions. Reload models and Reload material assets refresh the shared assets. Compilation uses the ordinary post-region MDL/required-PHY consumer. Optional stats.player_spawns counts expanded canonical info_player_terrorist/info_player_counterterrorist children before compile-region filtering and omits zero. player_spawn_preview returns available:false with an explicit reason: no child spawn models/icons, bounds, picking or framing are available. Spawn-only references can be ready with checked identities/counts, available:false, zero geometry and null owner bounds. No player model assets are loaded. An unnamed child light_spot may target one canonical visible info_target in its immediate child, using exact local spelling. Endpoint targetname and lamp target use the same instance name rules as lighting origins. Missing, duplicate, external, coincident or colliding targets stop compilation before region filtering. Original endpoints and every intermediate position/direction use shared ordinary validation. spotlight_targets counts endpoints before regions; spotlight_target_preview explicitly reports unavailable target geometry, bounds, picking, framing and child targeting. Ordinary origin-based regions apply; a retained lit lamp without its endpoint fails rather than inventing a direction. Child light_environment supports an unnamed static global sun/sky source with normal FGD defaults and preserved scalar casing, including _AmbientScaleHDR and SunSpreadAngle. Required origin and every transformed position are finite/compile-bounded; optional finite angles defaults to zero and retains existing angular semantics. Explicit pitch is in [-90,90], angle is absent/zero, and pitch0 requires angles.x0. Both LDR/HDR sun/ambient/sentinel/scale/spread fields validate even in Fullbright through the ordinary compiler parser; no viewport radiance-headroom rule is added. Names/references/patterns must be absent or exactly empty, style/defaultstyle/spawnflags zero; brushes/I/O/opaque blocks/unknown fields/duplicates reject. Optional omit-zero stats.environment_lights counts visible expanded child helpers before regions, distinct from point/spot counts and native SKY/SKY_AMBIENT records. Existing static_light_preview returns available:false with the shared explicit sun/sky illumination/icon/bounds/picking/framing reason when environment count is positive; the point/spot-only reason is unchanged. Light-only references can be ready with identities/counts, zero geometry/null bounds and ordinary camera-preserving Frame refusal. Mixed brush display/bounds/picking/Frame and root drafts stay unchanged. Open the child normally for existing create_entity/set_entity_properties/save/reference operations. One retained baked global source covers root and children; regions retain it independently of marker, repeated/root+child suns fail the existing bake rule, and Fullbright keeps its no-bake semantics with no new eager cap. Parent world sky/material settings stay authoritative; no child illumination, new tool or setting. Child info_overlay helpers admit unnamed projections with 1–64 positive distinct direct visible world/func_detail side IDs from that same occurrence: ordinary sides on brushes without terrain or actual displacement-bearing sides at powers 2–4. Mixed ordinary/terrain target lists retain authored order. Non-displaced terrain cage sides, runtime-model/helper/foreign targets and child transitions reject; authored and rewritten side lists each fit 512 bytes. Keys retain the normal shared writer casing, including BasisOrigin/BasisNormal/BasisU/BasisV, RenderOrder and StartU/EndU/StartV/EndV. Optional angles/angle must be zero, spawnflags/mindxlevel/maxdxlevel integer0, and names/references absent or exactly empty (whitespace rejects). I/O, opaque blocks, unknown keys and duplicate case aliases reject. Optional omit-zero stats.overlays counts expanded visible child helpers before compile-region filtering, separately from emitted root/child overlays and surface references. overlay_preview returns available:false with the shared reason: child projections/icons and overlay-specific bounds, picking, framing and editing drafts are unavailable. The actual target brush mesh, owner bounds/picking and overall Frame behavior remain unchanged; the count never suppresses physical reference geometry or root-face overlay drafts. Refresh checks the admitted projection frame and direct local source targets; retained/emitting targets, materials, CSG and global limits remain compiler checks. Open the child as a normal map to use existing overlay operations. For terrain, preview/review/apply on an ordinary world quad first, then create/sculpt terrain on that stable side, optionally tie its brush to func_detail, save/reopen and refresh its parent. Direct terrain fitting, refit, rebind and corners accept one isolated planar displacement with straight quad borders, disjoint terrain base bounds and no visible instances; underlying displaced geometry/bounds/picking/Frame stay available. Cubemap manual targets still exclude every side of terrain-bearing solids. Child func_occluder helpers preserve 1–16 visible ordinary convex brushes as one unnamed stationary helper. StartActive keeps its installed-FGD spelling and accepts 0/1 with absent/default1; optional origin stays absent or finite and compile-bounded, angles/angle stay absent or zero, and runtime names/references must be absent or exactly empty. Hidden helpers and all-hidden helper brushes omit expansion; truly empty helpers reject. Optional omit-zero stats.occluders counts visible expanded child helpers before compile-region filtering, separately from retained compiler occluder/polygon counts. occluder_preview returns available:false with its shared reason: no child helper reference geometry, icons, bounds, picking or framing is available. Occluders add no physical detail brushes or reference mesh; helper-only assemblies can be ready with identities/counts, zero geometry and null owner bounds, and Frame refuses without moving the camera. Refresh checks bounded source shape and every transformed pose; retained material, CSG, native rounding, area and global1024-helper checks remain compiler-owned. Regions select each whole helper. Child func_viscluster helpers add optional omit-zero stats.visclusters, counting visible expanded helpers before compile-region filtering; hidden helpers and all-hidden helper brushes are omitted. viscluster_preview returns available:false and its shared reason: no helper reference geometry, icons, content bounds, picking or framing is available. Helpers never add physical detail brushes or substitute reference geometry. Helper-only references remain ready with source/dependency identities, zero mesh and null owner bounds. Refresh checks bounded source and transformed hulls; shared certified membership, ambiguity and regional checks remain compiler-owned, preserving per-leaf area and water metadata. Child env_cubemap samples require finite compile-bounded source/intermediate origins and ordinary cubemapsize0–9 (absent/default0). An absent or trim-empty sides list selects automatic assignment; nonempty lists require positive distinct IDs from visible ordinary world/func_detail brushes directly in that same child occurrence. Nested children bind their own direct geometry; parent/descendant/sibling/repeated/root/generated targets, terrain-bearing solids and runtime-model sides reject. Authored and rewritten lists each have a 512-byte limit. Brushes, I/O, opaque blocks and runtime behavior reject. Optional stats.cubemaps counts visible expanded child samples before compile-region filtering and omits zero. cubemap_preview returns available:false with the shared reason: child sample reference geometry, icons, bounds, picking and framing are unavailable. Sample-only references can be ready with source/dependency identities, zero mesh, no face provenance and null owner bounds. Refresh does not capture or verify reflections: retained root plus child samples separately share the ordinary 1024-sample BSP cap or 32-sample capture cap after regions, and capture checks supported edge sizes and quantized-origin collisions. Refresh checks direct local target admission; retained target eligibility and unique manual ownership remain compiler checks when Generate reflections is enabled. Root manual bindings still name original root faces only. Scoped child info_lighting helpers add omit-zero stats.lighting_origins before regions (including unreferenced helpers) and lighting_origin_preview:{available:false,reason}; no helper geometry, icons, bounds, picking or framing is shown. limits.lighting_origin_name_bytes is 127. Helper-only assemblies can be ready with identities/counts, available:false, zero geometry and null owner bounds. Child prop lightingorigin resolves in the same occurrence. Use fixup_style 0 (Prefix, default), 1 (Postfix) or 2 (None). Give 0 and 1 an explicit targetname. A leading @ preserves the local name. Names must be unique and fit 127 bytes. Missing/hidden local bindings are checked only for retained props during compilation; ready reference resolution does not prove them usable. Outside-region helpers remain available; root props keep exact final-name lookup. Lights add no icons, illumination, content bounds or pick surfaces in reference or authored-lighting previews; a light-only refresh is ready with available:false and zero geometry, so Frame has no reference geometry to frame. Power 2–4 world/detail terrain uses actual displaced triangles for flat-color rendering, bounds and root-helper picking; no new switch is needed. Child terrain is bounded to 65,536 source-grid vertices, 262,144 expanded grid vertices and 2,097,152 grid-work units; repeated occurrences and intermediate transforms count separately. The complete parent/child terrain context is capped at 262,144 vertices. Invalid terrain fails the entire refresh without cage substitution. Refresh also fails if adding child contents would change ordinary parent terrain vertices or triangle indices relative to the ordinary parent context; preexisting parent-to-parent LOD alone does not block preview, and compilation remains available. Whole-value $identifier tokens are supported only in the class-specific fields reported by get_compile_settings.light_value_bindings, using canonical replace01–replace10 values on containing func_instance helpers. The shared catalog gives fields, ranges, precedence and binding rules; ordinary effective validation still checks known values without defaulting unknowns. Templates remain editable and savable. Standalone compilation rejects unresolved templates in every mode; authored illumination excludes them. Unresolved gains also exclude authored LDR preview and fail standalone Fullbright compilation. Refresh resolves and validates effective light values without displaying child illumination. No automatic child-VMF loading, BSP build, unsupported runtime entities or native runtime claim. Visibility/picking are centrally suppressed outside ordinary Objects mode or during authoring tools/drafts; source changes require another explicit Refresh."
    )]
    pub(in crate::mcp) fn set_instance_contents(
        &self,
        Parameters(args): Parameters<InstanceContentsArgs>,
    ) -> ToolResult {
        run(|| match args.action {
            InstanceContentsAction::Refresh => {
                if args.token.is_some() || args.ids.is_some() || args.aspect.is_some() {
                    return Err("Refresh accepts only action and optional background".into());
                }
                let request = self
                    .session()
                    .begin_instance_contents_refresh(Actor::Agent)?;
                self.run_instance_refresh(request, args.background.unwrap_or(false))
            }
            action => {
                if args.background.is_some() {
                    return Err("background is accepted only for Refresh".into());
                }
                let token = args
                    .token
                    .ok_or("Supply the current instance contents token")?
                    .value()?;
                let mut session = self.session();
                match action {
                    InstanceContentsAction::Cancel | InstanceContentsAction::Clear
                        if args.ids.is_some() || args.aspect.is_some() =>
                    {
                        Err("Cancel and Clear accept only action and token".into())
                    }
                    InstanceContentsAction::Cancel => {
                        session.cancel_instance_contents_refresh(Actor::Agent, token)
                    }
                    InstanceContentsAction::Clear => {
                        session.clear_instance_contents(Actor::Agent, token)
                    }
                    InstanceContentsAction::Frame => {
                        let ids = ids_or_selection(&session, args.ids.as_deref())?;
                        session.frame_instance_contents(
                            Actor::Agent,
                            token,
                            &ids,
                            args.aspect.unwrap_or(1.0),
                        )
                    }
                    InstanceContentsAction::Refresh => unreachable!(),
                }
            }
        })
    }
    #[tool(
        description = "Edit a saved child in the current parent. Refresh with set_instance_contents first. Objects lists eligible source objects. Preview moves or rotates whole brushes, detail entities, static props and nested references in child XYZ, scales brushes, or changes one nested name scope. Use local X/Y/Z degrees and pivot. Preview expands every use without writing. Save atomically replaces the child for all maps. Parent Undo cannot undo it. Discard clears the preview. Refresh after either action."
    )]
    pub(in crate::mcp) fn edit_instance_source(
        &self,
        Parameters(args): Parameters<InstanceSourceArgs>,
    ) -> ToolResult {
        run(|| {
            let token = args.token.value()?;
            if !matches!(args.action, SourceAction::Objects) && args.offset.is_some() {
                return Err("Only Objects accepts offset".into());
            }
            if !matches!(args.action, SourceAction::Preview)
                && (args.ids.is_some() || args.change.is_some() || args.background.is_some())
            {
                return Err("Only Preview accepts ids, change and background".into());
            }
            match args.action {
                SourceAction::Objects => self.session().instance_source_objects(
                    token,
                    &args.file.ok_or("Objects requires file")?,
                    args.offset.unwrap_or(0),
                ),
                SourceAction::Preview => {
                    let request = self.session().begin_instance_source_preview(
                        Actor::Agent,
                        token,
                        args.file.ok_or("Preview requires file")?,
                        parse_ids(&args.ids.ok_or("Preview requires ids")?)?,
                        args.change.ok_or("Preview requires change")?,
                    )?;
                    self.run_instance_refresh(request, args.background.unwrap_or(false))
                }
                SourceAction::Save | SourceAction::Discard if args.file.is_some() => {
                    Err("Save and Discard only accept action and token".into())
                }
                SourceAction::Save => self.session().save_instance_source(Actor::Agent, token),
                SourceAction::Discard => {
                    self.session().discard_instance_source(Actor::Agent, token)
                }
            }
        })
    }
}
