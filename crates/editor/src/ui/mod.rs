use crate::identity::id_string;
use crate::*;
use glam::{DVec2, DVec3, Vec3};
use map_core::{
    ObjectId, edit,
    query::{self, Ray},
};
use render::Projection;
use render::models::FxWarp;
use session::{Pointer, SelectMode, TransformTool};
use slint::{ComponentHandle, Model as _, ModelRc, SharedString, VecModel, platform::Key};
use source_formats::fgd::ClassKind;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};
use viewport::{Viewport, key_text};

mod arrangement;
mod brush_batch;
mod clipping;
use clipping::*;
mod entities;
use entities::*;
mod files;
use files::*;
mod admission;
mod content_profiles;
mod content_refresh;
mod document_window;
mod portable_map;
use document_window::DocumentWindow;
pub(crate) use document_window::hide_window;
mod document_host;
mod workspace;
use document_host::{DocumentHost, WeakHost};
mod root_callbacks;
use root_callbacks::root_callback;
mod input;
use input::*;
mod magnetic_snapping;
mod manipulation;
use manipulation::*;
mod materials;
use materials::*;
mod navigation;
use navigation::*;
mod editor_visibility;
mod external_comparison;
mod instance_contents;
mod instance_extraction;
mod instance_reference;
mod model_animation;
mod object_picking;
mod outliner;
mod palette;
mod pointer_lock;
mod ropes;
mod selection_filters;
mod transform_pivot;
use transform_pivot::*;

struct Ui {
    ctx: GpuContext,
    session: SharedSession,
    document_access: runtime::DocumentAccess,
    viewport: Viewport,
    view_panes: Rc<VecModel<ViewportPane>>,
    view_layout: session::view_layout::Layout,
    active_view_pane: usize,
    seen_view_layout: u64,
    pane_capture: Option<PaneCapture>,
    pane_images: [Option<PaneImage>; session::view_layout::MAX_PANES],
    seen_scene: render::SceneKey,
    seen_camera: u64,
    seen_view: u64,
    seen_appearance: Option<(u64, render::Camera, f32)>,
    seen_workspace_layout: u64,
    seen_selection_filters: u64,
    seen_favorites: u64,
    seen_navigation: (u64, u64),
    brush_drag: Option<BrushDrag>,
    clip_drag: Option<BrushDrag>,
    interaction: interaction::Interaction,
    object_cycle: object_picking::Gesture,
    seen_log: u64,
    game_log_window: Option<GameLogWindow>,
    last_log_refresh: Instant,
    entity_window: Option<EntityWindow>,
    entity_gallery: Option<entity_gallery_ui::Controller>,
    entity_graph: Option<entity_graph_ui::Form>,
    external_comparison: Option<Rc<external_comparison::Controller>>,
    connection_window: Option<ConnectionWindow>,
    connection_batch_window: Option<ConnectionBatchWindow>,
    bulk_entities: Option<bulk_entities_ui::Controller>,
    seen_connections: (u64, u64, u64),
    properties_window: Option<PropertiesWindow>,
    property_pickers: Option<management_ui::PropertyPickers>,
    report_window: Option<ReportWindow>,
    statistics_window: Option<StatisticsWindow>,
    pointfile_window: Option<PointfileWindow>,
    components_window: Option<ComponentsWindow>,
    hollow_window: Option<HollowWindow>,
    carve_window: Option<CarveWindow>,
    merge_window: Option<MergeWindow>,
    recovery_window: Option<RecoveryWindow>,
    recent_maps_window: Option<RecentMapsWindow>,
    content_profiles: Option<content_profiles::Controller>,
    content_refresh: Option<content_refresh::Controller>,
    portable_map: Option<portable_map::Controller>,
    checks_window: Option<ChecksWindow>,
    context_window: Option<ContextWindow>,
    primitive_window: Option<PrimitiveWindow>,
    polygon: Option<polygon_ui::Controller>,
    linked_path: Option<linked_path_ui::Controller>,
    seen_primitive: u64,
    seen_context: (u64, u64),
    seen_checks: (u64, u64, u64),
    seen_recovery: (u64, u64),
    seen_recent_maps: (u64, u64, u64),
    seen_management: (u64, u64, u64),
    rename_window: Option<RenameWindow>,
    bulk_rename: Option<bulk_rename_ui::Controller>,
    seen_rename: (u64, u64, u64),
    color_window: Option<ColorWindow>,
    model: Option<model_ui::Controller>,
    model_browser: Option<model_browser_ui::Controller>,
    model_animation: Option<model_animation::Controller>,
    sounds: Option<sounds_ui::Controller>,
    particles: Option<particles_ui::Controller>,
    placement: Option<placement_ui::Controller>,
    entity_placement: Option<entity_placement_ui::Controller>,
    arrangement: Option<arrangement::Controller>,
    rope_placement: Option<rope_placement_ui::Controller>,
    repeat: Option<repeat_ui::Controller>,
    clipboard: Option<clipboard_ui::Controller>,
    object_groups: Option<groups_ui::Controller>,
    layers: Option<layers_ui::Controller>,
    compile_region: Option<compile_region_ui::Controller>,
    fog: Option<fog_ui::Controller>,
    color_correction: Option<color_correction_ui::Controller>,
    reference_images: Option<reference_images_ui::Controller>,
    sky3d: Option<sky3d_ui::Controller>,
    working_region: Option<working_region_ui::Controller>,
    overlay: Option<overlay_ui::Controller>,
    cubemap: Option<cubemap_ui::Controller>,
    prefabs: Option<prefabs_ui::Controller>,
    color_target: Option<Rc<ColorTarget>>,
    material_window: Option<MaterialWindow>,
    material_source: Option<Rc<RefCell<Option<material_source_ui::Controller>>>>,
    material_target: Option<(u32, String, u64)>,
    surface_window: Option<SurfaceWindow>,
    atlas: Option<atlas_ui::Controller>,
    surface_target: Option<(Vec<map_core::surface::FaceId>, u64, u64)>,
    lighting: Option<lighting_ui::Controller>,
    terrain: Option<terrain_ui::Controller>,
    terrain_triangles: Option<terrain_triangles_ui::Controller>,
    pick_release: bool,
    material_replace: Option<material_replace_ui::Controller>,
    surface_group: Option<surface_group_ui::Controller>,
    volume: Option<volume_ui::Controller>,
    ropes: Option<ropes::Controller>,
    compile_status: Option<compile_ui::Controller>,
    saved_views: Option<saved_views_ui::Controller>,
    history: Option<history_ui::Controller>,
    measurements: Option<measurements_ui::Controller>,
    grid_defaults: Option<grid_defaults_ui::Controller>,
    pivot_defaults: Option<pivot_defaults_ui::Controller>,
    preview_defaults: Option<preview_defaults_ui::Controller>,
    workspace_defaults: Option<workspace_defaults_ui::Controller>,
    selection_defaults: Option<selection_defaults_ui::Controller>,
    navigation_defaults: Option<navigation_defaults_ui::Controller>,
    shortcuts: Option<shortcuts_ui::Controller>,
    material_for_group: bool,
    material_for_atlas: bool,
    material_for_decal: bool,
    overlay_material_target: Option<overlay_ui::MaterialTarget>,
    material_for_replace: Option<bool>,
    material_for_faces: bool,
    material_for_clip: bool,
    material_for_primitive: bool,
    material_for_polygon: bool,
    material_for_extrusion: bool,
    material_for_partition: bool,
    partition_material_target: Option<components_ui::PartitionMaterialTarget>,
    extrusion_material_target: Option<(Option<u64>, u64)>,
    primitive_material_target: Option<(Option<u64>, u64)>,
    carve_material_target: Option<String>,
    rope_material_target: Option<String>,
    seen_definitions: u64,
    seen_definitions_status: u64,
    seen_materials: u64,
}

impl Ui {
    fn document_access(&self) -> runtime::DocumentAccess {
        self.document_access.clone()
    }

    fn for_document(document: DocumentHandle, ctx: GpuContext) -> Self {
        let session = document.session().clone();
        Self::new_with_access(
            session,
            ctx,
            runtime::DocumentAccess::for_document(document),
        )
    }

    fn new_with_access(
        session: SharedSession,
        ctx: GpuContext,
        document_access: runtime::DocumentAccess,
    ) -> Self {
        let camera = lock(&session).camera();
        Self {
            viewport: Viewport::new(&ctx, camera),
            view_panes: Rc::new(VecModel::from(
                (0..session::view_layout::MAX_PANES)
                    .map(|index| ViewportPane {
                        id: index as i32,
                        ..Default::default()
                    })
                    .collect::<Vec<_>>(),
            )),
            view_layout: session::view_layout::Layout::Single,
            active_view_pane: 0,
            seen_view_layout: u64::MAX,
            pane_capture: None,
            pane_images: [None; session::view_layout::MAX_PANES],
            ctx,
            session,
            document_access,
            seen_scene: render::ViewOptions::default().scene_key(0),
            seen_camera: 0,
            seen_view: 0,
            seen_appearance: None,
            seen_workspace_layout: u64::MAX,
            seen_selection_filters: u64::MAX,
            seen_favorites: 0,
            seen_navigation: (u64::MAX, u64::MAX),
            brush_drag: None,
            clip_drag: None,
            interaction: interaction::Interaction::default(),
            object_cycle: object_picking::Gesture::default(),
            seen_log: 0,
            game_log_window: None,
            last_log_refresh: Instant::now(),
            entity_window: None,
            entity_gallery: None,
            entity_graph: None,
            external_comparison: None,
            connection_window: None,
            connection_batch_window: None,
            bulk_entities: None,
            seen_connections: (0, 0, 0),
            properties_window: None,
            property_pickers: None,
            report_window: None,
            statistics_window: None,
            pointfile_window: None,
            components_window: None,
            hollow_window: None,
            carve_window: None,
            merge_window: None,
            recovery_window: None,
            recent_maps_window: None,
            content_profiles: None,
            content_refresh: None,
            portable_map: None,
            checks_window: None,
            context_window: None,
            primitive_window: None,
            polygon: None,
            linked_path: None,
            seen_primitive: 0,
            seen_context: (0, 0),
            seen_checks: (0, 0, 0),
            seen_recovery: (0, 0),
            seen_recent_maps: (0, 0, 0),
            seen_management: (0, 0, 0),
            rename_window: None,
            bulk_rename: None,
            seen_rename: (0, 0, 0),
            color_window: None,
            model: None,
            model_browser: None,
            model_animation: None,
            sounds: None,
            particles: None,
            placement: None,
            entity_placement: None,
            arrangement: None,
            rope_placement: None,
            repeat: None,
            clipboard: None,
            object_groups: None,
            layers: None,
            compile_region: None,
            fog: None,
            color_correction: None,
            reference_images: None,
            sky3d: None,
            working_region: None,
            overlay: None,
            cubemap: None,
            prefabs: None,
            color_target: None,
            material_window: None,
            material_source: None,
            material_target: None,
            surface_window: None,
            atlas: None,
            surface_target: None,
            lighting: None,
            terrain: None,
            terrain_triangles: None,
            pick_release: false,
            material_replace: None,
            surface_group: None,
            volume: None,
            ropes: None,
            compile_status: None,
            saved_views: None,
            history: None,
            measurements: None,
            grid_defaults: None,
            pivot_defaults: None,
            preview_defaults: None,
            workspace_defaults: None,
            selection_defaults: None,
            navigation_defaults: None,
            shortcuts: None,
            material_for_group: false,
            material_for_atlas: false,
            material_for_decal: false,
            overlay_material_target: None,
            material_for_replace: None,
            material_for_faces: false,
            material_for_clip: false,
            material_for_primitive: false,
            material_for_polygon: false,
            material_for_extrusion: false,
            material_for_partition: false,
            partition_material_target: None,
            extrusion_material_target: None,
            primitive_material_target: None,
            carve_material_target: None,
            rope_material_target: None,
            seen_definitions: 0,
            seen_definitions_status: 0,
            seen_materials: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct BrushDrag {
    start: DVec2,
    epoch: u64,
    generation: u64,
    revision: u64,
    projection: Projection,
}

type SharedUi = Rc<RefCell<Ui>>;
type WeakUi = std::rc::Weak<RefCell<Ui>>;

fn session_of(ui: &SharedUi) -> SharedSession {
    ui.borrow().session.clone()
}

pub(crate) fn scene_exposure_context(session: &Session) -> (bool, String) {
    let display = session.scene_display_report_for_render(session.view(), &session.camera());
    let hdr = display["active"] == true;
    let context = if display["ready"] != true {
        format!(
            "Stored legacy exposure · {}",
            display["error"]
                .as_str()
                .unwrap_or("Scene display unavailable")
        )
    } else if hdr {
        display["effective_exposure_ev"].as_f64().map_or_else(
            || "HDR scene exposure unavailable · View → Fog preview… → Scene display".to_owned(),
            |ev| {
                format!(
                    "Legacy EV inactive · HDR scene: {} EV\nView → Fog preview… → Scene display",
                    ev as f32
                )
            },
        )
    } else {
        "Legacy exposure · active pane".to_owned()
    };
    (!hdr, context)
}

fn refresh_exposure_controls(app: &AppWindow, session: &Session) {
    let (legacy_exposure, exposure_context) = scene_exposure_context(session);
    app.set_legacy_exposure_enabled(legacy_exposure);
    app.set_scene_exposure_context(exposure_context.into());
}

fn refresh_view_controls(app: &AppWindow, session: &Session) {
    refresh_exposure_controls(app, session);
    app.set_reference_images_status(session.reference_images_summary().into());
    app.set_color_correction_status(
        session.color_correction_report()["summary"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    editor_visibility::refresh(app, session);
    app.set_normal_maps(session.view().normal_maps);
    app.set_surface_shading(session.view().surface_shading);
    app.set_lighting_preview(session.view().lighting_preview);
    app.set_lighting_channel(
        if session.view().lighting_channel == render::LightingChannel::Hdr {
            1
        } else {
            0
        },
    );
    app.set_lighting_sky_ambient(session.view().lighting_sky_ambient);
    app.set_lighting_quality(
        if session.view().lighting_quality == render::lighting::Quality::Fast {
            0
        } else {
            1
        },
    );
    app.set_lighting_exposure_ev(session.view().lighting_exposure_ev.to_string().into());
    app.set_material_playing(session.material_playing());
    app.set_material_animation_time(session.view().material_animation_time.to_string().into());
    app.set_fx_entity_index(i32::from(session.view().fx_entity_index));
    app.set_fx_updates(i32::from(session.view().fx_updates));
    let shape = session.view().fx_shape;
    app.set_fx_jitter(i32::from(session.view().fx_jitter));
    app.set_fx_age_ms(i32::from(shape.age_ms));
    app.set_fx_warp_index(shape.warp as i32);
    app.set_fx_warp_value(shape.value.to_string().into());
    app.set_fx_warp_label(
        match shape.warp {
            FxWarp::None => "",
            FxWarp::StretchX | FxWarp::StretchZ => "Factor",
            FxWarp::ShiftX | FxWarp::ShiftY | FxWarp::ShiftZ => "Offset",
        }
        .into(),
    );
    app.set_particle_preview_scope(match session.view().particle_preview {
        render::particle_preview::Scope::Off => 0,
        render::particle_preview::Scope::Selected => 1,
        render::particle_preview::Scope::All => 2,
    });
    app.set_particle_time(session.view().particle_time.to_string().into());
    app.set_particle_time_seconds(session.view().particle_time);
    app.set_additive_sprite_guides(session.view().additive_sprite_guides);
    app.set_show_tools(session.view().tool_textures);
    app.set_show_leak(session.view().leak_path);
    app.set_sky_preview(session.view().sky_preview);
    app.set_selection_outlines(session.view().selection_outlines);
    app.set_selection_tint(session.view().selection_tint);
    app.set_entity_images(session.view().entity_images);
    app.set_entity_model_guides(session.view().entity_model_guides);
    app.set_authored_models(session.view().authored_models);
    app.set_sprite_resources(session.view().sprite_resources);
    app.set_entity_helpers(session.view().entity_helpers);
    app.set_selection_bounds(session.view().selection_bounds);
    app.set_instance_contents(session.view().instance_contents);
    app.set_instance_contents_status(
        session.instance_contents_rendered_report()["summary"]
            .as_str()
            .unwrap_or("Instance contents have not been refreshed")
            .into(),
    );
    app.set_rope_preview(session.view().rope_preview);
    app.set_sky_channel(if session.view().sky_channel == render::sky::Channel::Hdr {
        1
    } else {
        0
    });
    app.set_sky_exposure_ev(session.view().sky_exposure_ev.to_string().into());
    app.set_rope_preview_status(
        session.rope_preview_state()["summary"]
            .as_str()
            .unwrap()
            .into(),
    );
}

fn refresh_sky_preview_status(app: &AppWindow, session: &mut Session) {
    app.set_sky3d_preview_status(
        session.sky3d_preview_state()["summary"]
            .as_str()
            .unwrap_or("3D sky has not been prepared")
            .into(),
    );
    let view = session.view();
    app.set_sky_preview_status(
        session
            .skybox_preview_for(view)
            .map_or_else(
                || "Set world skyname to select a 2D sky".to_owned(),
                |sky| sky.summary(),
            )
            .into(),
    );
}

fn reload_model_guides(app: AppWindow, shared: &SharedSession) {
    let mut session = lock(shared);
    let cancelled = session.refresh_model_assets(Actor::User);
    refresh_panel(&app, &mut session);
    app.set_message(if cancelled {
        "Model assets reloaded; preview snap to grid again".into()
    } else {
        "Model assets reloaded".into()
    });
}

fn prepare_scene_refresh(
    session: &mut Session,
    previous: render::SceneKey,
    options: &mut render::ViewOptions,
) -> Option<render::SceneKey> {
    session.preflight_carve_preview();
    session.preflight_terrain_removal_preview();
    session.preflight_face_terrain_context();
    session.preflight_instance_contents();
    session.preflight_sky3d_preview();
    session.poll_color_correction();
    session.poll_reference_images();
    session.preflight_compiled_visibility();
    session.preflight_compiled_details();
    session.preflight_baked_surfaces();
    session.preflight_compiled_prop_leaf_bounds();
    let view = session.view();
    let next = session.render_scene_key(view);
    if next == previous {
        return None;
    }
    *options = view;
    Some(next)
}

fn apply_material_animation_time(app: AppWindow, shared: &SharedSession, play: Option<bool>) {
    let update = (!app.get_material_playing())
        .then(|| app.get_material_animation_time().parse::<f64>())
        .transpose()
        .map(|value| editor_core::session::ViewUpdate {
            material_animation_time: value,
            ..Default::default()
        })
        .map_err(|_| "Material time requires a number of seconds".to_owned());
    apply_preview_view_update(app, shared, update, play);
}

fn apply_fx_sample(app: AppWindow, shared: &SharedSession, new_warp: bool) {
    let update = (|| {
        let &(warp, _) = FxWarp::ALL
            .get(app.get_fx_warp_index() as usize)
            .ok_or("Select an FX warp")?;
        let value = if new_warp {
            *warp.range().end()
        } else {
            app.get_fx_warp_value()
                .parse()
                .map_err(|_| "FX warp requires a number")?
        };
        Ok(editor_core::session::ViewUpdate {
            fx_entity_index: Some(app.get_fx_entity_index() as u16),
            fx_updates: Some(app.get_fx_updates() as u8),
            fx_jitter: Some(app.get_fx_jitter() as i8),
            fx_warp: Some((warp.name(), value)),
            fx_age_ms: Some(app.get_fx_age_ms() as u8),
            ..Default::default()
        })
    })();
    apply_preview_view_update(app, shared, update, None);
}

fn apply_particle_preview(app: AppWindow, shared: &SharedSession) {
    let update = (|| {
        let scope = match app.get_particle_preview_scope() {
            0 => "off",
            1 => "selected",
            2 => "all",
            _ => return Err("Choose Off, Selected or All for particle preview".into()),
        };
        let particle_time = (scope != "off")
            .then(|| {
                app.get_particle_time()
                    .parse::<f64>()
                    .map_err(|_| "Particle time requires a number of seconds".to_owned())
            })
            .transpose()?;
        Ok(editor_core::session::ViewUpdate {
            particle_preview: Some(scope),
            particle_time,
            ..Default::default()
        })
    })();
    apply_preview_view_update(app, shared, update, None);
}

fn apply_preview_view_update(
    app: AppWindow,
    shared: &SharedSession,
    update: Result<editor_core::session::ViewUpdate<'_>, String>,
    play: Option<bool>,
) {
    let mut session = lock(shared);
    let result = update.and_then(|update| session.apply_view_update(update, play));
    if let Err(error) = result {
        app.set_message(error.into());
    }
    refresh_view_controls(&app, &session);
}

fn apply_view_controls(app: AppWindow, shared: &SharedSession) {
    let mut session = lock(shared);
    let lighting_exposure = match app.get_lighting_exposure_ev().parse::<f64>() {
        Ok(value) => value,
        Err(_) => {
            app.set_lighting_error(
                "Lighting exposure must be finite and between -8 and 8 EV".into(),
            );
            refresh_view_controls(&app, &session);
            return;
        }
    };
    let mut view = match session.resolve_view_update(editor_core::session::ViewUpdate {
        instance_contents: Some(app.get_instance_contents()),
        lighting_preview: Some(app.get_lighting_preview()),
        lighting_channel: Some(if app.get_lighting_channel() == 1 {
            "hdr"
        } else {
            "ldr"
        }),
        lighting_sky_ambient: Some(app.get_lighting_sky_ambient()),
        lighting_quality: Some(if app.get_lighting_quality() == 0 {
            "fast"
        } else {
            "detail"
        }),
        lighting_exposure_ev: Some(lighting_exposure),
        normal_maps: Some(app.get_normal_maps()),
        surface_shading: Some(app.get_surface_shading()),
        additive_sprite_guides: Some(app.get_additive_sprite_guides()),
        entity_images: Some(app.get_entity_images()),
        authored_models: Some(app.get_authored_models()),
        sprite_resources: Some(app.get_sprite_resources()),
        entity_helpers: Some(app.get_entity_helpers()),
        selection_bounds: Some(app.get_selection_bounds()),
        ..Default::default()
    }) {
        Ok(view) => view,
        Err(error) => {
            app.set_lighting_error(error.clone().into());
            app.set_message(error.into());
            refresh_view_controls(&app, &session);
            return;
        }
    };
    view.tool_textures = app.get_show_tools();
    view.sky_preview = app.get_sky_preview();
    view.rope_preview = app.get_rope_preview();
    view.selection_outlines = app.get_selection_outlines();
    view.selection_tint = app.get_selection_tint();
    view.entity_images = app.get_entity_images();
    view.entity_model_guides = app.get_entity_model_guides();
    view.leak_path = app.get_show_leak();
    let exposure = app
        .get_sky_exposure_ev()
        .parse::<f64>()
        .map_err(|_| "HDR sky exposure must be finite and between -8 and 8 EV".to_owned());
    let channel = if app.get_sky_channel() == 1 {
        "hdr"
    } else {
        "ldr"
    };
    let view = match exposure
        .and_then(|exposure| session.sky_preview_options(view, Some(channel), Some(exposure)))
    {
        Ok(view) => view,
        Err(error) => {
            app.set_sky_preview_error(error.into());
            refresh_view_controls(&app, &session);
            return;
        }
    };
    app.set_sky_preview_error("".into());
    app.set_lighting_error("".into());
    if let Err(error) = session.set_view(view) {
        app.set_message(error.clone().into());
        app.set_sky_preview_error(error.into());
    }
    refresh_view_controls(&app, &session);
    refresh_sky_preview_status(&app, &mut session);
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn selection_presentation_text(session: &Session) -> String {
    let presentation = session.selection_presentation(session.view());
    if !presentation.counts_complete {
        return presentation.summary;
    }
    let counts = &presentation.counts;
    let mut categories: Vec<String> = [
        (counts.world_brushes, "world brush", "world brushes"),
        (counts.brush_entities, "brush entity", "brush entities"),
        (counts.point_entities, "point entity", "point entities"),
        (counts.faces, "face", "faces"),
        (counts.components, "component", "components"),
    ]
    .into_iter()
    .filter(|(count, _, _)| *count > 0)
    .map(|(count, one, many)| plural(count, one, many))
    .collect();
    if counts.child_brushes > 0 {
        categories.push(format!(
            "{} in {}",
            plural(counts.child_brushes, "child brush", "child brushes"),
            plural(counts.child_owners, "owner", "owners")
        ));
    }
    let mut lines = Vec::new();
    if categories.len() > 1 {
        lines.push(categories.join(" · "));
    }
    let sized = single_selected_entity(session)
        .and_then(|id| session.document().entity(id))
        .is_none_or(|entity| !entity.solids.is_empty() || entity.properties.get("model").is_some());
    if sized && let Some(size) = presentation.dimensions {
        let [x, y, z] = size.map(|value| (value * 1000.0).round() / 1000.0);
        lines.push(format!("Size · X {x} · Y {y} · Z {z}"));
    }
    if counts.hidden_or_outside_region > 0 {
        lines.push(format!(
            "In region {} · hidden/outside {}",
            counts.in_region, counts.hidden_or_outside_region
        ));
    }
    if let Some(error) = presentation.bounds_error {
        lines.push(error);
    }
    lines.join("\n")
}

fn inspector_current(app: &AppWindow, session: &mut Session) -> bool {
    if app.get_inspector_target() == session.selection_stamp().as_str() {
        return true;
    }
    refresh_panel(app, session);
    app.set_message("The selection changed. Check the Inspector and try again.".into());
    false
}

fn inspector_session<'a>(
    app: &AppWindow,
    shared: &'a SharedSession,
) -> Option<std::sync::MutexGuard<'a, Session>> {
    let mut session = lock(shared);
    inspector_current(app, &mut session).then_some(session)
}

fn show_inspector_tool(
    app: &AppWindow,
    shared: &SharedSession,
    initialize: impl FnOnce(&mut Session) -> Result<(), String>,
    show: impl FnOnce() -> Result<(), slint::PlatformError>,
) {
    let Some(mut session) = inspector_session(app, shared) else {
        return;
    };
    let result = initialize(&mut session);
    drop(session);
    if let Err(error) = result.and_then(|()| show().map_err(|error| error.to_string())) {
        app.set_message(error.into());
    }
}

fn refresh_entity_helper(app: &AppWindow, session: &Session) {
    let helper_report =
        single_selected_entity(session).and_then(|id| session.entity_helper_report(id).ok());
    app.set_has_fgd_model_guide(
        helper_report
            .as_ref()
            .and_then(|report| report.model_guide.as_ref())
            .is_some_and(|guide| {
                !matches!(
                    guide.suppression_reason,
                    Some(
                        "brush_or_nonpoint"
                            | "specialized_light"
                            | "specialized_rope"
                            | "specialized_helper"
                    )
                )
            }),
    );
    app.set_entity_helper_status(
        helper_report
            .map_or_else(String::new, |report| report.status)
            .into(),
    );
}

fn show_build_window(
    app: &AppWindow,
    ui: &SharedUi,
    show: impl FnOnce(&compile_ui::Controller, &SharedSession) -> Result<(), slint::PlatformError>,
) {
    let mut ui = ui.borrow_mut();
    if ui.compile_status.is_none() {
        match compile_ui::Controller::new_with_access(&ui.session, ui.document_access()) {
            Ok(controller) => {
                let app = app.as_weak();
                controller.bind_compile(move || {
                    if let Some(app) = app.upgrade() {
                        app.invoke_compile_map();
                    }
                });
                ui.compile_status = Some(controller);
            }
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        }
    }
    let controller = ui.compile_status.as_ref().unwrap();
    controller.set_aspect(app.get_viewport_width() / app.get_viewport_height().max(1.0));
    if let Err(error) = show(controller, &ui.session) {
        app.set_message(error.to_string().into());
    }
}

fn refresh_panel(app: &AppWindow, session: &mut Session) {
    refresh_clip(app, session);
    refresh_view_controls(app, session);
    refresh_sky_preview_status(app, session);
    app.set_fog_preview_status(session.fog_preview_summary().into());
    let doc = session.document();
    app.set_map_title(session.title().into());
    app.set_can_undo(doc.undo_labels().next().is_some());
    app.set_can_redo(doc.redo_labels().next().is_some());
    app.set_compiling(session.compiling());
    app.set_compile_region_label(session.compile_region_label().into());
    app.set_working_region_active(session.working_region_enabled());
    app.set_launching(session.launching());
    app.set_game_running(session.game_running());
    app.set_has_selection(!session.selection().is_empty());
    app.set_selection_presentation(selection_presentation_text(session).into());
    let helpers = session.helper_presentation(session.view());
    let errors = helpers["reported_errors"].as_u64().unwrap_or_default();
    app.set_helper_presentation_status(if errors == 0 {
        "".into()
    } else {
        format!("{errors} reported visual-resource errors · amber markers retained").into()
    });
    app.set_can_reshape(session.can_reshape_selection());
    app.set_whole_object_selection(
        !session.selection().is_empty()
            && session
                .require_root_objects(&session.selected_ids())
                .is_ok(),
    );
    app.set_face_mode(session.face_mode());
    app.set_has_faces(!session.selected_faces().is_empty());
    refresh_terrain_controls(app, session);
    app.set_can_sample_face(session.selected_faces().len() == 1);
    app.set_selection_pivot(
        session
            .selection_pivot(&session.selected_ids())
            .map(|pivot| format!("X {:.3} · Y {:.3} · Z {:.3}", pivot.x, pivot.y, pivot.z))
            .unwrap_or_default()
            .into(),
    );
    let (title, detail, properties) = selection_summary(session);
    let target = session.selection_stamp();
    let selection_changed = app.get_inspector_target() != target.as_str()
        || app.get_selection_title() != title
        || app.get_selection_detail() != detail;
    if selection_changed {
        let faces = session.selected_faces();
        let material = if let Some(face) = faces.first() {
            map_core::surface::side(doc, *face)
        } else {
            match session.selected_ids().as_slice() {
                [ObjectId::Solid(id)] => {
                    map_core::surface::solid(doc, *id).and_then(|solid| solid.sides.first())
                }
                [ObjectId::Entity(id)] => doc
                    .entity(*id)
                    .and_then(|entity| entity.solids.first())
                    .and_then(|solid| solid.sides.first()),
                _ => None,
            }
        };
        if let Some(side) = material {
            app.set_material(side.material.to_ascii_lowercase().into());
        }
    }
    app.set_selection_title(title.into());
    app.set_selection_detail(detail.into());
    app.set_inspector_target(target.into());
    app.set_entity_selected(properties.is_some());
    let selected_entity = single_selected_entity(session).and_then(|id| doc.entity(id));
    app.set_selection_kind(
        selected_entity
            .map_or("brush", |entity| {
                entities::object_icon(
                    entity.classname().unwrap_or_default(),
                    !entity.solids.is_empty(),
                )
            })
            .into(),
    );
    app.set_entity_connection_count(
        selected_entity
            .and_then(|entity| entity.connections.as_ref())
            .map_or(0, |connections| connections.len() as i32),
    );
    app.set_can_edit_instance_reference(session.editable_instance_reference().is_ok());
    refresh_entity_helper(app, session);
    app.set_can_cubemap_faces(session.selected_cubemap_helper().is_some());
    app.set_can_inspect_model(
        single_selected_entity(session)
            .and_then(|id| doc.entity(id))
            .is_some_and(|entity| {
                entity.solids.is_empty()
                    && entity
                        .properties
                        .get("model")
                        .is_some_and(|path| !path.trim().is_empty())
            }),
    );
    let entity_selection = app.get_whole_object_selection()
        && session
            .selection()
            .iter()
            .all(|id| matches!(id, ObjectId::Entity(_)));
    app.set_whole_entity_selection(entity_selection);
    app.set_brush_entity_selected(entity_selection && session.selection().iter().all(|id| {
        matches!(id, ObjectId::Entity(id) if doc.entity(*id).is_some_and(|entity| !entity.solids.is_empty()))
    }));
    app.set_can_tie(
        !session.selection().is_empty()
            && session
                .selection()
                .iter()
                .all(|id| matches!(id, ObjectId::Solid(solid) if doc.solid(*solid).is_some())),
    );
    app.set_can_apply_material(
        !session.selected_faces().is_empty()
            || session.selection().iter().any(|id| match id {
                ObjectId::Solid(_) => true,
                ObjectId::Entity(id) => doc
                    .entity(*id)
                    .is_some_and(|entity| !entity.solids.is_empty()),
            }),
    );
    app.set_entity_properties(ModelRc::new(VecModel::from(properties.unwrap_or_default())));
    let activity: Vec<Activity> = session
        .recent_log()
        .take(ACTIVITY_SHOWN)
        .map(|e| Activity {
            actor: e.actor.label().into(),
            text: e.text.clone().into(),
            time: activity_age(e.at).into(),
            tool: e.tool.clone().unwrap_or_default().into(),
        })
        .collect();
    app.set_activity(ModelRc::new(VecModel::from(activity)));
    if app.get_can_apply_material() {
        refresh_material_preview(app, session);
    }
    outliner::refresh(app, session);
}

fn activity_age(at: Instant) -> String {
    let seconds = at.elapsed().as_secs();
    match seconds {
        0..10 => "now".into(),
        10..60 => format!("{}s", seconds / 10 * 10),
        60..3600 => format!("{}m", seconds / 60),
        _ => format!("{}h", seconds / 3600),
    }
}

fn refresh_activity_ages(app: &AppWindow, session: &Session) {
    let rows = app.get_activity();
    for (index, entry) in session.recent_log().take(rows.row_count()).enumerate() {
        let Some(mut row) = rows.row_data(index) else {
            break;
        };
        let time = activity_age(entry.at);
        if row.time != time.as_str() {
            row.time = time.into();
            rows.set_row_data(index, row);
        }
    }
}

fn report(app: &AppWindow, result: Result<String, String>) {
    match result {
        Ok(message) | Err(message) => app.set_message(message.into()),
    }
}

pub(super) fn run(
    factory: editor_core::startup::Workspace,
    document: DocumentHandle,
    ctx: GpuContext,
    open_message: Option<Result<String, String>>,
    configure: impl FnOnce(
        mcp::WorkspaceUi,
    ) -> Result<(mcp::Workspace, String), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    workspace::run(factory, document, ctx, open_message, configure)
}

fn create_document_window(
    document: DocumentHandle,
    ctx: GpuContext,
    mcp_status: String,
    open_message: Option<Result<String, String>>,
    window: &slint::Window,
) -> Result<DocumentWindow, Box<dyn std::error::Error>> {
    let document_id = document.id();
    let app = editor_ui::new_document_view(window)?;
    app.set_mcp_status(mcp_status.into());
    app.set_stats(ctx.adapter.get_info().name.into());
    {
        let session = lock(document.session());
        workspace_defaults_ui::adopt_layout(&app, session.workspace_layout());
        let message = match (&open_message, session.game_error()) {
            (Some(result), _) => result.clone().unwrap_or_else(|e| e),
            (None, Some(error)) => error.to_owned(),
            (None, None) => format!("Game: {}", session.game().game_dir.display()),
        };
        app.set_message(message.into());
    }

    let ui = Rc::new(RefCell::new(Ui::for_document(document, ctx)));
    bind_view_panes(&app, &ui);

    root_callback!(app, ui, on_open_map, |app| open_dialog(&app.unwrap(), &ui));
    root_callback!(app, ui, on_import_brush_batch, |app| {
        brush_batch::import_dialog(&app.unwrap(), &ui)
    });
    root_callback!(app, ui, on_recent_maps, |app| {
        let app = app.unwrap();
        if ui.borrow().recent_maps_window.is_none() {
            match RecentMapsWindow::new() {
                Ok(window) => {
                    recent_maps_ui::bind_with_access(&window, &session_of(&ui), file_access(&ui));
                    ui.borrow_mut().recent_maps_window = Some(window);
                }
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui
            .borrow()
            .recent_maps_window
            .as_ref()
            .unwrap()
            .clone_strong();
        window.set_discard_changes(false);
        window.set_confirm_clear(false);
        window.set_message("".into());
        recent_maps_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_new_map, |app| new_map(&app.unwrap(), &ui));
    root_callback!(app, ui, on_save_map, |app| save(&app.unwrap(), &ui));
    root_callback!(app, ui, on_save_map_as, |app| save_as(&app.unwrap(), &ui));
    root_callback!(app, ui, on_history, |app| {
        let mut ui = ui.borrow_mut();
        if ui.history.is_none() {
            match history_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.history = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.history.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_saved_views, |app| {
        let mut ui = ui.borrow_mut();
        if ui.saved_views.is_none() {
            match saved_views_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.saved_views = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.saved_views.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_measurements, |app| {
        let mut ui = ui.borrow_mut();
        if ui.measurements.is_none() {
            match measurements_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.measurements = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let controller = ui.measurements.as_ref().unwrap();
        controller.set_viewport((
            app.unwrap().get_viewport_width().round().max(1.0) as u32,
            app.unwrap().get_viewport_height().round().max(1.0) as u32,
        ));
        if let Err(error) = controller.show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_grid_defaults, |app| {
        let mut ui = ui.borrow_mut();
        if ui.grid_defaults.is_none() {
            match grid_defaults_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.grid_defaults = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.grid_defaults.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_pivot_defaults, |app| {
        let mut ui = ui.borrow_mut();
        if ui.pivot_defaults.is_none() {
            match pivot_defaults_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.pivot_defaults = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.pivot_defaults.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    navigation_defaults_ui::bind_speed_with_access(&app, &file_access(&ui));
    root_callback!(app, ui, on_navigation_defaults, |app| {
        let mut ui = ui.borrow_mut();
        if ui.navigation_defaults.is_none() {
            match navigation_defaults_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.navigation_defaults = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .navigation_defaults
            .as_ref()
            .unwrap()
            .show(&lock(&ui.session))
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_content_profiles, |app| {
        let app = app.unwrap();
        let mut ui = ui.borrow_mut();
        if ui.content_profiles.is_none() {
            match content_profiles::Controller::new_with_access(&app, &ui.document_access()) {
                Ok(controller) => ui.content_profiles = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .content_profiles
            .as_ref()
            .unwrap()
            .show(&lock(&ui.session))
        {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_portable_map, |app| {
        let app = app.unwrap();
        let mut ui = ui.borrow_mut();
        if ui.portable_map.is_none() {
            match portable_map::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.portable_map = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.portable_map.as_ref().unwrap().show(&lock(&ui.session)) {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_content_refresh, |app| {
        let app = app.unwrap();
        let mut ui = ui.borrow_mut();
        if ui.content_refresh.is_none() {
            match content_refresh::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.content_refresh = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .content_refresh
            .as_ref()
            .unwrap()
            .show(&lock(&ui.session))
        {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_preview_defaults, |app| {
        let mut ui = ui.borrow_mut();
        if ui.preview_defaults.is_none() {
            match preview_defaults_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.preview_defaults = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .preview_defaults
            .as_ref()
            .unwrap()
            .show(&lock(&ui.session))
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_workspace_defaults, |app| {
        let app = app.unwrap();
        let mut ui = ui.borrow_mut();
        if ui.workspace_defaults.is_none() {
            match workspace_defaults_ui::Controller::new_with_access(&app, &ui.document_access()) {
                Ok(controller) => ui.workspace_defaults = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .workspace_defaults
            .as_ref()
            .unwrap()
            .show(&app, &lock(&ui.session))
        {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_selection_defaults, |app| {
        let mut ui = ui.borrow_mut();
        if ui.selection_defaults.is_none() {
            match selection_defaults_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.selection_defaults = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .selection_defaults
            .as_ref()
            .unwrap()
            .show(&lock(&ui.session))
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_keyboard_shortcuts, |app| {
        let mut ui = ui.borrow_mut();
        if ui.shortcuts.is_none() {
            match shortcuts_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.shortcuts = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.shortcuts.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_sky3d_preview, |app| {
        let mut ui = ui.borrow_mut();
        if ui.sky3d.is_none() {
            match sky3d_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.sky3d = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.sky3d.as_ref().unwrap().show(&mut lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_color_correction_preview, |app| {
        let mut ui = ui.borrow_mut();
        if ui.color_correction.is_none() {
            match color_correction_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.color_correction = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .color_correction
            .as_ref()
            .unwrap()
            .show(&mut lock(&ui.session))
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_reference_images, |app| {
        let mut ui = ui.borrow_mut();
        let aspect =
            app.unwrap().get_viewport_width() / app.unwrap().get_viewport_height().max(1.0);
        if ui.reference_images.is_none() {
            match reference_images_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.reference_images = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .reference_images
            .as_ref()
            .unwrap()
            .show(&mut lock(&ui.session), aspect)
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_arrange_physics, |app| {
        let app = app.unwrap();
        if ui.borrow().arrangement.is_none() {
            match arrangement::Controller::new(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().arrangement = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let state = ui.borrow();
        let controller = state.arrangement.as_ref().unwrap();
        if let Err(error) = controller.show(&lock(&state.session)) {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_model_animation, |app| {
        let app = app.unwrap();
        if ui.borrow().model_animation.is_none() {
            match model_animation::Controller::new(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().model_animation = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let state = ui.borrow();
        let controller = state.model_animation.as_ref().unwrap();
        if let Err(error) = controller.show(&lock(&state.session)) {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_place_rope, |app| {
        let app = app.unwrap();
        if ui.borrow().rope_placement.is_none() {
            match rope_placement_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => {
                    controller.window.on_browse_material({
                        let browse = material_browser(app.as_weak(), Rc::downgrade(&ui));
                        move || browse("@rope")
                    });
                    controller.window.on_applied({
                        let app = app.as_weak();
                        move || {
                            if let Some(app) = app.upgrade() {
                                app.set_message("Rope placed. View → Rope preview… → Enable rope preview, then Prepare preview shows the committed span.".into());
                            }
                        }
                    });
                    ui.borrow_mut().rope_placement = Some(controller);
                }
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let state = ui.borrow();
        let controller = state.rope_placement.as_ref().unwrap();
        controller.set_viewport((
            app.get_viewport_width().round().max(1.0) as u32,
            app.get_viewport_height().round().max(1.0) as u32,
        ));
        if let Err(error) = controller.show(&lock(&state.session)) {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_inspect_rope_preview, |app| {
        let mut ui = ui.borrow_mut();
        if ui.ropes.is_none() {
            match ropes::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.ropes = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.ropes.as_ref().unwrap().show(&mut lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_fog_preview, |app| {
        let mut ui = ui.borrow_mut();
        let active = app.unwrap().get_workspace_active();
        if ui.fog.is_none() {
            match fog_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.fog = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        ui.fog.as_ref().unwrap().set_active(active);
        if let Err(error) = ui.fog.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_build_status, |app; results| {
        show_build_window(&app.unwrap(), &ui, |controller, session| {
            controller.show(&lock(session), results)
        });
    });
    root_callback!(app, ui, on_inspect_build, |app; view| {
        show_build_window(&app.unwrap(), &ui, |controller, _| {
            controller.inspect(&view);
            Ok(())
        });
    });
    root_callback!(app, ui, on_cancel_build, |app| {
        let access = file_access(&ui);
        if let Ok(token) = app.unwrap().get_compile_token().parse() {
            report(
                &app.unwrap(),
                access
                    .cancel_compile(Actor::User, token)
                    .map(|_| "Cancelling compilation".into()),
            );
        }
    });
    root_callback!(app, ui, on_compile_map, |app| compile_map(
        &app.unwrap(),
        &ui,
        false
    ));
    root_callback!(app, ui, on_run_map, |app| compile_map(
        &app.unwrap(),
        &ui,
        true
    ));
    root_callback!(app, ui, on_game_log, |app| show_game_log(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_stop_game, |app| {
        if let Err(error) = lock(&session_of(&ui)).stop_game(Actor::User) {
            app.unwrap().set_message(error.into());
        }
    });
    root_callback!(app, ui, on_undo, |_app| drop(
        lock(&session_of(&ui)).undo(Actor::User)
    ));
    root_callback!(app, ui, on_redo, |_app| drop(
        lock(&session_of(&ui)).redo(Actor::User)
    ));
    root_callback!(app, ui, on_create_block, |app| create_block(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_projection_changed, |app; index| {
        change_view_panes(&app.unwrap(), &ui, |session| {
            session.set_view_pane_projection(
                Actor::User,
                session.active_view_pane(),
                pane_projection(index)?,
                None,
            )
        });
    });
    root_callback!(app, ui, on_spatial_changed, |app| spatial_changed(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_frame_selection, |app| frame_selection(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_apply_transform, |app| apply_transform(
        &app.unwrap(),
        &ui
    ));
    bind_clip_controls_with_access(&app, &file_access(&ui));
    bind_manipulation_controls_with_access(&app, &file_access(&ui));
    bind_pivot_pick_controls_with_access(&app, &file_access(&ui));
    selection_filters::bind(&app, &file_access(&ui));
    palette::bind(&app, &file_access(&ui));
    outliner::bind(&app, &file_access(&ui));
    editor_visibility::bind(&app, &file_access(&ui));
    root_callback!(app, ui, on_place_entity, |app| show_entity_window(
        &app.unwrap(),
        &ui,
        false
    ));
    root_callback!(app, ui, on_tie_entity, |app| show_entity_window(
        &app.unwrap(),
        &ui,
        true
    ));
    root_callback!(app, ui, on_move_to_world, |app| show_bulk_entities_window(
        &app.unwrap(),
        &ui,
        true
    ));
    root_callback!(app, ui, on_change_entity_class, |app| {
        show_bulk_entities_window(&app.unwrap(), &ui, false)
    });
    root_callback!(app, ui, on_bulk_connections, |app| {
        show_connection_batch_window(&app.unwrap(), &ui)
    });
    root_callback!(app, ui, on_duplicate_selection, |app| {
        let app = app.unwrap();
        let shared = session_of(&ui);
        let Some(mut session) = inspector_session(&app, &shared) else {
            return;
        };
        let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
        if let Err(error) = session.execute_editor_command(
            Actor::User,
            editor_core::shortcuts::Command::DuplicateSelection,
            aspect,
        ) {
            app.set_message(error.into());
        }
    });
    root_callback!(app, ui, on_delete_selection, |app| {
        let shared = session_of(&ui);
        let Some(mut session) = inspector_session(&app.unwrap(), &shared) else {
            return;
        };
        let ids = session.selected_ids();
        if ids.is_empty() {
            app.unwrap().set_message("Nothing selected".into());
        } else if let Err(error) = session.delete_objects(Actor::User, &ids) {
            app.unwrap().set_message(error.into());
        }
    });
    root_callback!(app, ui, on_selection_mode_changed, |_app; mode| lock(&session_of(&ui)).set_face_mode(mode == 1));
    root_callback!(app, ui, on_world_settings, |app| show_properties_window(
        &app.unwrap(),
        &ui,
        true
    ));
    root_callback!(app, ui, on_batch_properties, |app| show_properties_window(
        &app.unwrap(),
        &ui,
        false
    ));
    root_callback!(app, ui, on_object_report, |app| show_report_window(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_hollow_brushes, |app| {
        if ui.borrow().hollow_window.is_none() {
            match HollowWindow::new() {
                Ok(window) => {
                    hollow_ui::bind_with_access(&window, &file_access(&ui));
                    ui.borrow_mut().hollow_window = Some(window);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui.borrow().hollow_window.as_ref().unwrap().clone_strong();
        hollow_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_carve_brushes, |app| {
        if ui.borrow().carve_window.is_none() {
            match CarveWindow::new() {
                Ok(window) => {
                    carve_ui::bind_with_access(&window, &file_access(&ui));
                    window.on_choose_material({
                        let browse = material_browser(app.clone(), Rc::downgrade(&ui));
                        move || browse("@carve")
                    });
                    ui.borrow_mut().carve_window = Some(window);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui.borrow().carve_window.as_ref().unwrap().clone_strong();
        carve_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_merge_brushes, |app| {
        if ui.borrow().merge_window.is_none() {
            match MergeWindow::new() {
                Ok(window) => {
                    merge_ui::bind_with_access(&window, &file_access(&ui));
                    ui.borrow_mut().merge_window = Some(window);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui.borrow().merge_window.as_ref().unwrap().clone_strong();
        merge_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_brush_components, |app| {
        if ui.borrow().components_window.is_none() {
            match ComponentsWindow::new() {
                Ok(window) => {
                    components_ui::bind_with_access(&window, &file_access(&ui));
                    window.on_browse_partition_material({
                        let browse = material_browser(app.clone(), Rc::downgrade(&ui));
                        move || browse("@partition")
                    });
                    window.on_browse_extrusion_material({
                        let browse = material_browser(app.clone(), Rc::downgrade(&ui));
                        move || browse("@extrusion")
                    });
                    ui.borrow_mut().components_window = Some(window);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui
            .borrow()
            .components_window
            .as_ref()
            .unwrap()
            .clone_strong();
        components_ui::refresh(&window, &lock(&session_of(&ui)));
        components_ui::refresh_material_previews(&window, &lock(&session_of(&ui)));
        window.set_aspect(
            (app.unwrap().get_viewport_width() / app.unwrap().get_viewport_height().max(1.0))
                .max(0.01),
        );
        if let Err(error) = window.show() {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_pointfile, |app| {
        if ui.borrow().pointfile_window.is_none() {
            match PointfileWindow::new() {
                Ok(window) => {
                    pointfile_ui::bind_with_access(&window, &file_access(&ui));
                    ui.borrow_mut().pointfile_window = Some(window);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let app = app.unwrap();
        let window = ui
            .borrow()
            .pointfile_window
            .as_ref()
            .unwrap()
            .clone_strong();
        window
            .set_aspect((app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01));
        pointfile_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_map_statistics, |app| {
        if ui.borrow().statistics_window.is_none() {
            match StatisticsWindow::new() {
                Ok(window) => {
                    statistics_ui::bind_with_access(&window, &file_access(&ui));
                    ui.borrow_mut().statistics_window = Some(window);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui
            .borrow()
            .statistics_window
            .as_ref()
            .unwrap()
            .clone_strong();
        statistics_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_map_checks, |app| {
        let app = app.unwrap();
        if ui.borrow().checks_window.is_none() {
            match ChecksWindow::new() {
                Ok(window) => {
                    checks_ui::bind_with_access(&window, &file_access(&ui));
                    ui.borrow_mut().checks_window = Some(window);
                }
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui.borrow().checks_window.as_ref().unwrap().clone_strong();
        window
            .set_aspect((app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01));
        window.set_message("".into());
        checks_ui::refresh(&window, &lock(&session_of(&ui)));
        if window.get_report_token().is_empty() {
            window.invoke_run_checks();
        }
        if let Err(error) = window.show() {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_draw_polygon, |app| {
        let app = app.unwrap();
        if ui.borrow().polygon.is_none() {
            match polygon_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => {
                    controller.window.on_browse_material({
                        let browse = material_browser(app.as_weak(), Rc::downgrade(&ui));
                        move || browse("@polygon")
                    });
                    ui.borrow_mut().polygon = Some(controller);
                }
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let shared = session_of(&ui);
        let ui = ui.borrow();
        let controller = ui.polygon.as_ref().unwrap();
        controller
            .window
            .set_aspect(app.get_viewport_width() / app.get_viewport_height().max(1.0));
        match controller.initialize(&mut lock(&shared), &app.get_material()) {
            Ok(()) => {
                let _ = controller.window.show();
            }
            Err(error) => app.set_message(error.into()),
        }
    });
    root_callback!(app, ui, on_brush_shapes, |app| {
        let app = app.unwrap();
        if ui.borrow().primitive_window.is_none() {
            match PrimitiveWindow::new() {
                Ok(window) => {
                    primitive_ui::bind_with_access(&window, &file_access(&ui));
                    window.on_browse_material({
                        let browse = material_browser(app.as_weak(), Rc::downgrade(&ui));
                        move || browse("@primitive")
                    });
                    ui.borrow_mut().primitive_window = Some(window);
                }
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui
            .borrow()
            .primitive_window
            .as_ref()
            .unwrap()
            .clone_strong();
        window
            .set_aspect((app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01));
        primitive_ui::initialize(&window, &mut lock(&session_of(&ui)), &app.get_material());
        if let Err(error) = window.show() {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_design_context, |app| {
        let app = app.unwrap();
        if ui.borrow().context_window.is_none() {
            match ContextWindow::new() {
                Ok(window) => {
                    context_ui::bind_with_access(&window, &file_access(&ui));
                    ui.borrow_mut().context_window = Some(window);
                }
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui.borrow().context_window.as_ref().unwrap().clone_strong();
        window
            .set_aspect((app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01));
        window.set_message("".into());
        context_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_recovery, |app| {
        let app = app.unwrap();
        if ui.borrow().recovery_window.is_none() {
            match RecoveryWindow::new() {
                Ok(window) => {
                    recovery_ui::bind_with_access(&window, &session_of(&ui), file_access(&ui));
                    ui.borrow_mut().recovery_window = Some(window);
                }
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let window = ui.borrow().recovery_window.as_ref().unwrap().clone_strong();
        window.set_settings_dirty(false);
        window.set_discard_changes(false);
        window.set_confirm_delete(false);
        window.set_message("".into());
        recovery_ui::refresh(&window, &lock(&session_of(&ui)));
        if let Err(error) = window.show() {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_external_comparison, |app| {
        let app = app.unwrap();
        if ui.borrow().external_comparison.is_none() {
            match external_comparison::Controller::new(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().external_comparison = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let aspect = (app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01);
        if let Err(error) = ui
            .borrow()
            .external_comparison
            .as_ref()
            .unwrap()
            .show(aspect)
        {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_entity_gallery, |app| {
        let app = app.unwrap();
        if ui.borrow().entity_gallery.is_none() {
            match entity_gallery_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().entity_gallery = Some(controller),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let shared = session_of(&ui);
        let aspect = (app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01);
        if let Err(error) = ui
            .borrow()
            .entity_gallery
            .as_ref()
            .unwrap()
            .show(&lock(&shared), aspect)
        {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_entity_graph, |app| {
        let app = app.unwrap();
        if ui.borrow().entity_graph.is_none() {
            match entity_graph_ui::Form::new(&file_access(&ui)) {
                Ok(form) => ui.borrow_mut().entity_graph = Some(form),
                Err(error) => {
                    app.set_message(error.to_string().into());
                    return;
                }
            }
        }
        let shared = session_of(&ui);
        let aspect = (app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01);
        if let Err(error) = ui
            .borrow()
            .entity_graph
            .as_ref()
            .unwrap()
            .show(&lock(&shared), aspect)
        {
            app.set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_edit_connections, |app| show_connection_window(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_edit_face_textures, |app| show_surface_window(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_create_linked_path, |app| {
        let shared = session_of(&ui);
        if ui.borrow().linked_path.is_none() {
            match linked_path_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().linked_path = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .borrow()
            .linked_path
            .as_ref()
            .unwrap()
            .show(&lock(&shared))
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_cubemap_faces, |app| {
        let shared = session_of(&ui);
        if ui.borrow().cubemap.is_none() {
            match cubemap_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().cubemap = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let mut session = lock(&shared);
        if inspector_current(&app.unwrap(), &mut session)
            && let Err(error) = ui.borrow().cubemap.as_ref().unwrap().show(&session)
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_create_overlay, |app| {
        let shared = session_of(&ui);
        if ui.borrow().overlay.is_none() {
            match overlay_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => {
                    controller.window.on_browse_material({
                        let browse = material_browser(app.clone(), Rc::downgrade(&ui));
                        move || browse("@overlay")
                    });
                    ui.borrow_mut().overlay = Some(controller);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        if let Err(error) = ui
            .overlay
            .as_ref()
            .unwrap()
            .show(&mut lock(&shared), &app.unwrap().get_material())
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_select_volume, |app| {
        let shared = session_of(&ui);
        if ui.borrow().volume.is_none() {
            let viewport = app.clone();
            match volume_ui::Controller::new_with_access(&file_access(&ui), move || {
                let app = viewport.upgrade()?;
                Some((app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01))
            }) {
                Ok(controller) => ui.borrow_mut().volume = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.volume.as_ref().unwrap();
        controller.initialize(&mut lock(&shared));
        let _ = controller.window.show();
    });
    root_callback!(app, ui, on_map_face_group, |app| {
        let shared = session_of(&ui);
        if ui.borrow().surface_group.is_none() {
            match surface_group_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => {
                    controller.window.on_browse({
                        let browse = material_browser(app.clone(), Rc::downgrade(&ui));
                        move || browse("@group")
                    });
                    ui.borrow_mut().surface_group = Some(controller);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.surface_group.as_ref().unwrap();
        match controller.initialize(&mut lock(&shared)) {
            Ok(()) => {
                let _ = controller.window.show();
            }
            Err(error) => app.unwrap().set_message(error.into()),
        }
    });
    root_callback!(app, ui, on_replace_materials, |app| {
        let shared = session_of(&ui);
        if ui.borrow().material_replace.is_none() {
            match material_replace_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => {
                    controller.window.on_browse({
                        let browse = material_browser(app.clone(), Rc::downgrade(&ui));
                        move |replacement| {
                            browse(if replacement {
                                "@replace-target"
                            } else {
                                "@replace-source"
                            })
                        }
                    });
                    ui.borrow_mut().material_replace = Some(controller);
                }
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.material_replace.as_ref().unwrap();
        controller.initialize(&mut lock(&shared), &app.unwrap().get_material());
        let _ = controller.window.show();
    });
    bind_terrain_controls_with_access(&app, &file_access(&ui));
    root_callback!(app, ui, on_cancel_terrain_center_pick, |app| {
        if let Some(controller) = &ui.borrow().terrain {
            controller.cancel_center_pick();
        }
        app.unwrap().set_terrain_center_picking(false);
    });
    root_callback!(app, ui, on_cancel_terrain_handles, |app| {
        if let Some(controller) = &ui.borrow().terrain {
            controller.cancel_handles(&mut lock(&session_of(&ui)), true);
        }
        app.unwrap().set_terrain_handling(false);
    });
    root_callback!(app, ui, on_cancel_terrain_stroke, |app| {
        if let Some(controller) = &ui.borrow().terrain {
            controller.cancel_stroke(&mut lock(&session_of(&ui)));
        }
        app.unwrap().set_terrain_stroking(false);
    });
    root_callback!(app, ui, on_change_terrain_resolution, |app| {
        let shared = session_of(&ui);
        if ui.borrow().terrain.is_none() {
            match terrain_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().terrain = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.terrain.as_ref().unwrap();
        show_inspector_tool(
            &app.unwrap(),
            &shared,
            |session| controller.initialize(session),
            || controller.window.show(),
        );
    });
    root_callback!(app, ui, on_cancel_terrain_triangle_pick, |app| {
        if let Some(controller) = &ui.borrow().terrain_triangles {
            controller.cancel_pick();
        }
        app.unwrap().set_terrain_triangle_picking(false);
    });
    root_callback!(app, ui, on_edit_terrain_triangles, |app| {
        let shared = session_of(&ui);
        if ui.borrow().terrain_triangles.is_none() {
            match terrain_triangles_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().terrain_triangles = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.terrain_triangles.as_ref().unwrap();
        let app = app.unwrap();
        controller
            .window
            .set_aspect(app.get_viewport_width() / app.get_viewport_height().max(1.0));
        show_inspector_tool(
            &app,
            &shared,
            |session| controller.initialize(session),
            || controller.window.show(),
        );
    });
    root_callback!(app, ui, on_edit_face_lighting, |app| {
        let shared = session_of(&ui);
        if ui.borrow().lighting.is_none() {
            match lighting_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().lighting = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.lighting.as_ref().unwrap();
        show_inspector_tool(
            &app.unwrap(),
            &shared,
            |session| controller.initialize(session),
            || controller.window.show(),
        );
    });
    root_callback!(app, ui, on_sample_face_texture, |app| {
        let app = app.unwrap();
        let shared = session_of(&ui);
        let Some(mut session) = inspector_session(&app, &shared) else {
            return;
        };
        let result = match session.selected_faces().as_slice() {
            [face] => session.sample_face_texture(*face),
            _ => Err("Select exactly one source face.".into()),
        };
        app.set_message(match result {
            Ok(()) => "Texture sampled. Choose Paint texture or open Edit face textures.".into(),
            Err(error) => error.into(),
        });
    });
    root_callback!(app, ui, on_apply_material, |app| {
        let app = app.unwrap();
        let shared = session_of(&ui);
        let Some(mut session) = inspector_session(&app, &shared) else {
            return;
        };
        let targets = session.material_targets();
        if let Err(error) = session.apply_material(Actor::User, &targets, app.get_material().trim())
        {
            app.set_message(error.into());
        }
    });
    root_callback!(app, ui, on_browse_material, |app; key| show_material_window(&app.unwrap(), &ui, &key));
    root_callback!(app, ui, on_cancel_surface_pick, |app| {
        cancel_surface_pick(&app.unwrap(), &ui);
    });
    root_callback!(app, ui, on_cancel_overlay_handles, |app| {
        cancel_overlay_handles(&app.unwrap(), &ui);
    });
    root_callback!(app, ui, on_copy_objects, |app| copy_clipboard_selection(
        &app.unwrap(),
        &ui,
        false
    ));
    root_callback!(app, ui, on_cut_objects, |app| copy_clipboard_selection(
        &app.unwrap(),
        &ui,
        true
    ));
    root_callback!(app, ui, on_paste_objects, |app| {
        let shared = session_of(&ui);
        if ui.borrow().clipboard.is_none() {
            match clipboard_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().clipboard = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.clipboard.as_ref().unwrap();
        controller.initialize(&mut lock(&shared), true);
        let _ = controller.window.show();
    });
    root_callback!(app, ui, on_repeat_array, |app| {
        let shared = session_of(&ui);
        if ui.borrow().repeat.is_none() {
            match repeat_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().repeat = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.repeat.as_ref().unwrap();
        show_inspector_tool(
            &app.unwrap(),
            &shared,
            |session| controller.initialize(session),
            || controller.window.show(),
        );
    });
    root_callback!(app, ui, on_surface_scatter, |app| {
        let shared = session_of(&ui);
        if ui.borrow().repeat.is_none() {
            match repeat_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().repeat = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.repeat.as_ref().unwrap();
        match controller.initialize_scatter(&lock(&shared)) {
            Ok(()) => {
                let _ = controller.window.show();
            }
            Err(error) => app.unwrap().set_message(error.into()),
        }
    });
    root_callback!(app, ui, on_object_groups, |app| {
        let mut ui = ui.borrow_mut();
        if ui.object_groups.is_none() {
            match groups_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.object_groups = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.object_groups.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_working_region, |app| {
        let shared = session_of(&ui);
        if ui.borrow().working_region.is_none() {
            match working_region_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().working_region = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui
            .borrow()
            .working_region
            .as_ref()
            .unwrap()
            .show(&mut lock(&shared))
        {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    working_region_ui::bind_clear_with_access(&app, &file_access(&ui));
    root_callback!(app, ui, on_compile_region, |app| {
        let shared = session_of(&ui);
        if ui.borrow().compile_region.is_none() {
            let viewport = app.clone();
            match compile_region_ui::Controller::new_with_access(&file_access(&ui), move || {
                let app = viewport.upgrade()?;
                Some((app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01))
            }) {
                Ok(controller) => ui.borrow_mut().compile_region = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        if let Err(error) = ui.compile_region.as_ref().unwrap().show(&lock(&shared)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_layers, |app| {
        let mut ui = ui.borrow_mut();
        if ui.layers.is_none() {
            match layers_ui::Controller::new_with_access(&ui.document_access()) {
                Ok(controller) => ui.layers = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.layers.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_prefabs, |app| {
        let mut ui = ui.borrow_mut();
        if ui.prefabs.is_none() {
            match prefabs_ui::Controller::new_with_access(&ui.session, &ui.document_access()) {
                Ok(controller) => ui.prefabs = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        if let Err(error) = ui.prefabs.as_ref().unwrap().show(&lock(&ui.session)) {
            app.unwrap().set_message(error.to_string().into());
        }
    });
    root_callback!(app, ui, on_place_on_surface, |app| {
        let shared = session_of(&ui);
        if ui.borrow().placement.is_none() {
            match placement_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().placement = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.placement.as_ref().unwrap();
        controller.window.set_aspect(
            app.unwrap().get_viewport_width() / app.unwrap().get_viewport_height().max(1.0),
        );
        show_inspector_tool(
            &app.unwrap(),
            &shared,
            |session| controller.initialize(session),
            || controller.window.show(),
        );
    });
    root_callback!(app, ui, on_browse_particle, |app| {
        let shared = session_of(&ui);
        if ui.borrow().particles.is_none() {
            match particles_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().particles = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.particles.as_ref().unwrap();
        show_inspector_tool(
            &app.unwrap(),
            &shared,
            |session| controller.initialize_selected(session),
            || controller.window.show(),
        );
    });
    root_callback!(app, ui, on_browse_sound, |app; key| {
        let shared = session_of(&ui);
        if ui.borrow().sounds.is_none() {
            match sounds_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().sounds = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.sounds.as_ref().unwrap();
        show_inspector_tool(
            &app.unwrap(),
            &shared,
            |session| controller.initialize_selected(session, &key),
            || controller.window.show(),
        );
    });
    root_callback!(app, ui, on_browse_model, |app| {
        let shared = session_of(&ui);
        if ui.borrow().model_browser.is_none() {
            match model_browser_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().model_browser = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let controller = ui.model_browser.as_ref().unwrap();
        show_inspector_tool(
            &app.unwrap(),
            &shared,
            |session| controller.initialize_selected(session),
            || {
                if !controller.window.get_source_mixed()
                    && !controller.window.get_path().is_empty()
                    && !controller.window.get_can_apply()
                {
                    controller.window.invoke_preview_model();
                }
                controller.window.show()
            },
        );
    });
    root_callback!(
        app,
        ui,
        on_material_changed,
        |app| refresh_material_preview(&app.unwrap(), &mut lock(&session_of(&ui)))
    );
    root_callback!(app, ui, on_pick_color, |app; key| show_color_window(&app.unwrap(), &ui, &key));
    root_callback!(app, ui, on_property_component_edited, |app; key, index, value| {
        edit_inspected_entity(&app.unwrap(), &session_of(&ui), |session, id| {
            session.set_entity_component(Actor::User, id, &key, index as usize, &value)
        });
    });
    root_callback!(app, ui, on_bulk_rename, |app| show_bulk_rename_window(
        &app.unwrap(),
        &ui
    ));
    root_callback!(app, ui, on_edit_references, |app| show_rename_window(
        &app.unwrap(),
        &ui,
        None
    ));
    root_callback!(app, ui, on_property_edited, |app; key, value| {
        if key.trim().is_empty() {
            return;
        }
        if key.eq_ignore_ascii_case("targetname") {
            show_rename_window(&app.unwrap(), &ui, Some(value.to_string()));
            return;
        }
        edit_inspected_entity(&app.unwrap(), &session_of(&ui), |session, id| {
            session.set_entity_properties(Actor::User, id, &[(key.to_string(), Some(value.to_string()))])
        });
    });
    root_callback!(app, ui, on_property_removed, |app; key| {
        edit_inspected_entity(&app.unwrap(), &session_of(&ui), |session, id| {
            session.set_entity_properties(Actor::User, id, &[(key.to_string(), None)])
        });
    });
    root_callback!(app, ui, on_flag_toggled, |app; key, flag, checked| {
        edit_inspected_entity(&app.unwrap(), &session_of(&ui), |session, id| {
            let entity = session.document().entity(id).ok_or("The inspected entity no longer exists")?;
            let default = entity
                .classname()
                .and_then(|name| session.definitions().class(name))
                .and_then(|class| class.property(&key))
                .and_then(|property| property.default_value());
            let mask = entity
                .properties
                .get(&key)
                .or(default.as_deref())
                .unwrap_or("0")
                .parse::<u64>()
                .map_err(|error| error.to_string())?;
            let flag = flag.parse::<u64>().map_err(|error| error.to_string())?;
            let updated = if checked { mask | flag } else { mask & !flag };
            session.set_entity_properties(Actor::User, id, &[(key.to_string(), Some(updated.to_string()))])
        });
    });
    root_callback!(app, ui, on_surface_view_changed, |app| {
        let app = app.unwrap();
        let mode = render::SurfaceView::from_index(app.get_surface_view()).unwrap_or_default();
        let result =
            lock(&session_of(&ui)).set_surface_view(mode, app.get_smoothing_view_group() as u32);
        if let Err(error) = result {
            app.set_message(error.into());
        }
    });
    root_callback!(app, ui, on_inspect_model, |app| {
        let shared = session_of(&ui);
        if ui.borrow().model.is_none() {
            match model_ui::Controller::new_with_access(&file_access(&ui)) {
                Ok(controller) => ui.borrow_mut().model = Some(controller),
                Err(error) => {
                    app.unwrap().set_message(error.to_string().into());
                    return;
                }
            }
        }
        let ui = ui.borrow();
        let mut session = lock(&shared);
        if let Some(id) = inspected_entity(&app.unwrap(), &mut session) {
            let controller = ui.model.as_ref().unwrap();
            controller.window.set_aspect(
                app.unwrap().get_viewport_width() / app.unwrap().get_viewport_height().max(1.0),
            );
            controller.initialize(&mut session, id);
            let _ = controller.window.show();
        }
    });
    root_callback!(app, ui, on_reload_model_guides, |app| {
        reload_model_guides(app.unwrap(), &session_of(&ui));
    });
    root_callback!(app, ui, on_options_changed, |app| {
        apply_view_controls(app.unwrap(), &session_of(&ui));
    });
    root_callback!(app, ui, on_material_animation_time_changed, |app| {
        apply_material_animation_time(app.unwrap(), &session_of(&ui), None);
    });
    app.set_fx_warps(ModelRc::new(VecModel::from(Vec::from(
        FxWarp::ALL.map(|(_, label)| SharedString::from(label)),
    ))));
    root_callback!(app, ui, on_fx_sample_changed, |app; new_warp| {
        apply_fx_sample(app.unwrap(), &session_of(&ui), new_warp);
    });
    root_callback!(app, ui, on_material_playback_changed, |app; play| {
        apply_material_animation_time(app.unwrap(), &session_of(&ui), Some(play));
    });
    root_callback!(app, ui, on_particle_preview_changed, |app| {
        apply_particle_preview(app.unwrap(), &session_of(&ui));
    });
    let instance_contents = instance_contents::bind_with_access(&app, &file_access(&ui));
    let instance_reference = instance_reference::bind_with_access(&app, &file_access(&ui));
    let instance_extraction = instance_extraction::bind_with_access(&app, &file_access(&ui));
    app.on_shortcut_input_reset({
        let ui = Rc::downgrade(&ui);
        let app = app.as_weak();
        move || {
            if let Some(app) = app.upgrade() {
                pointer_lock::reset_keyboard(&app);
            }
            if let Some(ui) = ui.upgrade()
                && let Ok(mut ui) = ui.try_borrow_mut()
            {
                ui.viewport.clear_keyboard();
            }
        }
    });
    app.on_key({
        let scope = admission::Callback::new(&app, &ui, &file_access(&ui));
        move |text, down, repeat, control, shift, alt, meta| {
            scope.input(true, |app, ui| {
                route_shortcut_key(
                    &app,
                    &ui,
                    shortcut_input::ViewportKey {
                        text: &text,
                        down,
                        repeat,
                        control,
                        shift,
                        alt,
                        meta,
                    },
                )
            })
        }
    });
    app.on_mouse_button({
        let scope = admission::Callback::new(&app, &ui, &file_access(&ui));
        move |button, down, x, y, control, alt| scope.input((), |app, ui| {
            let viewport_size = (app.get_viewport_width(), app.get_viewport_height());
            let mut ui = ui.borrow_mut();
            let _ = synchronize_shortcut_input(&app, &mut ui.viewport);
            if down {
                ui.viewport.shortcut_input.reset();
            }
            if button == 0 && !down && ui.object_cycle.active() {
                let shared = ui.session.clone();
                let camera = ui.viewport.camera;
                let pointer = Pointer {
                    position: DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        viewport_size.0.round().max(1.0) as u32,
                        viewport_size.1.round().max(1.0) as u32,
                    ),
                };
                let mut session = lock(&shared);
                match ui.object_cycle.release(&mut session, camera, pointer) {
                    Ok(Some(message)) => app.set_message(message.into()),
                    Ok(None) => {}
                    Err(error) => app.set_message(error.into()),
                }
                refresh_interaction(&app, &session);
                return;
            }
            if button == 0 && down {
                ui.object_cycle = object_picking::Gesture::default();
            } else if button != 0 && down {
                ui.object_cycle.cancel();
            }
            if button == 0 && !down && ui.pick_release {
                ui.pick_release = false;
                return;
            }
            if button == 0 && down {
                let mut session = lock(&ui.session);
                let pointer = Pointer {
                    position: DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        viewport_size.0.round().max(1.0) as u32,
                        viewport_size.1.round().max(1.0) as u32,
                    ),
                };
                let consumed = pick_pivot_pixel(&app, &mut session, ui.viewport.camera, pointer);
                drop(session);
                if consumed {
                    ui.pick_release = true;
                    return;
                }
            }
            if button == 0 && overlay_handles_interactive(&app, &lock(&ui.session), ui.viewport.camera) {
                let Some(controller) = &ui.overlay else {
                    app.set_message("Open Overlay… and Review current draft before using shared corner handles.".into());
                    return;
                };
                let pointer = Pointer {
                    position: DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        viewport_size.0.round().max(1.0) as u32,
                        viewport_size.1.round().max(1.0) as u32,
                    ),
                };
                let mut session = lock(&ui.session);
                session.publish_camera(ui.viewport.camera);
                let result = if down {
                    controller.pick_handle(&mut session, pointer)
                } else if session.overlay_corner_handle_dragging() {
                    let move_error = controller.move_handle(&mut session, pointer).err();
                    controller.finish_handles(&mut session).map(|()| {
                        if let Some(error) = move_error {
                            app.set_message(format!("{error}. Review the last valid corner draft.").into());
                        }
                    })
                } else {
                    Ok(())
                };
                refresh_overlay_handle_controls(&app, &session, ui.viewport.camera);
                if let Err(error) = result {
                    app.set_message(error.into());
                }
                return;
            }
            let path_handling = !lock(&ui.session).linked_path()["preview"]["handles"].is_null();
            if button == 0 && path_handling {
                let Some(controller) = &ui.linked_path else {
                    app.set_message("Open Linked paths… and Review preview before moving nodes.".into());
                    return;
                };
                let pointer = Pointer {
                    position: DVec2::new(f64::from(x), f64::from(y)),
                    size: (viewport_size.0.round().max(1.0) as u32, viewport_size.1.round().max(1.0) as u32),
                };
                let mut session = lock(&ui.session);
                let result = if session.camera() != ui.viewport.camera {
                    Err("Viewport camera changed; choose Move handles again".into())
                } else {
                    controller.handle_pointer(&mut session, pointer, down)
                };
                if let Err(error) = result { app.set_message(error.into()); }
                refresh_interaction(&app, &session);
                return;
            }
            let path_picking = !lock(&ui.session).linked_path()["preview"]["picking"].is_null();
            if button == 0 && path_picking {
                if down {
                    ui.pick_release = true;
                    let Some(controller) = ui.linked_path.as_ref() else {
                        app.set_message("Open Linked paths… and Review preview before picking.".into());
                        return;
                    };
                    let mut session = lock(&ui.session);
                    let result = if session.camera() != ui.viewport.camera {
                        Err("Viewport camera changed; choose Pick position again".into())
                    } else {
                        controller.pick_at_pixel(&mut session,DVec2::new(f64::from(x),f64::from(y)),(viewport_size.0.round().max(1.0) as u32,viewport_size.1.round().max(1.0) as u32))
                    };
                    match result {
                        Ok(()) => app.set_message("Position picked into the path preview; Apply is still required.".into()),
                        Err(error) => { controller.window.set_message(error.clone().into()); app.set_message(error.into()); controller.refresh(&session); let _ = controller.window.show(); }
                    }
                    refresh_interaction(&app,&session);
                }
                return;
            }
            let measurement_picking =
                lock(&ui.session).measurement_picking();
            if button == 0 && measurement_picking {
                if down {
                    ui.pick_release = true;
                    if ui.measurements.is_none() {
                        match measurements_ui::Controller::new_with_access(&ui.document_access()) {
                            Ok(controller) => ui.measurements = Some(controller),
                            Err(error) => {
                                app.set_message(error.to_string().into());
                                return;
                            }
                        }
                    }
                    let controller = ui.measurements.as_ref().unwrap();
                    let mut session = lock(&ui.session);
                    let result = if session.camera() != ui.viewport.camera {
                        Err("Viewport camera changed; choose Pick start or Pick end again".into())
                    } else {
                        controller.pick_at_pixel(
                            &mut session,
                            DVec2::new(f64::from(x), f64::from(y)),
                            (
                                viewport_size.0.round().max(1.0) as u32,
                                viewport_size.1.round().max(1.0) as u32,
                            ),
                        )
                    };
                    match result {
                        Ok(()) => app.set_message(
                            "Measurement endpoint picked. Review the coordinates, then Apply or pick another endpoint.".into(),
                        ),
                        Err(error) => {
                            controller.window.set_message(error.clone().into());
                            app.set_message(error.into());
                            let _ = controller.show(&session);
                        }
                    }
                    refresh_interaction(&app, &session);
                }
                return;
            }
            let rope_report = lock(&ui.session).get_rope_placement();
            let rope_picking = !rope_report["draft"]["picking_endpoint"].is_null();
            if button == 0 && rope_picking {
                if down {
                    ui.pick_release = true;
                    if rope_report["draft"]["owner"] != Actor::User.label() {
                        app.set_message("Review shared placement in Place rope… before picking endpoints.".into());
                        return;
                    }
                    let Some(controller) = &ui.rope_placement else {
                        app.set_message("Open Place rope… and review shared placement before picking endpoints.".into());
                        return;
                    };
                    let mut session = lock(&ui.session);
                    let result = if session.camera() != ui.viewport.camera {
                        Err("Viewport camera changed; choose Pick start or Pick end again".into())
                    } else {
                        controller.pick_at_pixel(
                            &mut session,
                            DVec2::new(f64::from(x), f64::from(y)),
                            (
                                viewport_size.0.round().max(1.0) as u32,
                                viewport_size.1.round().max(1.0) as u32,
                            ),
                        )
                    };
                    if let Err(error) = result {
                        controller.report_error(&session, &error);
                        app.set_message(error.into());
                        let _ = controller.window.show();
                    } else {
                        app.set_message("Rope endpoint picked. Review the pending span, then Apply rope.".into());
                    }
                    refresh_interaction(&app, &session);
                }
                return;
            }
            let entity_picking =
                lock(&ui.session).get_entity_placement()["draft"]["picking"] == true;
            if button == 0 && entity_picking {
                if down {
                    ui.pick_release = true;
                    if ui.entity_placement.is_none() {
                        match entity_placement_ui::Controller::new_with_access(&ui.document_access()) {
                            Ok(controller) => ui.entity_placement = Some(controller),
                            Err(error) => {
                                app.set_message(error.to_string().into());
                                return;
                            }
                        }
                    }
                    let controller = ui.entity_placement.as_ref().unwrap();
                    let size = (viewport_size.0.max(1.0), viewport_size.1.max(1.0));
                    let (origin, direction) = ui.viewport.camera.ray(
                        2.0 * x / size.0 - 1.0,
                        1.0 - 2.0 * y / size.1,
                        size.0 / size.1,
                    );
                    let result = {
                        let mut session = lock(&ui.session);
                        controller.initialize(&session, "light");
                        controller.pick_at_ray(
                            &mut session,
                            Ray {
                                origin: origin.as_dvec3(),
                                direction: direction.as_dvec3(),
                            },
                        )
                    };
                    match result {
                        Ok(()) => {
                            let _ = controller.window.show();
                            app.set_message(
                                "Review the entity bounds, then Apply entity or Cancel.".into(),
                            );
                        }
                        Err(error) => {
                            if !controller.window.get_owned() {
                                let _ = controller.window.show();
                            }
                            app.set_message(error.into());
                        }
                    }
                }
                return;
            }
            let placement_picking = lock(&ui.session).surface_placement()["picking"] == true;
            if button == 0 && placement_picking {
                if down {
                    ui.pick_release = true;
                    if ui.placement.is_none() {
                        match placement_ui::Controller::new_with_access(&ui.document_access()) {
                            Ok(controller) => ui.placement = Some(controller),
                            Err(error) => {
                                app.set_message(error.to_string().into());
                                return;
                            }
                        }
                    }
                    let controller = ui.placement.as_ref().unwrap();
                    let size = (viewport_size.0.max(1.0), viewport_size.1.max(1.0));
                    controller.window.set_aspect(size.0 / size.1);
                    let (origin, direction) = ui.viewport.camera.ray(
                        2.0 * x / size.0 - 1.0,
                        1.0 - 2.0 * y / size.1,
                        size.0 / size.1,
                    );
                    let result = {
                        let mut session = lock(&ui.session);
                        controller.initialize(&mut session).and_then(|_| {
                            controller.pick_at_ray(
                                &mut session,
                                Ray {
                                    origin: origin.as_dvec3(),
                                    direction: direction.as_dvec3(),
                                },
                            )
                        })
                    };
                    match result {
                        Ok(()) => {
                            let _ = controller.window.show();
                            app.set_message(
                                "Review the surface placement, then Apply or Cancel.".into(),
                            );
                        }
                        Err(error) => app.set_message(error.into()),
                    }
                }
                return;
            }
            if button == 0
                && let Some(controller) = &ui.terrain
                && controller.is_handling()
            {
                let pointer = Pointer {
                    position: glam::DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        viewport_size.0.round().max(1.0) as u32,
                        viewport_size.1.round().max(1.0) as u32,
                    ),
                };
                let mut session = lock(&ui.session);
                session.publish_camera(ui.viewport.camera);
                let result = if down {
                    controller.begin_handle(&mut session, pointer)
                } else if controller.handle_dragging() {
                    controller
                        .update_handle(&mut session, pointer)
                        .and_then(|_| controller.finish_handle(&mut session))
                } else {
                    Ok(())
                };
                if !down {
                    controller.release_handle();
                }
                app.set_terrain_handling(controller.is_handling());
                app.set_message(
                    result
                        .err()
                        .unwrap_or_else(|| {
                            "Drag a terrain handle, then review with Apply or Cancel.".into()
                        })
                        .into(),
                );
                return;
            }
            if button == 0
                && ui
                    .terrain
                    .as_ref()
                    .is_some_and(|controller| controller.is_stroking())
            {
                let controller = ui.terrain.as_ref().unwrap();
                let mut session = lock(&ui.session);
                let result = if down {
                    let size = (viewport_size.0.max(1.0), viewport_size.1.max(1.0));
                    let (origin, direction) = ui.viewport.camera.ray(
                        2.0 * x / size.0 - 1.0,
                        1.0 - 2.0 * y / size.1,
                        size.0 / size.1,
                    );
                    controller
                        .update_stroke(
                            &mut session,
                            &Ray {
                                origin: origin.as_dvec3(),
                                direction: direction.as_dvec3(),
                            },
                        )
                        .map(|_| "Terrain stroke preview. Release to review.".to_owned())
                } else if controller.stroke_dragging() {
                    controller
                        .finish_stroke(&mut session)
                        .map(|_| "Terrain stroke ready for Apply or Cancel.".to_owned())
                } else {
                    Ok("Drag on visible selected terrain, or cancel the stroke.".to_owned())
                };
                app.set_terrain_stroking(controller.is_stroking());
                app.set_message(result.unwrap_or_else(|error| error).into());
                return;
            }
            if button == 0
                && ui
                    .terrain_triangles
                    .as_ref()
                    .is_some_and(|controller| controller.is_picking())
            {
                if down {
                    ui.pick_release = true;
                    let controller = ui.terrain_triangles.as_ref().unwrap();
                    let size = (viewport_size.0.max(1.0), viewport_size.1.max(1.0));
                    let (origin, direction) = ui.viewport.camera.ray(
                        2.0 * x / size.0 - 1.0,
                        1.0 - 2.0 * y / size.1,
                        size.0 / size.1,
                    );
                    let result = controller.select_at_ray(
                        &mut lock(&ui.session),
                        &Ray {
                            origin: origin.as_dvec3(),
                            direction: direction.as_dvec3(),
                        },
                    );
                    app.set_terrain_triangle_picking(controller.is_picking());
                    app.set_message(match result {
                        Ok(id) => {
                            let _ = controller.window.show();
                            format!("Selected terrain component {id}.").into()
                        }
                        Err(error) => error.into(),
                    });
                }
                return;
            }
            if button == 0
                && ui
                    .terrain
                    .as_ref()
                    .is_some_and(|controller| controller.is_picking())
            {
                if down {
                    ui.pick_release = true;
                    let controller = ui.terrain.as_ref().unwrap();
                    let size = (viewport_size.0.max(1.0), viewport_size.1.max(1.0));
                    let (origin, direction) = ui.viewport.camera.ray(
                        2.0 * x / size.0 - 1.0,
                        1.0 - 2.0 * y / size.1,
                        size.0 / size.1,
                    );
                    let result = controller.select_center(
                        &mut lock(&ui.session),
                        &Ray {
                            origin: origin.as_dvec3(),
                            direction: direction.as_dvec3(),
                        },
                    );
                    app.set_terrain_center_picking(controller.is_picking());
                    app.set_message(match result {
                        Ok(_) => {
                            "Brush center selected. Preview the edit in the terrain dialog.".into()
                        }
                        Err(error) => error.into(),
                    });
                    if !controller.is_picking() {
                        let _ = controller.window.show();
                    }
                }
                return;
            }
            if button != 0 && down && ui.interaction.active() {
                let shared = ui.session.clone();
                ui.interaction.cancel(&mut lock(&shared));
                refresh_interaction(&app, &lock(&shared));
            }
            if button != 0 && down && ui.clip_drag.take().is_some() {
                let mut session = lock(&ui.session);
                session.cancel_clip_preview();
                refresh_clip(&app, &session);
            }
            if button == 0 {
                let shared = ui.session.clone();
                let mut session = lock(&shared);
                let pointer = session::Pointer {
                    position: glam::DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        viewport_size.0.round().max(1.0) as u32,
                        viewport_size.1.round().max(1.0) as u32,
                    ),
                };
                if session.clip_points().is_some()
                    || (down && session.pick_clip_handle(pointer).is_some())
                    || session.clip_drag().is_some()
                    || (!down && ui.interaction.active() && session.clip_tool())
                {
                    session.publish_camera(ui.viewport.camera);
                    let result = if down {
                        ui.interaction.down(&mut session, pointer, control)
                    } else {
                        ui.interaction.up(&mut session, pointer)
                    };
                    if let Err(error) = result {
                        app.set_message(error.into());
                    }
                    refresh_clip(&app, &session);
                    return;
                }
                if down
                    && session.clip_tool()
                    && ui.viewport.camera.projection != Projection::Perspective
                {
                    if let Some(start) = plane_coordinates(
                        ui.viewport.camera,
                        (x, y),
                        viewport_size,
                        session.spatial().elevation,
                    ) {
                        session.cancel_clip_preview();
                        ui.clip_drag = Some(BrushDrag {
                            start,
                            epoch: session.clip_epoch(),
                            generation: session.document_generation(),
                            revision: session.document().revision(),
                            projection: ui.viewport.camera.projection,
                        });
                    }
                    return;
                }
                if !down && let Some(drag) = ui.clip_drag.take() {
                    if drag.epoch != session.clip_epoch() {
                        return;
                    }
                    let result = plane_coordinates(
                        ui.viewport.camera,
                        (x, y),
                        viewport_size,
                        session.spatial().elevation,
                    )
                    .ok_or("Viewport has no size".to_owned())
                    .and_then(|end| clip_drag_plane(&session, drag, end))
                    .and_then(|plane| preview_clip(&app, &mut session, plane));
                    if let Err(error) = result {
                        session.cancel_clip_preview();
                        refresh_clip(&app, &session);
                        app.set_message(error.into());
                    }
                    return;
                }
                if session.clip_tool() {
                    return;
                }
                if down
                    && session.spatial().draw_block
                    && ui.viewport.camera.projection != Projection::Perspective
                {
                    if let Some(start) = plane_coordinates(
                        ui.viewport.camera,
                        (x, y),
                        viewport_size,
                        session.spatial().elevation,
                    ) {
                        session.cancel_block_preview();
                        ui.brush_drag = Some(BrushDrag {
                            start,
                            epoch: session.brush_epoch(),
                            generation: session.document_generation(),
                            revision: session.document().revision(),
                            projection: ui.viewport.camera.projection,
                        });
                    }
                    return;
                }
                if !down && let Some(drag) = ui.brush_drag.take() {
                    let result = plane_coordinates(
                        ui.viewport.camera,
                        (x, y),
                        viewport_size,
                        session.spatial().elevation,
                    )
                    .ok_or_else(|| "Viewport has no size".to_string())
                    .and_then(|end| drag_bounds(&session, drag, end))
                    .and_then(|(mins, maxs)| {
                        session.create_block(Actor::User, mins, maxs, &app.get_material(), false)
                    });
                    session.cancel_block_preview();
                    if let Err(message) = result {
                        app.set_message(message.into());
                    }
                    return;
                }
            }
            if button == 0 {
                let shared = ui.session.clone();
                let mut session = lock(&shared);
                session.publish_camera(ui.viewport.camera);
                let pointer = Pointer {
                    position: DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        viewport_size.0.round().max(1.0) as u32,
                        viewport_size.1.round().max(1.0) as u32,
                    ),
                };
                if down {
                    let camera = ui.viewport.camera;
                    match ui
                        .object_cycle
                        .begin(&session, camera, pointer, control, alt)
                    {
                        Ok(true) => return,
                        Ok(false) => {}
                        Err(error) => {
                            app.set_message(error.into());
                            return;
                        }
                    }
                }
                let result = if down {
                    ui.interaction.down(&mut session, pointer, control)
                } else {
                    ui.interaction.up(&mut session, pointer)
                };
                refresh_interaction(&app, &session);
                match result {
                    Ok(true) => {
                        if !down {
                            ui.viewport
                                .mouse_button(button, down, (x, y), viewport_size, control);
                        }
                        return;
                    }
                    Err(error) => {
                        if !down {
                            ui.interaction.cancel(&mut session);
                            ui.viewport
                                .mouse_button(button, down, (x, y), viewport_size, control);
                        }
                        app.set_message(error.into());
                        return;
                    }
                    _ => {}
                }
            }
            let click = ui
                .viewport
                .mouse_button(button, down, (x, y), viewport_size, control);
            app.set_flying(ui.viewport.looking());
            let Some(click) = click else { return };
            let (origin, direction) =
                ui.viewport
                    .camera
                    .ray(click.ndc.0, click.ndc.1, click.aspect);
            let mut session = lock(&ui.session);
            let view = session.view();
            let hit = match session.pick_for_view(
                &Ray {
                    origin: origin.as_dvec3(),
                    direction: direction.as_dvec3(),
                },
                &ui.viewport.camera,
                view,
                Default::default(),
                true,
            ) {
                Ok(hit) => hit,
                Err(error) => {
                    app.set_message(error.into());
                    return;
                }
            };
            let result = if session.face_mode() {
                let face = hit.and_then(|hit| {
                    Some(map_core::surface::FaceId {
                        solid: hit.solid?,
                        side: hit.side?,
                    })
                });
                match (face, click.control) {
                    (Some(face), true) => session.select_faces(&[face], SelectMode::Toggle),
                    (Some(face), false) => session.select_faces(&[face], SelectMode::Replace),
                    (None, true) => Ok(()),
                    (None, false) => session.select_faces(&[], SelectMode::Replace),
                }
            } else {
                match (hit, click.control) {
                    (Some(hit), true) => session.select_picked_objects(&[hit.object], SelectMode::Toggle),
                    (Some(hit), false) => {
                        session.select_picked_objects(&[hit.object], SelectMode::Replace)
                    }
                    (None, true) => Ok(()),
                    (None, false) => session.select(&[], SelectMode::Replace),
                }
            };
            if let Err(message) = result {
                app.set_message(message.into());
            }
        })
    });
    app.on_mouse_moved({
        let scope = admission::Callback::new(&app, &ui, &file_access(&ui));
        move |x, y| {
            scope.input((), |app, ui| {
                let size = (app.get_viewport_width(), app.get_viewport_height());
                let mut ui = ui.borrow_mut();
                if !pointer_lock::relative(&app) {
                    ui.viewport.mouse_moved(x, y, size.1);
                }
                if ui.object_cycle.moved(Pointer {
                    position: DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        size.0.round().max(1.0) as u32,
                        size.1.round().max(1.0) as u32,
                    ),
                }) {
                    return;
                }
                if overlay_handles_interactive(&app, &lock(&ui.session), ui.viewport.camera) {
                    let mut session = lock(&ui.session);
                    session.publish_camera(ui.viewport.camera);
                    if session.overlay_corner_handle_dragging()
                        && let Some(controller) = &ui.overlay
                        && let Err(error) = controller.move_handle(
                            &mut session,
                            Pointer {
                                position: DVec2::new(f64::from(x), f64::from(y)),
                                size: (
                                    size.0.round().max(1.0) as u32,
                                    size.1.round().max(1.0) as u32,
                                ),
                            },
                        )
                    {
                        app.set_message(error.into());
                    }
                    return;
                }
                if !lock(&ui.session).linked_path()["preview"]["handles"].is_null() {
                    if let Some(controller) = &ui.linked_path {
                        let mut session = lock(&ui.session);
                        let result = if session.camera() != ui.viewport.camera {
                            Err("Viewport camera changed; choose Move handles again".into())
                        } else {
                            controller.move_handle(
                                &mut session,
                                Pointer {
                                    position: DVec2::new(f64::from(x), f64::from(y)),
                                    size: (
                                        size.0.round().max(1.0) as u32,
                                        size.1.round().max(1.0) as u32,
                                    ),
                                },
                            )
                        };
                        if let Err(error) = result {
                            app.set_message(error.into());
                        }
                    }
                    return;
                }
                if let Some(controller) = &ui.terrain
                    && controller.is_handling()
                {
                    if controller.handle_dragging() {
                        let pointer = Pointer {
                            position: glam::DVec2::new(f64::from(x), f64::from(y)),
                            size: (
                                size.0.round().max(1.0) as u32,
                                size.1.round().max(1.0) as u32,
                            ),
                        };
                        let mut session = lock(&ui.session);
                        session.publish_camera(ui.viewport.camera);
                        if let Err(error) = controller.update_handle(&mut session, pointer) {
                            app.set_message(error.into());
                        }
                    }
                    return;
                }
                if let Some(controller) = &ui.terrain
                    && controller.is_stroking()
                {
                    if controller.stroke_dragging() {
                        let size = (size.0.max(1.0), size.1.max(1.0));
                        let (origin, direction) = ui.viewport.camera.ray(
                            2.0 * x / size.0 - 1.0,
                            1.0 - 2.0 * y / size.1,
                            size.0 / size.1,
                        );
                        if let Err(error) = controller.update_stroke(
                            &mut lock(&ui.session),
                            &Ray {
                                origin: origin.as_dvec3(),
                                direction: direction.as_dvec3(),
                            },
                        ) {
                            app.set_message(error.into());
                        }
                    }
                    return;
                }
                if let Some(drag) = ui.clip_drag {
                    let shared = ui.session.clone();
                    let mut session = lock(&shared);
                    if drag.epoch != session.clip_epoch() {
                        ui.clip_drag = None;
                        return;
                    }
                    let result = plane_coordinates(
                        ui.viewport.camera,
                        (x, y),
                        size,
                        session.spatial().elevation,
                    )
                    .ok_or("Viewport has no size".to_owned())
                    .and_then(|end| clip_drag_plane(&session, drag, end))
                    .and_then(|plane| preview_clip(&app, &mut session, plane));
                    if result.is_err() {
                        session.clear_clip_preview();
                        refresh_clip(&app, &session);
                    }
                    if let Some(active) = &mut ui.clip_drag {
                        active.epoch = session.clip_epoch();
                    }
                }
                if let Some(drag) = ui.brush_drag {
                    let shared = ui.session.clone();
                    let mut session = lock(&shared);
                    if let Some(end) = plane_coordinates(
                        ui.viewport.camera,
                        (x, y),
                        size,
                        session.spatial().elevation,
                    ) {
                        match drag_bounds(&session, drag, end) {
                            Ok((mins, maxs)) => {
                                drop(session.preview_block(mins, maxs));
                            }
                            Err(_) => session.clear_block_preview(),
                        }
                    }
                }
                let shared = ui.session.clone();
                let mut session = lock(&shared);
                let pointer = Pointer {
                    position: DVec2::new(f64::from(x), f64::from(y)),
                    size: (
                        size.0.round().max(1.0) as u32,
                        size.1.round().max(1.0) as u32,
                    ),
                };
                if let Err(error) = ui.interaction.moved(&mut session, pointer) {
                    app.set_message(error.into());
                }
                refresh_interaction(&app, &session);
                if session.clip_tool() {
                    refresh_clip(&app, &session);
                }
            })
        }
    });
    app.on_wheel({
        let scope = admission::Callback::new(&app, &ui, &file_access(&ui));
        move |delta, x, y| {
            scope.input((), |app, ui| {
                let width = app.get_viewport_width().max(1.0);
                let height = app.get_viewport_height().max(1.0);
                let ndc = (x * 2.0 / width - 1.0, 1.0 - y * 2.0 / height);
                let mut ui = ui.borrow_mut();
                let speed_change = navigation_defaults_ui::wheel_speed(
                    &mut lock(&ui.session),
                    ui.viewport.camera.projection,
                    ui.viewport.looking(),
                    delta,
                );
                match speed_change {
                    Ok(true) => {
                        navigation_defaults_ui::refresh_speed(&app, &lock(&ui.session));
                        return;
                    }
                    Err(error) => {
                        app.set_message(error.into());
                        return;
                    }
                    Ok(false) => {}
                }
                ui.object_cycle.cancel();
                if ui.interaction.active() {
                    let shared = ui.session.clone();
                    ui.interaction.cancel(&mut lock(&shared));
                    refresh_interaction(&app, &lock(&shared));
                }
                if ui.clip_drag.take().is_some() {
                    let mut session = lock(&ui.session);
                    session.cancel_clip_preview();
                    refresh_clip(&app, &session);
                }
                ui.viewport.wheel(delta, ndc, width / height)
            })
        }
    });
    app.on_viewport_focus_lost({
        let scope = admission::Callback::new(&app, &ui, &file_access(&ui));
        let weak_app = app.as_weak();
        move || {
            scope.focus_lost(
                |app, ui| {
                    {
                        let mut ui = ui.borrow_mut();
                        ui.object_cycle.cancel();
                        let cancel_overlay = {
                            let session = lock(&ui.session);
                            overlay_handles_interactive(&app, &session, ui.viewport.camera)
                                && session.overlay_corner_handle_dragging()
                        };
                        if cancel_overlay && let Some(controller) = &ui.overlay {
                            let _ = controller.discard_handles(&mut lock(&ui.session));
                            app.set_overlay_handling(false);
                        }
                        let cancel_path = lock(&ui.session).linked_path()["preview"]["handles"]["dragging"] == true;
                        if cancel_path && let Some(controller) = &ui.linked_path {
                            let result = controller.discard_handles(&mut lock(&ui.session));
                            if let Err(error) = result { app.set_message(error.into()); }
                            app.set_linked_path_handling(false);
                        }
                        if let Some(controller) = &ui.terrain
                            && controller.is_stroking()
                            && controller.stroke_dragging()
                        {
                            controller.discard_stroke(&mut lock(&ui.session));
                            app.set_terrain_stroking(false);
                        }
                        if let Some(controller) = &ui.terrain
                            && controller.handle_dragging()
                        {
                            controller.cancel_handles(&mut lock(&ui.session), false);
                            app.set_terrain_handling(false);
                        }
                        if ui.interaction.active() {
                            let shared = ui.session.clone();
                            ui.interaction.cancel(&mut lock(&shared));
                            refresh_interaction(&app, &lock(&shared));
                        }
                    }
                    if ui.borrow_mut().clip_drag.take().is_some() {
                        lock(&session_of(&ui)).cancel_clip_preview();
                    }
                    lock(&session_of(&ui)).cancel_block_preview();
                },
                |ui| {
                    let mut ui = ui.borrow_mut();
                    if let Some(app) = weak_app.upgrade() {
                        release_pane_input(&app, &mut ui);
                    } else {
                        ui.viewport.release_all();
                        ui.pane_capture = None;
                    }
                },
            )
        }
    });

    let frame_timer = slint::Timer::default();
    let mut last_tick = Instant::now();
    frame_timer.start(slint::TimerMode::Repeated, Duration::from_millis(8), {
        let scope = admission::Callback::new(&app, &ui, &file_access(&ui));
        let weak = app.as_weak();
        move || {
            if weak.upgrade().is_none_or(|app| !app.get_workspace_active()) {
                last_tick = Instant::now();
                return;
            }
            scope.frame(|app, ui| {
                let now = Instant::now();
                let dt = (now - last_tick).as_secs_f32().min(0.1);
                last_tick = now;
                app.set_viewport_scale_factor(app.window().scale_factor());

                let ui = &mut *ui.borrow_mut();
                let fast = synchronize_shortcut_input(&app, &mut ui.viewport).unwrap_or(false);
                pointer_lock::sync(&app, ui.viewport.looking());
                if let Some((dx, dy)) = pointer_lock::take_delta(&app) {
                    ui.viewport.look_by(dx, dy, app.get_viewport_height());
                }
                let fly_speed = {
                    let session = lock(&ui.session);
                    ui.viewport.sync_shortcuts(session.shortcuts_stamp());
                    session.fly_speed()
                };
                if let Err(error) = ui.viewport.update(dt, fly_speed, fast) {
                    ui.viewport.clear_keyboard();
                    app.set_message(error.into());
                }
                let mut panel_dirty = false;
                let mut workspace_layout = None;
                {
                    let shared = ui.session.clone();
                    let mut session = lock(&shared);
                    session.advance_material_time();
                    session.poll_game();
                    session.preflight_rope_preview();
                    if let Some(controller) = &ui.ropes {
                        controller.refresh(&mut session);
                    }
                    if let Some(controller) = &ui.fog {
                        controller.refresh(&session);
                    }
                    app.set_fog_preview_status(session.fog_preview_summary().into());
                    app.set_rope_preview_status(session.rope_preview_summary().into());
                    let layout_serial = session.workspace_layout_serial();
                    if layout_serial != ui.seen_workspace_layout {
                        ui.seen_workspace_layout = layout_serial;
                        workspace_layout = Some(session.workspace_layout());
                    }
                    let navigation_serial = session.navigation_preferences_serial();
                    if navigation_serial != ui.seen_navigation {
                        ui.seen_navigation = navigation_serial;
                        navigation_defaults_ui::refresh_speed(&app, &session);
                    }
                    app.set_compile_label(session.compile_label().into());
                    app.set_compile_token(
                        session
                            .compile_token()
                            .map(|token| token.to_string())
                            .unwrap_or_default()
                            .into(),
                    );
                    app.set_compile_cancellable(session.compile_cancellable());
                    if ui
                        .clip_drag
                        .is_some_and(|drag| drag.epoch != session.clip_epoch())
                    {
                        ui.clip_drag = None;
                    }
                    if ui
                        .brush_drag
                        .is_some_and(|drag| drag.epoch != session.brush_epoch())
                    {
                        ui.brush_drag = None;
                    }
                    if session.materials().generation() != ui.seen_materials {
                        ui.seen_materials = session.materials().generation();
                        refresh_material_preview(&app, &mut session);
                        refresh_texture_brush_sample_assets(&app, &session);
                        if let Some(window) = &ui.primitive_window
                            && window.window().is_visible()
                        {
                            primitive_ui::refresh(window, &mut session);
                        }
                        if let Some(window) = &ui.components_window
                            && window.window().is_visible()
                        {
                            components_ui::refresh_material_previews(window, &session);
                        }
                        if let Some(window) = &ui.surface_window
                            && window.window().is_visible()
                        {
                            materials::refresh_surface_material(window, &session);
                        }
                        if let Some(controller) = &ui.surface_group
                            && controller.window.window().is_visible()
                        {
                            controller.refresh_material(&session);
                        }
                        if let Some(controller) = &ui.material_replace
                            && controller.window.window().is_visible()
                        {
                            controller.refresh_materials(&session);
                        }
                        if let Some(controller) = &ui.polygon
                            && controller.window.window().is_visible()
                        {
                            controller.refresh_material(&session);
                        }
                    }
                    if session.definitions_serial() != ui.seen_definitions
                        || session.definitions_status_serial() != ui.seen_definitions_status
                    {
                        ui.seen_definitions = session.definitions_serial();
                        ui.seen_definitions_status = session.definitions_status_serial();
                        if let Some(window) = &ui.entity_window {
                            refresh_entity_window(window, &session);
                        }
                        if let Some(window) = &ui.material_window
                            && window.window().is_visible()
                        {
                            refresh_material_catalog(window, &mut session);
                            refresh_material_window(window, &mut session);
                        }
                        if let Some(pickers) = &ui.property_pickers
                            && pickers.material.window().is_visible()
                        {
                            refresh_material_catalog(&pickers.material, &mut session);
                            refresh_material_window(&pickers.material, &mut session);
                        }
                        panel_dirty = true;
                    }
                    if session.camera_serial() != ui.seen_camera {
                        release_pane_input(&app, ui);
                        ui.seen_camera = session.camera_serial();
                        ui.viewport.camera = session.camera();
                        ui.viewport.redraw();
                        refresh_spatial(&app, &session);
                        refresh_exposure_controls(&app, &session);
                    } else {
                        session.publish_camera(ui.viewport.camera);
                    }
                    if session.view_layout_serial() != ui.seen_view_layout
                        && let Err(error) = sync_view_panes(&app, ui, &session)
                    {
                        app.set_message(error.into());
                    }
                    let previous_scene = ui.seen_scene;
                    if let Some(scene_key) = prepare_scene_refresh(
                        &mut session,
                        previous_scene,
                        &mut ui.viewport.options,
                    ) {
                        if scene_key.reference_images_serial
                            != previous_scene.reference_images_serial
                        {
                            app.set_reference_images_status(
                                session.reference_images_summary().into(),
                            );
                            if let Some(controller) = &ui.reference_images
                                && controller.window.window().is_visible()
                            {
                                controller.refresh_status(&mut session);
                            }
                        }
                        if session.scene_serial() != ui.seen_scene.serial {
                            ui.brush_drag = None;
                        }
                        ui.seen_scene = scene_key;
                        refresh_exposure_controls(&app, &session);
                        app.set_instance_contents(session.view().instance_contents);
                        let mesh = session.build_scene();
                        app.set_normal_map_status(mesh.normal_maps.summary().into());
                        app.set_lighting_status(mesh.lighting.report.summary().into());
                        app.set_instance_contents_status(
                            session.instance_contents_rendered_report()["summary"]
                                .as_str()
                                .unwrap_or("Instance contents unavailable")
                                .into(),
                        );
                        let mut preview_error = mesh.issue_summary();
                        app.set_material_effect_status(mesh.effect_summary().into());
                        if let Some(report) = session.material_reload_report()
                            && report.failed > 0
                        {
                            if !preview_error.is_empty() {
                                preview_error.push('\n');
                            }
                            preview_error.push_str(&report.summary);
                            if let Some(failure) = report.failures.first() {
                                preview_error.push_str(&format!(
                                    " · {}: {}",
                                    failure.material, failure.error
                                ));
                            }
                        }
                        let instance_contents_guard = session
                            .instance_contents_render_guard(session.view().instance_contents);
                        let uploaded = ui.viewport.set_scene(
                            &ui.ctx,
                            &mesh,
                            session.materials(),
                            instance_contents_guard,
                        );
                        if let Err(error) = uploaded {
                            clear_view_frames(&app, ui, &format!("Viewport unavailable: {error}"));
                            if !preview_error.is_empty() {
                                preview_error.push('\n');
                            }
                            preview_error.push_str(&format!("Viewport unavailable: {error}"));
                        }
                        app.set_preview_error(preview_error.into());
                        if let Some(controller) = &ui.volume
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.surface_group
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.material_replace
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.model_browser
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.particles
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.sounds
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&mut session);
                        }
                        if let Some(controller) = &ui.repeat
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.clipboard
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.placement
                            && (controller.window.window().is_visible() || controller.is_picking())
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.lighting
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.terrain
                            && (controller.window.window().is_visible()
                                || controller.is_stroking()
                                || controller.is_handling())
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.terrain_triangles
                            && (controller.window.window().is_visible() || controller.is_picking())
                        {
                            controller.refresh(&session);
                        }
                        if let Some(window) = &ui.surface_window
                            && window.window().is_visible()
                            && let Some(target) = &ui.surface_target
                        {
                            refresh_surface_dialog(window, &mut session, target);
                        }
                        app.set_show_tools(session.view().tool_textures);
                        app.set_sky_preview(session.view().sky_preview);
                        refresh_sky_preview_status(&app, &mut session);
                        app.set_surface_view(session.view().surface.index());
                        app.set_smoothing_view_group(session.view().smoothing_group as i32);
                        app.set_show_leak(session.view().leak_path);
                        panel_dirty = true;
                    }
                    ui.seen_favorites = refresh_shared_favorites(
                        ui.material_window.as_ref(),
                        &mut session,
                        ui.seen_favorites,
                    );
                    if session.selection_filter_revision() != ui.seen_selection_filters {
                        ui.seen_selection_filters = session.selection_filter_revision();
                        selection_filters::refresh(&app, &session);
                    }
                    if session.view_serial() != ui.seen_view {
                        if let Some(controller) = &ui.reference_images
                            && controller.window.window().is_visible()
                        {
                            controller.refresh_status(&mut session);
                        }
                        app.set_sky3d_preview_status(
                            session.sky3d_preview_state()["summary"]
                                .as_str()
                                .unwrap_or("3D sky has not been prepared")
                                .into(),
                        );
                        if let Some(controller) = &ui.sky3d
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&mut session);
                        }
                        ui.seen_view = session.view_serial();
                        refresh_view_controls(&app, &session);
                        app.set_fog_preview_status(session.fog_preview_summary().into());
                        app.set_working_region_active(session.working_region_enabled());
                        ui.viewport.options = session.view();
                        ui.viewport.redraw();
                        refresh_spatial(&app, &session);
                        refresh_texture_brush_sample(&app, &mut session);
                        if let Some(controller) = &ui.model_browser
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.particles
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.sounds
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&mut session);
                        }
                        if let Some(controller) = &ui.repeat
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.clipboard
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.placement
                            && (controller.window.window().is_visible() || controller.is_picking())
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.volume
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.surface_group
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.material_replace
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.lighting
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.terrain
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                        if let Some(controller) = &ui.terrain_triangles
                            && (controller.window.window().is_visible() || controller.is_picking())
                        {
                            controller.refresh(&session);
                        }
                        if let Some(window) = &ui.surface_window
                            && window.window().is_visible()
                        {
                            refresh_surface_sample(window, &mut session);
                        }
                        if let Some(window) = &ui.material_window
                            && window.window().is_visible()
                        {
                            refresh_material_catalog(window, &mut session);
                            refresh_material_window(window, &mut session);
                        }
                        app.set_show_tools(session.view().tool_textures);
                        app.set_sky_preview(session.view().sky_preview);
                        refresh_sky_preview_status(&app, &mut session);
                        app.set_surface_view(session.view().surface.index());
                        app.set_smoothing_view_group(session.view().smoothing_group as i32);
                        app.set_show_leak(session.view().leak_path);
                        if !session.spatial().draw_block {
                            ui.brush_drag = None;
                        }
                    }
                    if session.material_playing() {
                        let seconds = session.view().material_animation_time;
                        if ui.viewport.options.material_animation_time != seconds {
                            ui.viewport.options.material_animation_time = seconds;
                            ui.viewport.redraw();
                            app.set_material_animation_time(format!("{seconds:.3}").into());
                        }
                    }
                    if session.log_serial() != ui.seen_log {
                        ui.seen_log = session.log_serial();
                        if let Some(entry) = session.recent_log().next() {
                            app.set_message(
                                format!("{}: {}", entry.actor.label(), entry.text).into(),
                            );
                        }
                        panel_dirty = true;
                    }
                    if let Some(controller) = &ui.entity_gallery {
                        controller.refresh(
                            &session,
                            (app.get_viewport_width() / app.get_viewport_height().max(1.0))
                                .max(0.01),
                        );
                    }
                    if let Some(form) = &ui.entity_graph {
                        form.refresh_visible(
                            &session,
                            (app.get_viewport_width() / app.get_viewport_height().max(1.0))
                                .max(0.01),
                        );
                    }
                    let connections = (
                        session.connection_serial(),
                        session.scene_serial(),
                        session.definitions_serial(),
                    );
                    if connections != ui.seen_connections {
                        ui.seen_connections = connections;
                        if let Some(window) = &ui.connection_window
                            && window.window().is_visible()
                        {
                            connection_ui::refresh(window, &session);
                        }
                        if let Some(window) = &ui.connection_batch_window
                            && window.window().is_visible()
                        {
                            connection_ui::refresh_batch(window, &session);
                        }
                    }
                    if let Some(controller) = &ui.bulk_entities
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&session);
                    }

                    let management = (
                        session.management_serial(),
                        session.scene_serial(),
                        session.definitions_serial(),
                    );
                    let checks = (
                        session.map_check_serial(),
                        session.scene_serial(),
                        session.definitions_serial(),
                    );
                    if checks != ui.seen_checks {
                        ui.seen_checks = checks;
                        if let Some(window) = &ui.checks_window
                            && window.window().is_visible()
                        {
                            checks_ui::refresh(window, &session);
                        }
                    }
                    if session.primitive_serial() != ui.seen_primitive {
                        ui.seen_primitive = session.primitive_serial();
                        if let Some(window) = &ui.primitive_window
                            && window.window().is_visible()
                        {
                            primitive_ui::refresh(window, &mut session);
                        }
                        if let Some(controller) = &ui.polygon
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                    }
                    let context = (session.context_serial(), session.scene_serial());
                    if context != ui.seen_context {
                        ui.seen_context = context;
                        if let Some(window) = &ui.context_window
                            && window.window().is_visible()
                        {
                            context_ui::refresh(window, &session);
                        }
                    }
                    let recovery = (session.recovery_serial(), session.scene_serial());
                    let recent_maps = (
                        session.recent_maps_serial(),
                        session.scene_serial(),
                        session.view_serial(),
                    );
                    if recent_maps != ui.seen_recent_maps {
                        ui.seen_recent_maps = recent_maps;
                        if let Some(window) = &ui.recent_maps_window
                            && window.window().is_visible()
                        {
                            recent_maps_ui::refresh(window, &session);
                        }
                    }
                    if recovery != ui.seen_recovery {
                        ui.seen_recovery = recovery;
                        if let Some(window) = &ui.recovery_window
                            && window.window().is_visible()
                        {
                            recovery_ui::refresh(window, &session);
                        }
                    }
                    if management != ui.seen_management {
                        ui.seen_management = management;
                        if let Some(window) = &ui.properties_window
                            && window.window().is_visible()
                        {
                            management_ui::refresh_properties(window, &session);
                        }
                        if let Some(window) = &ui.report_window
                            && window.window().is_visible()
                        {
                            management_ui::refresh_report(window, &session);
                        }
                    }
                    let rename = (
                        session.rename_serial(),
                        session.scene_serial(),
                        session.definitions_serial(),
                    );
                    if rename != ui.seen_rename {
                        ui.seen_rename = rename;
                        if let Some(window) = &ui.rename_window
                            && window.window().is_visible()
                        {
                            rename_ui::refresh(window, &session);
                        }
                        if let Some(controller) = &ui.bulk_rename
                            && controller.window.window().is_visible()
                        {
                            controller.refresh(&session);
                        }
                    }
                    let appearance = (
                        session.view_serial(),
                        session.camera(),
                        session.view().material_animation_time,
                    );
                    let appearance_changed = (!session.material_playing()
                        || now.duration_since(ui.last_log_refresh) >= Duration::from_millis(500))
                        && ui.seen_appearance.replace(appearance) != Some(appearance);
                    if (appearance_changed || ui.seen_scene != previous_scene)
                        && let Some(controller) = &ui.model
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&session);
                    }
                    if panel_dirty {
                        refresh_panel(&app, &mut session);
                    } else if appearance_changed {
                        refresh_entity_helper(&app, &session);
                    }
                }

                if let Some(layout) = workspace_layout {
                    workspace_defaults_ui::adopt_layout(&app, layout);
                }

                if now.duration_since(ui.last_log_refresh) >= Duration::from_millis(500) {
                    ui.last_log_refresh = now;
                    if let Some(controller) = &ui.atlas
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    refresh_activity_ages(&app, &lock(&ui.session));
                    grid_defaults_ui::refresh_status(&app, &lock(&ui.session));
                    pivot_defaults_ui::refresh_status(&app, &lock(&ui.session));
                    app.set_preview_defaults_error(
                        lock(&ui.session).preview_preferences_error().is_some(),
                    );
                    {
                        let session = lock(&ui.session);
                        let state = session.workspace_preferences_state();
                        app.set_workspace_defaults_error(
                            !state["error"].is_null() || !state["storage_error"].is_null(),
                        );
                    }
                    app.set_selection_defaults_error(
                        lock(&ui.session).selection_preferences_error().is_some(),
                    );
                    shortcuts_ui::refresh_hint(&app, &lock(&ui.session));
                    if let Some(window) = &ui.hollow_window
                        && window.window().is_visible()
                    {
                        hollow_ui::refresh_changed(window, &lock(&ui.session));
                    }
                    if let Some(window) = &ui.carve_window
                        && window.window().is_visible()
                    {
                        carve_ui::refresh_changed(window, &lock(&ui.session));
                    }
                    if let Some(window) = &ui.merge_window
                        && window.window().is_visible()
                    {
                        merge_ui::refresh_changed(window, &lock(&ui.session));
                    }
                    if let Some(window) = &ui.components_window
                        && window.window().is_visible()
                    {
                        window.set_aspect(
                            (app.get_viewport_width() / app.get_viewport_height().max(1.0))
                                .max(0.01),
                        );
                        components_ui::refresh_changed(window, &lock(&ui.session));
                    }
                    if let Some(window) = &ui.pointfile_window
                        && window.window().is_visible()
                    {
                        window.set_aspect(
                            (app.get_viewport_width() / app.get_viewport_height().max(1.0))
                                .max(0.01),
                        );
                        pointfile_ui::refresh_changed(window, &lock(&ui.session));
                    }
                    if let Some(window) = &ui.statistics_window
                        && window.window().is_visible()
                    {
                        statistics_ui::refresh_changed(window, &lock(&ui.session));
                    }
                    if let Some(controller) = &ui.object_groups
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.working_region
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&mut lock(&ui.session));
                    }
                    if let Some(controller) = &ui.compile_region
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.overlay
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.linked_path
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.cubemap
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.layers
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.prefabs {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.history
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.saved_views
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.measurements
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.grid_defaults
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.pivot_defaults
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.navigation_defaults
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.content_profiles
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.content_refresh
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.preview_defaults
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.workspace_defaults
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&app, &lock(&ui.session));
                    }
                    if let Some(controller) = &ui.selection_defaults
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.shortcuts
                        && controller.window.window().is_visible()
                    {
                        controller.refresh(&lock(&ui.session));
                    }
                    if let Some(controller) = &ui.sounds
                        && controller.window.window().is_visible()
                    {
                        controller.refresh_playback(&mut lock(&ui.session));
                    }
                    if let Some(controller) = &ui.compile_status
                        && controller.is_visible()
                    {
                        controller.set_aspect(
                            app.get_viewport_width() / app.get_viewport_height().max(1.0),
                        );
                        controller.refresh_visible(&lock(&ui.session));
                    }
                    if let Some(window) = &ui.game_log_window {
                        let text = lock(&ui.session)
                            .game_log(game::DEFAULT_LOG_LINES)
                            .map(|log| log.text())
                            .unwrap_or_else(|error| error);
                        window.set_content(text.into());
                    }
                }

                let entity_picking =
                    lock(&ui.session).get_entity_placement()["draft"]["picking"] == true;
                let rope_picking =
                    !lock(&ui.session).get_rope_placement()["draft"]["picking_endpoint"].is_null();
                let measurement_picking = lock(&ui.session).measurement_picking();
                if let Some(controller) = &ui.overlay {
                    controller.set_viewport((
                        app.get_viewport_width().round().max(1.0) as u32,
                        app.get_viewport_height().round().max(1.0) as u32,
                    ));
                }
                refresh_overlay_handle_controls(&app, &lock(&ui.session), ui.viewport.camera);
                refresh_pivot_pick_controls(&app, &lock(&ui.session), ui.viewport.camera);
                if let Some(controller) = &ui.linked_path {
                    controller.set_viewport((
                        app.get_viewport_width().round().max(1.0) as u32,
                        app.get_viewport_height().round().max(1.0) as u32,
                    ));
                }
                let path_picking = !lock(&ui.session).linked_path()["preview"]["picking"].is_null();
                let path_handling =
                    !lock(&ui.session).linked_path()["preview"]["handles"].is_null();
                app.set_linked_path_handling(path_handling);
                if let Some(controller) = &ui.measurements {
                    controller.set_viewport((
                        app.get_viewport_width().round().max(1.0) as u32,
                        app.get_viewport_height().round().max(1.0) as u32,
                    ));
                }
                app.set_surface_picking(
                    lock(&ui.session).surface_placement()["picking"] == true
                        || entity_picking
                        || rope_picking
                        || measurement_picking
                        || path_picking,
                );
                if let Some(controller) = &ui.entity_placement
                    && controller.window.window().is_visible()
                {
                    controller.refresh(&lock(&ui.session));
                }
                if let Some(controller) = &ui.rope_placement {
                    controller.set_viewport((
                        app.get_viewport_width().round().max(1.0) as u32,
                        app.get_viewport_height().round().max(1.0) as u32,
                    ));
                    controller.refresh(&lock(&ui.session));
                }
                app.set_terrain_triangle_picking(
                    ui.terrain_triangles
                        .as_ref()
                        .is_some_and(|controller| controller.is_picking()),
                );
                app.set_terrain_center_picking(
                    ui.terrain
                        .as_ref()
                        .is_some_and(|controller| controller.is_picking()),
                );
                app.set_terrain_stroking(
                    ui.terrain
                        .as_ref()
                        .is_some_and(|controller| controller.is_stroking()),
                );
                app.set_terrain_handling(
                    ui.terrain
                        .as_ref()
                        .is_some_and(|controller| controller.is_handling()),
                );
                let scale = app.window().scale_factor();
                let canvas = (
                    app.get_viewport_canvas_pixel_width().max(0) as u32,
                    app.get_viewport_canvas_pixel_height().max(0) as u32,
                );
                let sizes = app.get_viewport_pane_sizes();
                let shared = ui.session.clone();
                let mut session = lock(&shared);
                let requests = session
                    .visible_view_panes()
                    .into_iter()
                    .map(|pane| {
                        let size = sizes
                            .iter()
                            .find(|size| usize::try_from(size.id).ok() == Some(pane.index));
                        viewport::PaneRender {
                            index: pane.index,
                            camera: pane.camera,
                            size: size.map_or((0, 0), |size| {
                                (
                                    size.pixel_width.max(0) as u32,
                                    size.pixel_height.max(0) as u32,
                                )
                            }),
                        }
                    })
                    .collect::<Vec<_>>();
                let frames = ui.viewport.render_panes(
                    &ui.ctx,
                    &requests,
                    ui.active_view_pane,
                    scale,
                    canvas,
                    &mut session,
                );
                for frame in frames {
                    ui.pane_images[frame.index] = requests
                        .iter()
                        .find(|request| request.index == frame.index)
                        .filter(|_| frame.image.size().width > 0)
                        .map(|request| PaneImage {
                            camera: request.camera,
                            scene: ui.seen_scene,
                            size: request.size,
                            far_z: frame.far_z,
                        });
                    let mut row = ui.view_panes.row_data(frame.index).unwrap_or_default();
                    if frame.index == ui.active_view_pane {
                        app.set_frame(frame.image.clone());
                    }
                    row.frame = frame.image;
                    row.error = frame.error.unwrap_or_default().into();
                    ui.view_panes.set_row_data(frame.index, row);
                }
                drop(session);
                app.set_sky3d_render_error(ui.viewport.sky3d_error().unwrap_or_default().into());
                app.set_color_correction_error(
                    ui.viewport
                        .color_correction_error()
                        .unwrap_or_default()
                        .into(),
                );
                let c = &ui.viewport.camera;
                let status = if c.projection == Projection::Perspective {
                    format!(
                        "{:.0} {:.0} {:.0}  yaw {:.0}° pitch {:.0}°  speed {:.0}",
                        c.position.x,
                        c.position.y,
                        c.position.z,
                        c.yaw_degrees,
                        c.pitch_degrees,
                        fly_speed
                    )
                } else {
                    let center = c.position + c.forward() * render::Camera::ORTHO_DISTANCE;
                    format!(
                        "{} view · center {:.1} {:.1} {:.1} · {:.1} units tall",
                        c.projection.name(),
                        center.x,
                        center.y,
                        center.z,
                        c.ortho_height
                    )
                };
                app.set_camera(status.into());
            })
        }
    });

    Ok(DocumentWindow::new(
        document_id,
        app,
        ui,
        frame_timer,
        instance_contents,
        instance_reference,
        instance_extraction,
    ))
}

pub(crate) use entities::{object_icon, property_row};
pub(crate) use materials::{
    bind_material_reload_with_access, bind_material_search_input, common_face_number,
    load_more_materials, preview_image, refresh_material_catalog, refresh_material_window,
    review_material_choice,
};
