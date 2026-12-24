use super::super::*;

#[tool_router(router = overlay_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Move an existing overlay's local corner draft through the same viewport handles as the UI. action=inspect returns handle_snapshot and ordinary overlay state. First preview_overlay_corners or review_overlay to own a valid corners draft. action=begin requires its token, latest handle_snapshot as snapshot, width/height (1–8192) and optional temporary camera matching render_view. Captures scene/view/camera/viewport; returns a new token and four projected draft.handles.pixels with an 11-pixel pick radius. action=pick and move require current token, finite x/y pixel coordinates inside the captured width/height; pick chooses the nearest visible projected corner, move uses relative unsnapped motion on the fixed projection plane. Every successful gesture action returns a new token; use that token next. Misses, stale camera/view/map/selection/viewport, nonconvex or native-invalid moves preserve the last valid draft. Finish ends a picked drag and returns to ordinary apply_overlay/cancel_overlay review; no map/history changes before Apply, which remains one Undo. Cancel restores the exact pre-handle draft even after stale context changes. Foreign/replaced tokens reject. Review closes handles and takes ownership of the last valid corners; Apply rejects active handles. Supports up to 64 visible world/detail faces and terrain patches under get_overlay_state.policy, including joined and sculpted terrain with a shared native base plane. Uses stored projection axes without a new reference, captures every bound source and reports draft.sources/source_count for multiple bindings. Movement is unsnapped in the projection plane. UI: Edit overlays…, choose an overlay and drag a cyan corner, then Apply. Escape during a drag restores the pre-handle draft."
    )]
    pub(in crate::mcp) fn overlay_corner_handles(
        &self,
        Parameters(args): Parameters<OverlayCornerHandleArgs>,
    ) -> ToolResult {
        run(|| {
            let mut session = self.session();
            match args {
                OverlayCornerHandleArgs::Inspect => Ok(session.overlay_corner_handle_state()),
                OverlayCornerHandleArgs::Begin {
                    token,
                    width,
                    height,
                    camera,
                    snapshot,
                } => {
                    let camera = camera
                        .unwrap_or_default()
                        .resolve(&session, width as f32 / height as f32)?;
                    session.begin_overlay_corner_handles(
                        Actor::Agent,
                        token,
                        camera,
                        (width, height),
                        &snapshot,
                    )
                }
                OverlayCornerHandleArgs::Pick {
                    token,
                    x,
                    y,
                    width,
                    height,
                } => session.pick_overlay_corner_handle(
                    Actor::Agent,
                    token,
                    crate::session::Pointer {
                        position: glam::DVec2::new(x, y),
                        size: (width, height),
                    },
                ),
                OverlayCornerHandleArgs::Move {
                    token,
                    x,
                    y,
                    width,
                    height,
                } => session.move_overlay_corner_handle(
                    Actor::Agent,
                    token,
                    crate::session::Pointer {
                        position: glam::DVec2::new(x, y),
                        size: (width, height),
                    },
                ),
                OverlayCornerHandleArgs::Finish { token } => {
                    session.finish_overlay_corner_handles(Actor::Agent, token)
                }
                OverlayCornerHandleArgs::Cancel { token } => {
                    session.cancel_overlay_corner_handles(Actor::Agent, token)
                }
            }
        })
    }

    #[tool(
        description = "Preview four perimeter-ordered local U/V corner positions on one existing visible info_overlay or single-projection water transition. id defaults to the selected overlay. Inspect get_overlay_state.selected_corners for current local_corners and basis; pass its snapshot. corners is exactly four [u,v] world-unit pairs in the EXISTING BasisU/BasisV frame, separate from texture StartU/EndU ranges. Existing bindings must resolve to up to 64 eligible world/detail faces or terrain patches under get_overlay_state.policy. The stored projection must still match the current frame. Refit first if the source projection plane moved. No new reference choice or axis change. Multiple-source selected_corners and drafts report sources/source_count. Rejects nonfinite, nonconvex, collapsed, out-of-world/native-float-invalid corners without replacing a valid draft. Does not refit or rebind. Preserves ID, raw basis/origin/sides, settings, connections and metadata; Apply changes uv0–uv3 XY in one Undo step. A stored corner order that CS:S would not draw is corrected; StartV/EndV then swap, so the picture looks the same. Corners may extend beyond the source perimeter and are clipped by native rendering. UI: Edit overlays… → Exact corners → Apply."
    )]
    pub(in crate::mcp) fn preview_overlay_corners(
        &self,
        Parameters(args): Parameters<OverlayCornersArgs>,
    ) -> ToolResult {
        run(|| {
            let mut session = self.session();
            let id = single_entity(&session, args.id.as_deref())?;
            session.preview_overlay_corners(Actor::Agent, id, args.corners, &args.snapshot)
        })
    }

    #[tool(
        description = "Search existing overlays and water transitions by name/material/ID without changing selection. Returns current overlay snapshot, exact total and paged rows with entity/name/material, existing bound face, settings, eligibility and rejection reason. Rows include water_transition; imported multi-projection transitions remain available for native compilation and carry an edit rejection reason. Supported existing bindings are visible world/detail faces and terrain patches with a common projection plane under get_overlay_state.policy. Eligible sets can include joined, sculpted and mixed flat/terrain supports. Multi-bound rows add sources/source_count; single rows retain their original shape. UI: Edit overlays…, the list with its search field.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn browse_overlay_targets(
        &self,
        Parameters(args): Parameters<OverlayTargetsArgs>,
    ) -> ToolResult {
        run(|| {
            self.session().browse_overlay_targets(
                args.query.as_deref().unwrap_or(""),
                args.offset.unwrap_or(0),
                args.limit.unwrap_or(20),
            )
        })
    }

    #[tool(
        description = "Preview explicitly rebinding an existing overlay or single-projection water transition to a different destination set. source {solid,side} is an eligible destination quad whose edges set projection axes. Optional additional_sources supplies distinct visible world/detail faces or terrain patches, up to 64 targets total. Old and new sets must satisfy get_overlay_state.policy. Terrain can be the reference, including joined or sculpted terrain in the native base frame. Pass the entity ID from browse_overlay_targets and current snapshot. Omitting the list preserves original single-to-single behavior and fields. Rejects unchanged binding sets (use Refit to its faces), invalid/native-out-of-bounds, hidden, missing, unsupported terrain and model sources without replacing a valid draft. Preserves entity ID, settings, connections and metadata; Apply changes projection/bindings in one Undo step. A stored corner order that CS:S would not draw is corrected; StartV/EndV then swap, so the picture looks the same. Multi cases report complete previous_sources/previous_source_count and new sources/source_count alongside previous_source. Owned Review/Apply/Cancel remain unchanged. UI: Edit overlays… → Move to other faces…, click the destination faces including a quad, then Apply."
    )]
    pub(in crate::mcp) fn preview_overlay_rebind(
        &self,
        Parameters(args): Parameters<OverlayRebindArgs>,
    ) -> ToolResult {
        run(|| {
            let mut session = self.session();
            let id = single_entity(&session, Some(&args.id))?;
            let additional_sources = args
                .additional_sources
                .unwrap_or_default()
                .into_iter()
                .map(|source| map_core::surface::FaceId {
                    solid: source.solid,
                    side: source.side,
                })
                .collect::<Vec<_>>();
            session.preview_overlay_rebind_faces(
                Actor::Agent,
                id,
                map_core::surface::FaceId {
                    solid: args.source.solid,
                    side: args.source.side,
                },
                &additional_sources,
                &args.snapshot,
            )
        })
    }

    #[tool(
        description = "Inspect shared overlay creation, existing-binding refit, explicit destination-set rebind, numeric local corner editing and viewport corner handles: current snapshot, canonical source policy, selected source/overlay eligibility and rejection reasons, draft operation/target/owner/token/validity, settings, corners and bounds. Preview changes no map, selection or history. Create adds an entity; Refit, Rebind and Corners update the same entity projection and keep its look. Only StartV/EndV can swap, when the stored corner order is corrected."
    )]
    pub(in crate::mcp) fn get_overlay_state(&self) -> ToolResult {
        ok(self.session().get_overlay_state())
    }

    #[tool(
        description = "Preview refitting one visible existing overlay or single-projection water transition to its current bound eligible faces. Joined and sculpted terrain and mixed flat/terrain sets are supported under get_overlay_state.policy. id defaults to the selected overlay. Pass the latest get_overlay_state.snapshot. Multi-face refit requires explicit reference {solid,side}, an eligible bound quad whose edges set the new projection axes. All existing side IDs must resolve to eligible visible world/detail faces or terrain patches (64 maximum). Omitting reference preserves original single-quad behavior. Refit keeps the existing side bindings. Invalid, missing-reference, hidden, unsupported terrain or brush-model input preserves any valid draft. Returns draft.operation=refit and the same entity; multi drafts also report reference, sources and source_count. Apply preserves the binding set, settings, connections and metadata, with one Undo step. A stored corner order that CS:S would not draw is corrected; StartV/EndV then swap, so the picture looks the same. Use review_overlay, apply_overlay or cancel_overlay with the owned token. UI: Edit overlays… → Reference face for several faces → Refit to its faces → Apply."
    )]
    pub(in crate::mcp) fn preview_overlay_refit(
        &self,
        Parameters(args): Parameters<OverlayRefitArgs>,
    ) -> ToolResult {
        run(|| {
            let mut session = self.session();
            let id = single_entity(&session, args.id.as_deref())?;
            let reference = args.reference.map(|face| map_core::surface::FaceId {
                solid: face.solid,
                side: face.side,
            });
            session.preview_overlay_refit_reference(Actor::Agent, id, reference, &args.snapshot)
        })
    }

    #[tool(
        description = "Fit one new overlay to source {solid,side}, an eligible visible world/detail quad or terrain patch. Use the latest get_overlay_state.snapshot. Optional additional_sources supplies distinct visible world/detail faces or terrain patches (64 total). The reference supplies the projection axes. The fit uses the native support base for sculpted terrain and supports joined terrain under get_overlay_state.policy. Native rendering clips to the exact selected side IDs. Multi-face fits cover the support loops in the common projection plane. Rejects hidden/unsupported/missing/noncoplanar/model faces atomically. material is a material path without materials/ or extension; targetname is optional. render_order defaults 0, u/v to [0,1], fade_min/fade_max to -1/0. Set water_transition true for a native info_overlay_transition with one nested projection. Water mode accepts material and U/V, uses render order 0, and requires the name and fades to be left at their defaults. Pass center [x,y,z] on the source face, with optional size [width,height] (default 64×64 units) and rotation in degrees, to place an upright rectangle there instead of fitting the face; it binds coplanar visible neighbours that it touches, so omit additional_sources and water_transition. Valid preview replaces the shared draft and owns its token; invalid or stale input preserves the last valid draft. Multiple-source drafts report sources and source_count. Map, selection and Undo stay unchanged until Apply. Multi-face refit requires an explicit bound reference quad; corner editing keeps stored axes and all bindings; explicit rebind accepts a different eligible destination set. UI: Place overlay… → click a surface; or Fit overlays to faces…, click compatible faces and optionally choose Water transition."
    )]
    pub(in crate::mcp) fn preview_overlay(
        &self,
        Parameters(args): Parameters<OverlayPreviewArgs>,
    ) -> ToolResult {
        run(|| {
            let additional_sources = args
                .additional_sources
                .unwrap_or_default()
                .into_iter()
                .map(|source| map_core::surface::FaceId {
                    solid: source.solid,
                    side: source.side,
                })
                .collect::<Vec<_>>();
            self.session().preview_overlay_faces(
                Actor::Agent,
                crate::session::overlay::Request {
                    source: map_core::surface::FaceId {
                        solid: args.source.solid,
                        side: args.source.side,
                    },
                    water_transition: args.water_transition.unwrap_or(false),
                    placement: args.center.map(|center| map_core::overlay::Placement {
                        center: glam::DVec3::from_array(center),
                        size: args.size.unwrap_or([64.0, 64.0]),
                        rotation: args.rotation.unwrap_or(0.0),
                    }),
                    options: map_core::overlay::Options {
                        material: args.material,
                        targetname: args.targetname,
                        render_order: args.render_order.unwrap_or(0),
                        u: args.u.unwrap_or([0.0, 1.0]),
                        v: args.v.unwrap_or([0.0, 1.0]),
                        fade_min: args.fade_min.unwrap_or(-1.0),
                        fade_max: args.fade_max.unwrap_or(0.0),
                    },
                },
                &additional_sources,
                &args.snapshot,
            )
        })
    }

    #[tool(
        description = "Explicitly review and take ownership of the current valid overlay draft. Returns a new token, invalidating the previous owner's token. Human Review and this tool use the same Session operation. Reviewing active corner handles closes the gesture and adopts its last valid corners; foreign drafts cannot be applied or cancelled until reviewed."
    )]
    pub(in crate::mcp) fn review_overlay(
        &self,
        Parameters(args): Parameters<OverlayTokenArgs>,
    ) -> ToolResult {
        run(|| self.session().review_overlay(Actor::Agent, args.token))
    }

    #[tool(
        description = "Apply the current owned overlay draft in one atomic Undo step. draft.operation=create returns created and selects a new info_overlay or info_overlay_transition; operation=refit/rebind/corners returns updated and selects the same existing entity, preserving its settings, connections and metadata. Only StartV/EndV can swap, when the stored corner order is corrected. Rejects stale/replaced/foreign tokens, changed map or selection, and active geometry previews or corner handles. Source brush geometry stays unchanged. Corners preserves the existing basis and binding; fitted operations generate the same projection used for Preview."
    )]
    pub(in crate::mcp) fn apply_overlay(
        &self,
        Parameters(args): Parameters<OverlayTokenArgs>,
    ) -> ToolResult {
        run(|| self.session().apply_overlay(Actor::Agent, args.token))
    }

    #[tool(
        description = "Cancel only the matching owned overlay draft, including stale cleanup. Foreign or replaced tokens reject without discarding another draft. Leaves source geometry, selection, history and other geometry previews unchanged. UI: Cancel / Escape."
    )]
    pub(in crate::mcp) fn cancel_overlay(
        &self,
        Parameters(args): Parameters<OverlayTokenArgs>,
    ) -> ToolResult {
        run(|| self.session().cancel_overlay(Actor::Agent, args.token))
    }
}
