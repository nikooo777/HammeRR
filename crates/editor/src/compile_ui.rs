use crate::present::Present;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::CompileWindow;
use crate::runtime::{DocumentAccess, DocumentContinuation, SharedSession, lock};
use crate::session::compilation::BuildSettingsUpdate;
use crate::session::outside_changes::changed_while_typing;
use crate::session::{Actor, Session};

mod baked_lightmaps;
mod baked_prop_samples;
mod baked_prop_vertices;
mod baked_surfaces;
mod brush_texture_shadows;
mod capture;
mod compiled_details;
mod compiled_lights;
mod compiled_visibility;
mod diagnostics;
mod inspection_text;

mod lighting_progress;
mod lighting_work;
mod prop_vertex_lighting;

mod sky_packing;
mod static_prop_packing;
mod water_packing;

pub struct Controller {
    pub window: CompileWindow,
    token: Rc<Cell<Option<u64>>>,
    recipes: Rc<RefCell<RecipeForm>>,
    capture: capture::Form,
    baked_lightmaps: baked_lightmaps::Form,
    baked_prop_vertices: baked_prop_vertices::Form,
    baked_surfaces: baked_surfaces::Form,
    compiled_lights: compiled_lights::Form,
    compiled_details: compiled_details::Form,
    compiled_visibility: compiled_visibility::Form,
}

#[derive(Default)]
struct RecipeForm {
    revision: u64,
    registry_revision: u64,
    selected: Option<String>,
    /// What the name field was given.
    shown_name: String,
    rows: Vec<String>,
}

#[derive(Clone, Copy)]
enum RecipeAction {
    Apply,
    Save,
    Replace,
    Rename,
    Delete,
    Reload,
}

fn admitted(
    window: &slint::Weak<CompileWindow>,
    target: &DocumentContinuation,
    body: impl FnOnce(CompileWindow, &SharedSession),
) {
    let Some(window) = window.upgrade() else {
        return;
    };
    let result = target.upgrade().and_then(|target| {
        target.with_shared(|shared| {
            body(window.clone_strong(), shared);
            Ok(())
        })
    });
    if let Err(error) = result {
        window.set_message(error.into());
    }
}

pub(crate) fn append_instance_helpers(summary: &mut String, stats: &serde_json::Value) {
    if let Some(n) = stats["region_excluded"].as_u64().filter(|&count| count > 0) {
        summary.push_str(&format!("\nExcluded by child regions: {n}"));
    }
    let mut has_props = false;
    for (key, label) in [
        ("static_props", "static props"),
        ("runtime_props", "runtime props"),
    ] {
        if let Some(n) = stats[key].as_u64().filter(|&count| count > 0) {
            summary.push_str(&format!(
                "\nExpanded {label}: {n} · before parent region filtering"
            ));
            has_props = true;
        }
    }
    if has_props {
        summary.push('\n');
        summary.push_str(editor_core::session::instance_contents::PROP_PREVIEW_REASON);
    }
    for (key, label, _, reason) in editor_core::session::instance_contents::HELPER_PREVIEWS {
        if let Some(n) = stats[key].as_u64().filter(|&count| count > 0) {
            summary.push_str(&format!(
                "\n{label}: {n} · before parent region filtering\n{reason}"
            ));
        }
    }
}

fn hdr_lighting_details(stats: &serde_json::Value) -> String {
    let hdr = &stats["hdr"];
    if !hdr.is_object() {
        return String::new();
    }
    format!(
        "\nHDR baked lighting: {} faces · {} samples · {} light sources · {} bytes\nHDR light styles: {} · {} styled faces · {} lightmaps\nHDR brush entity lightmaps: {} models · {} faces\nHDR normal-map lighting: {} faces · {} directional maps\nHDR indirect light: {} · {} rays · {} samples lit · {} work units\nHDR brush entity bounce: {} faces · {} samples lit\nHDR model ambient: {} probes · {} bytes\nHDR native map data: {}\nLighting work: LDR {} · HDR {} · Shared total {}",
        hdr["lighting_faces"].as_u64().unwrap_or_default(),
        hdr["lightmap_samples"].as_u64().unwrap_or_default(),
        hdr["world_lights"].as_u64().unwrap_or_default(),
        hdr["lighting_bytes"].as_u64().unwrap_or_default(),
        hdr["light_styles"].as_u64().unwrap_or_default(),
        hdr["styled_faces"].as_u64().unwrap_or_default(),
        hdr["light_style_maps"].as_u64().unwrap_or_default(),
        hdr["lit_brush_models"].as_u64().unwrap_or_default(),
        hdr["model_lighting_faces"].as_u64().unwrap_or_default(),
        hdr["bump_faces"].as_u64().unwrap_or_default(),
        hdr["bump_lightmaps"].as_u64().unwrap_or_default(),
        compiler::bounce_label(hdr["bounces"].as_u64().unwrap_or_default() as u8),
        hdr["bounce_rays"].as_u64().unwrap_or_default(),
        hdr["bounce_samples"].as_u64().unwrap_or_default(),
        hdr["bounce_work"].as_u64().unwrap_or_default(),
        hdr["model_bounce_faces"].as_u64().unwrap_or_default(),
        hdr["model_bounce_samples"].as_u64().unwrap_or_default(),
        hdr["ambient_samples"].as_u64().unwrap_or_default(),
        hdr["ambient_bytes"].as_u64().unwrap_or_default(),
        if hdr["map_data_present"] == true {
            "HDR data ready"
        } else {
            "HDR unavailable: incomplete map data"
        },
        stats["lighting_work"].as_u64().unwrap_or_default(),
        hdr["lighting_work"].as_u64().unwrap_or_default(),
        stats["lighting_total_work"].as_u64().unwrap_or_default(),
    )
}

fn terrain_normal_input_details(stats: &serde_json::Value) -> String {
    let inputs = &stats["terrain_normal_inputs"];
    if !inputs.is_object() {
        return String::new();
    }
    let mode = inputs["mode"]
        .as_str()
        .and_then(|mode| compiler::TerrainLightingNormals::parse(mode).ok());
    let mut details = format!(
        "\nTerrain lighting normals: {} · {}\nTerrain normal inputs: {} displacements · {} samples\nReceiver sampling: {}",
        mode.map(|mode| mode.label()).unwrap_or("unavailable"),
        inputs["status"].as_str().unwrap_or("unavailable"),
        inputs["displacement_count"],
        inputs["sample_count"],
        match inputs["sampling"].as_str() {
            Some(value) if value == compiler::TerrainLightingNormals::NativeClient.sampling() =>
                "cell centers for direct light, luxel endpoints for bounces",
            Some(value) if value == compiler::TerrainLightingNormals::Authored.sampling() =>
                "triangle barycentric, then normalize",
            _ => "unavailable",
        }
    );
    let native = &inputs["native"];
    if native.is_object() {
        let signature = native["cpu_signature"]
            .as_u64()
            .map(|value| format!("0x{value:08x}"))
            .unwrap_or_else(|| "unavailable".into());
        let probes = native["rsqrt_probe_bits"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .map(|value| {
                        value
                            .as_u64()
                            .map(|value| format!("0x{value:08x}"))
                            .unwrap_or_else(|| "unavailable".into())
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| "unavailable".into());
        details.push_str(&format!(
            "\nNative normal profile: position {} · basis {} · FTZ {} · DAZ {}\nNative normal CPU: {} · {} · signature {signature}\nRSQRTSS probe bits: {probes}\nN input SHA-256: {}\nNative normal work: {} used · {} kernel limit\nNative normal scratch plan: {} bytes · caller reservation: {} bytes\nRetained native catalog: {} bytes",
            native["position_rounding"].as_str().unwrap_or("unavailable"), native["basis_rounding"].as_str().unwrap_or("unavailable"),
            native["flush_to_zero"], native["denormals_are_zero"],
            native["cpu_brand"].as_str().unwrap_or("unavailable"), native["cpu_vendor"].as_str().unwrap_or("unavailable"),
            native["normal_sha256"].as_str().unwrap_or("unavailable"), native["work_units"], native["kernel_work_limit_units"],
            native["scratch_reserved_bytes"], native["caller_scratch_reserved_bytes"], native["retained_bytes"]
        ));
    }
    details
}

fn material_emission_details(stats: &serde_json::Value) -> String {
    let emission = &stats["material_emission"];
    let mut details = String::new();
    if let Some(policy) = emission["visibility_policy"].as_str() {
        let label = match policy {
            "sampled_segments" => "Sampled segments",
            "exact_byte_coverage_original_plane_native_axial_or_rational_boundary_kernel"
            | "exact_byte_coverage_original_plane_native_axial_or_rational_bernstein_kernel" => {
                "Exact byte coverage · native axial / rational oblique integration"
            }
            "exact_byte_coverage_convex_hull_and_mesh_triangle_topology_bounded_kernel_conversion" => {
                "Exact byte-coverage hulls and mesh triangles"
            }
            "exact_binary_cutout_convex_hull_and_mesh_triangle_topology_bounded_kernel_conversion" => {
                "Exact opaque and cutout hulls and mesh triangles"
            }
            "exact_opaque_convex_hull_and_mesh_triangle_topology_bounded_kernel_conversion" => {
                "Exact opaque hulls and mesh triangles"
            }
            "exact_opaque_convex_hull_and_terrain_triangle_topology_bounded_kernel_conversion" => {
                "Exact opaque hulls and terrain triangles"
            }
            "exact_opaque_convex_hull_topology_bounded_kernel_conversion" => {
                "Exact opaque convex hulls"
            }
            "exact_axis_aligned_opaque_hull_topology_bounded_kernel_conversion" => {
                "Exact axis-aligned opaque hulls"
            }
            other => other,
        };
        details.push_str(&format!("\nEmission visibility policy: {label}"));
        if policy != "sampled_segments"
            && let (Some(maximum), Some(total)) = (
                emission["maximum_visibility_conversion_error"].as_f64(),
                emission["total_visibility_conversion_error"].as_f64(),
            )
        {
            details.push_str(&format!(
                "\nNative fragment conversion bound (dimensionless): max/receiver {maximum:e} · total {total:e}"
            ));
        }
        if policy != "sampled_segments" {
            for (key, label) in [
                (
                    "channel_native_integration_cells",
                    "Native axial integration cells",
                ),
                (
                    "channel_rational_integration_cells",
                    "Rational oblique integration cells",
                ),
                (
                    "channel_rational_numeric_work",
                    "Rational numeric work units",
                ),
            ] {
                if let Some((ldr, hdr)) = emission[key]
                    .as_array()
                    .filter(|values| values.len() == 2)
                    .and_then(|values| Some((values[0].as_u64()?, values[1].as_u64()?)))
                {
                    details.push_str(&format!("\n{label}: LDR {ldr} · HDR {hdr}"));
                }
            }
            for (maximum, total, label) in [
                (
                    "channel_maximum_rational_integral_error",
                    "channel_total_rational_integral_error",
                    "Rational numerical enclosure bound",
                ),
                (
                    "channel_maximum_visibility_integral_error",
                    "channel_total_visibility_integral_error",
                    "Conversion + rational enclosure bound",
                ),
            ] {
                if let (Some(maximum), Some(total)) = (
                    emission[maximum]
                        .as_array()
                        .filter(|values| values.len() == 2),
                    emission[total]
                        .as_array()
                        .filter(|values| values.len() == 2),
                ) && let (Some(ldr_max), Some(ldr_total), Some(hdr_max), Some(hdr_total)) = (
                    maximum[0].as_f64(),
                    total[0].as_f64(),
                    maximum[1].as_f64(),
                    total[1].as_f64(),
                ) {
                    details.push_str(&format!("\n{label}, before radiance: LDR max/receiver {ldr_max:e} · total {ldr_total:e}; HDR max/receiver {hdr_max:e} · total {hdr_total:e}"));
                }
            }
            if emission["visibility_integral_error_scope"].is_string() {
                details.push_str(
                    "\nBounds exclude legacy native arithmetic and final lighting scaling.",
                );
            }
        }
    }
    if let Some((ldr, hdr)) = emission["native_surface_lights"]
        .as_array()
        .filter(|counts| counts.len() == 2)
        .and_then(|counts| Some((counts[0].as_u64()?, counts[1].as_u64()?)))
    {
        details.push_str(&format!(
            "\nNative emission surface lights: LDR {ldr} · HDR {hdr}"
        ));
    }
    details
}

fn visibility_details(stats: &serde_json::Value) -> String {
    let Some(count) = stats["clusters"].as_u64() else {
        return String::new();
    };
    let solved = stats["visibility_solved_clusters"]
        .as_u64()
        .unwrap_or(count);
    let portals = stats["visibility_portals"].as_u64().unwrap_or_default();
    let removed = stats["visibility_removed_pairs"]
        .as_u64()
        .unwrap_or_default();
    let workers = stats["visibility_workers"].as_u64().unwrap_or(1);
    let mut text = format!(
        "\nVisibility: {count} emitted clusters · {solved} solved leaf clusters · {portals} leaf portals · Workers: {workers} · {removed} leaf-cluster pairs removed before authored grouping"
    );
    if stats["viscluster_helpers"].as_u64().unwrap_or_default() > 0 {
        text += &format!(
            "\nAuthored visclusters: {} helpers · {} effective groups · {} grouped leaves · Visibility may expand; solver cost is unchanged",
            stats["viscluster_helpers"].as_u64().unwrap_or_default(),
            stats["viscluster_groups"].as_u64().unwrap_or_default(),
            stats["viscluster_grouped_leaves"]
                .as_u64()
                .unwrap_or_default()
        );
    }
    text
}

fn refresh_current_settings(window: &CompileWindow, session: &Session) {
    let settings = session.compile_settings();
    let postprocess_choice = settings["postprocess_order_choices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|choice| choice["name"] == settings["postprocess_order"]);
    window.set_selected_postprocess_order(
        postprocess_choice
            .and_then(|choice| choice["label"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window.set_postprocess_plan(
        settings["postprocess_plan"]["summary"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    sky_packing::refresh(window, session);
    window.set_radar_overview(session.compile_options().radar_overview.setting().into());
    water_packing::refresh(window, session);
    static_prop_packing::refresh(window, session);
    prop_vertex_lighting::refresh(window, session);
    brush_texture_shadows::refresh(window, session);
    window.set_refine_ambient_probes(settings["refine_ambient_probes"] == true);
    let refinement = &settings["ambient_probe_refinement"];
    window.set_ambient_probe_refinement_enabled(
        settings["editable"] == true && refinement["available"] == true,
    );
    window.set_ambient_probe_refinement_unavailable(
        refinement["unavailable_reason"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    window.set_generate_reflections(settings["generate_reflections"] == true);
    window.set_reflection_bounces(session.compile_options().reflection_bounces.into());
    let choices = settings["choices"].as_array().cloned().unwrap_or_default();
    let choice = choices
        .iter()
        .position(|choice| choice["name"] == settings["lighting"])
        .unwrap_or_default() as i32;
    window.set_lighting_choice(choice);
    window.set_selected_lighting(
        choices[choice as usize]["label"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    window.set_lighting_enabled(settings["editable"].as_bool().unwrap_or(false));
    let terrain_normal_choice = settings["terrain_lighting_normals_choices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|choice| choice["name"] == settings["terrain_lighting_normals"]);
    window.set_selected_terrain_normals(
        terrain_normal_choice
            .and_then(|choice| choice["label"].as_str())
            .unwrap_or_default()
            .into(),
    );
    let mut terrain_description = terrain_normal_choice
        .and_then(|choice| choice["description"].as_str())
        .unwrap_or_default()
        .to_owned();
    if compiler::LightingMode::parse(settings["lighting"].as_str().unwrap_or_default())
        .is_ok_and(|mode| !mode.performs_lighting())
    {
        terrain_description.push_str(
            " Choose Direct LDR or Direct LDR + HDR before selecting Native client normals.",
        );
    }
    window.set_terrain_normals_description(terrain_description.into());
    let physics_choices = settings["physics_choices"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let physics_choice = physics_choices
        .iter()
        .position(|choice| choice["name"] == settings["physics"])
        .unwrap_or_default();
    window.set_selected_physics(
        physics_choices[physics_choice]["label"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    window.set_physics_description(
        physics_choices[physics_choice]["description"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    let sky_choice = settings["sky_choices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|choice| choice["name"] == settings["sky_quality"]);
    window.set_selected_sky_quality(
        sky_choice
            .and_then(|choice| choice["label"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window.set_sky_enabled(
        settings["editable"].as_bool().unwrap_or(false)
            && compiler::LightingMode::parse(settings["lighting"].as_str().unwrap_or_default())
                .is_ok_and(compiler::LightingMode::performs_lighting),
    );
    window.set_smoothing_angle(settings["smoothing_angle"].as_u64().unwrap_or_default() as i32);
    let work_limit = lighting_work::millions(session.compile_options().lighting_work_limit);
    window.set_stored_work_limit(work_limit.as_str().into());
    if !window.get_lighting_work_limit_editing() {
        window.set_lighting_work_limit_millions(work_limit.into());
    }
    let bounce_choice = settings["bounce_choices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|choice| choice["bounces"] == settings["bounces"]);
    window.set_selected_bounces(
        bounce_choice
            .and_then(|choice| choice["label"].as_str())
            .unwrap_or_default()
            .into(),
    );
    let styled = &settings["styled_model_lighting"];
    window.set_styled_model_bounces(settings["styled_model_bounces"] == true);
    window.set_styled_model_bounces_enabled(
        settings["editable"] == true && styled["available"] == true,
    );
    window.set_styled_model_bounces_unavailable(
        styled["unavailable_reason"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
    window.set_styled_model_bounces_description(
        styled["description"].as_str().unwrap_or_default().into(),
    );
    let visibility_choice = settings["visibility_choices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|choice| choice["name"] == settings["visibility"]);
    window.set_selected_visibility(
        visibility_choice
            .and_then(|choice| choice["label"].as_str())
            .unwrap_or_default()
            .into(),
    );
    window.set_visibility_description(
        visibility_choice
            .and_then(|choice| choice["description"].as_str())
            .unwrap_or_default()
            .into(),
    );
}

/// Built-in recipes cannot be renamed, so their name is not in the field.
fn show_recipe_name(window: &CompileWindow, form: &mut RecipeForm, recipe: &serde_json::Value) {
    let name = recipe["name"]
        .as_str()
        .filter(|_| recipe["builtin"] != true);
    form.shown_name = name.unwrap_or_default().to_owned();
    window.set_recipe_name(form.shown_name.as_str().into());
}

fn refresh_recipes(window: &CompileWindow, session: &Session, form: &RefCell<RecipeForm>) {
    refresh_current_settings(window, session);
    let (state, registry_revision) = session.build_recipes_observation();
    let mut form = form.borrow_mut();
    let revision = state["revision"].as_u64().unwrap_or_default();
    if form.registry_revision != registry_revision || form.revision == 0 {
        form.registry_revision = registry_revision;
        let entries = state["recipes"].as_array().cloned().unwrap_or_default();
        form.rows = entries
            .iter()
            .filter_map(|entry| entry["id"].as_str().map(str::to_owned))
            .collect();
        window.set_recipe_names(
            Rc::new(slint::VecModel::from(
                entries
                    .iter()
                    .map(|entry| {
                        slint::SharedString::from(entry["name"].as_str().unwrap_or_default())
                    })
                    .collect::<Vec<_>>(),
            ))
            .into(),
        );
        let selected = entries
            .iter()
            .find(|entry| entry["id"].as_str() == form.selected.as_deref())
            .or_else(|| {
                entries
                    .iter()
                    .find(|entry| entry["id"] == state["active"]["id"])
            })
            .or_else(|| entries.first());
        if let Some(selected) = selected {
            let id = selected["id"].as_str().map(str::to_owned);
            let name = selected["name"].as_str().unwrap_or_default();
            let typed_another = window.get_recipe_name() != form.shown_name;
            let keeps_typed_name = form.selected == id && typed_another;
            form.selected = id;
            window.set_selected_recipe(name.into());
            if !keeps_typed_name {
                show_recipe_name(window, &mut form, selected);
            }
            window.set_custom_recipe_selected(selected["builtin"] == false);
            window.set_recipe_description(
                selected["description"].as_str().unwrap_or_default().into(),
            );
        }
    }
    form.revision = revision;
    window.set_custom_recipes_enabled(state["custom_editable"].as_bool().unwrap_or(false));
    window.set_recipes_reload_enabled(state["editable"] == true && state["path"].is_string());
    let active = state["active"]["name"]
        .as_str()
        .unwrap_or("Custom settings");
    let storage = match state["persistence"].as_str() {
        Some("persistent") => "Custom recipes are saved on this computer.",
        Some("blocked") => "Custom recipe storage is blocked.",
        _ => "Custom recipes last for this session.",
    };
    let error = state["error"]
        .as_str()
        .map(|error| format!("\n{error}"))
        .unwrap_or_default();
    window.set_recipe_status(format!("Current recipe: {active}. {storage}{error}").into());
}

fn choose_recipe(
    window: &CompileWindow,
    session: &Session,
    form: &RefCell<RecipeForm>,
    index: i32,
) {
    let state = session.build_recipes();
    if state["revision"].as_u64() != Some(form.borrow().revision) {
        refresh_recipes(window, session, form);
        window
            .set_message("Build recipes changed. Choose a recipe from the refreshed list.".into());
        return;
    }
    let mut form = form.borrow_mut();
    let Some(id) = usize::try_from(index)
        .ok()
        .and_then(|index| form.rows.get(index))
    else {
        return;
    };
    let Some(entry) = state["recipes"].as_array().and_then(|entries| {
        entries
            .iter()
            .find(|entry| entry["id"].as_str() == Some(id))
    }) else {
        return;
    };
    form.selected = entry["id"].as_str().map(str::to_owned);
    form.revision = state["revision"].as_u64().unwrap_or_default();
    let name = entry["name"].as_str().unwrap_or_default();
    window.set_selected_recipe(name.into());
    show_recipe_name(window, &mut form, entry);
    window.set_custom_recipe_selected(entry["builtin"] == false);
    window.set_recipe_description(entry["description"].as_str().unwrap_or_default().into());
    window.set_message("Choose Apply recipe to use its settings, or save the current settings as a new named recipe.".into());
}

fn recipe_action(
    window: &CompileWindow,
    session: &mut Session,
    form: &RefCell<RecipeForm>,
    action: RecipeAction,
) {
    let (revision, selected) = {
        let form = form.borrow();
        (Some(form.revision), form.selected.clone())
    };
    let id = selected.as_deref().unwrap_or_default();
    let name = window.get_recipe_name();
    let result = match action {
        RecipeAction::Apply => session.apply_build_recipe(Actor::User, id, revision),
        RecipeAction::Save => session.save_build_recipe(Actor::User, &name, None, revision),
        RecipeAction::Replace => session.save_build_recipe(Actor::User, &name, Some(id), revision),
        RecipeAction::Rename => session.rename_build_recipe(Actor::User, id, &name, revision),
        RecipeAction::Delete => session.delete_build_recipe(Actor::User, id, revision),
        RecipeAction::Reload => session.reload_build_recipes(Actor::User, revision),
    };
    match result {
        Ok(state) => {
            if matches!(action, RecipeAction::Apply) {
                window.set_lighting_work_limit_editing(false);
            }
            let mut form = form.borrow_mut();
            form.revision = 0;
            if matches!(
                action,
                RecipeAction::Apply | RecipeAction::Save | RecipeAction::Replace
            ) {
                form.selected = state["active"]["id"].as_str().map(str::to_owned);
            }
            window.set_message(
                match action {
                    RecipeAction::Apply => {
                        "Recipe applied. Compile or Run Map will use these settings."
                    }
                    RecipeAction::Save | RecipeAction::Replace => {
                        "Recipe saved from the current settings."
                    }
                    RecipeAction::Rename => {
                        "Recipe renamed. Existing jobs retain their original name."
                    }
                    RecipeAction::Delete => "Recipe deleted. Current settings are unchanged.",
                    RecipeAction::Reload => {
                        "Recipes reloaded. Current build settings are unchanged."
                    }
                }
                .into(),
            );
        }
        Err(error) => window.set_message(error.into()),
    }
    refresh_recipes(window, session, form);
}

impl Controller {
    pub(crate) fn hide_windows(&self, errors: &mut Vec<String>) {
        self.baked_lightmaps.hide_window(errors);
        self.baked_prop_vertices.hide_window(errors);
        self.baked_surfaces.hide_window(errors);
        self.compiled_lights.hide_window(errors);
        self.compiled_details.hide_window(errors);
        self.compiled_visibility.hide_window(errors);
        crate::ui::hide_window("Compile", self.window.window(), errors);
    }

    pub fn new_with_access(
        shared: &SharedSession,
        access: DocumentAccess,
    ) -> Result<Self, slint::PlatformError> {
        let window = CompileWindow::new()?;
        let token = Rc::new(Cell::new(None));
        let recipes = Rc::new(RefCell::new(RecipeForm::default()));
        let capture = capture::bind(&window, &access, &recipes);
        diagnostics::bind(&window, &access);
        sky_packing::bind(&window, &access, &recipes);
        window.on_change_radar_overview({
            let (window, target, recipes) = (window.as_weak(), access.downgrade(), recipes.clone());
            move |value| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let result = session.update_build_settings(
                        Actor::User,
                        BuildSettingsUpdate {
                            radar_overview: Some(value.as_str()),
                            ..Default::default()
                        },
                    );
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => "Radar overview setting applied.".into(),
                        Err(error) => error.into(),
                    });
                });
            }
        });
        prop_vertex_lighting::bind(&window, &access, &recipes);
        brush_texture_shadows::bind(&window, &access, &recipes);
        water_packing::bind(&window, &access, &recipes);
        static_prop_packing::bind(&window, &access, &recipes);
        let baked_lightmaps = baked_lightmaps::bind(&window, &access)?;
        let baked_prop_vertices = baked_prop_vertices::bind(&window, &access)?;
        let baked_surfaces = baked_surfaces::bind(&window, &access)?;
        let compiled_visibility = compiled_visibility::bind(&window, &access)?;
        let compiled_lights = compiled_lights::bind(&window, &access, {
            let visibility = compiled_visibility.clone();
            move |session, token, channel, ordinal| {
                visibility.open_world_light(session, token, channel, ordinal)
            }
        })?;
        let compiled_details = compiled_details::bind(&window, &access)?;
        window.on_choose_recipe({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |index| {
                admitted(&window, &target, |window, shared| {
                    choose_recipe(&window, &lock(shared), &recipes, index)
                });
            }
        });
        window.on_apply_recipe({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    recipe_action(&window, &mut lock(shared), &recipes, RecipeAction::Apply)
                });
            }
        });
        window.on_save_recipe({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    recipe_action(&window, &mut lock(shared), &recipes, RecipeAction::Save)
                });
            }
        });
        window.on_replace_recipe({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    recipe_action(&window, &mut lock(shared), &recipes, RecipeAction::Replace)
                });
            }
        });
        window.on_rename_recipe({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    recipe_action(&window, &mut lock(shared), &recipes, RecipeAction::Rename)
                });
            }
        });
        window.on_delete_recipe({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    recipe_action(&window, &mut lock(shared), &recipes, RecipeAction::Delete)
                });
            }
        });
        window.on_cancel_recipe_edit({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    let session = lock(shared);
                    *recipes.borrow_mut() = RecipeForm::default();
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(
                        "Recipe edit cancelled. Current build settings are unchanged.".into(),
                    );
                });
            }
        });
        window.on_reload_recipes({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move || {
                admitted(&window, &target, |window, shared| {
                    recipe_action(&window, &mut lock(shared), &recipes, RecipeAction::Reload);
                });
            }
        });
        let settings = lock(shared).compile_settings();
        let postprocess_labels = settings["postprocess_order_choices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|choice| slint::SharedString::from(choice["label"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>();
        window.set_postprocess_orders(Rc::new(slint::VecModel::from(postprocess_labels)).into());
        let labels = settings["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|choice| slint::SharedString::from(choice["label"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>();
        window.set_lighting_modes(Rc::new(slint::VecModel::from(labels)).into());
        let terrain_normal_labels = settings["terrain_lighting_normals_choices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|choice| slint::SharedString::from(choice["label"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>();
        window
            .set_terrain_normal_modes(Rc::new(slint::VecModel::from(terrain_normal_labels)).into());
        let physics_labels = settings["physics_choices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|choice| slint::SharedString::from(choice["label"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>();
        window.set_physics_modes(Rc::new(slint::VecModel::from(physics_labels)).into());
        let sky_labels = settings["sky_choices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|choice| slint::SharedString::from(choice["label"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>();
        window.set_sky_qualities(Rc::new(slint::VecModel::from(sky_labels)).into());
        let visibility_labels = settings["visibility_choices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|choice| slint::SharedString::from(choice["label"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>();
        window.set_visibility_modes(Rc::new(slint::VecModel::from(visibility_labels)).into());
        let bounce_labels = settings["bounce_choices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|choice| slint::SharedString::from(choice["label"].as_str().unwrap_or_default()))
            .collect::<Vec<_>>();
        window.set_bounce_modes(Rc::new(slint::VecModel::from(bounce_labels)).into());
        window.on_change_postprocess_order({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |choice| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let settings = session.compile_settings();
                    let result = usize::try_from(choice)
                        .ok()
                        .and_then(|index| settings["postprocess_order_choices"].get(index))
                        .and_then(|choice| choice["name"].as_str())
                        .ok_or_else(|| "Choose a supported postprocess order".to_string())
                        .and_then(|order| {
                            session.update_build_settings(
                                Actor::User,
                                crate::session::compilation::BuildSettingsUpdate {
                                    postprocess_order: Some(order),
                                    ..Default::default()
                                },
                            )
                        });
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => "Postprocess order updated for the next build.".into(),
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_terrain_lighting_normals({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |choice| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let settings = session.compile_settings();
                    let result = usize::try_from(choice)
                        .ok()
                        .and_then(|index| settings["terrain_lighting_normals_choices"].get(index))
                        .and_then(|choice| choice["name"].as_str())
                        .ok_or_else(|| {
                            "Choose a supported terrain lighting normals mode".to_string()
                        })
                        .and_then(|mode| {
                            session.update_build_settings(
                                Actor::User,
                                crate::session::compilation::BuildSettingsUpdate {
                                    terrain_lighting_normals: Some(mode),
                                    ..Default::default()
                                },
                            )
                        });
                    refresh_recipes(&window, &session, &recipes);
                    match result {
                        Ok(_) => {
                            window.set_terrain_normals_error("".into());
                            window.set_message(
                                "Terrain lighting normals updated for the next build.".into(),
                            );
                        }
                        Err(error) => {
                            window.set_terrain_normals_error(error.clone().into());
                            window.set_message(error.into());
                        }
                    }
                });
            }
        });
        window.on_change_smoothing_angle({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |angle| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let result = u8::try_from(angle)
                        .map_err(|_| "Choose an angle from 0 to 90 degrees".to_string())
                        .and_then(|angle| {
                            session.update_build_settings(
                                Actor::User,
                                crate::session::compilation::BuildSettingsUpdate {
                                    smoothing_angle: Some(angle),
                                    ..Default::default()
                                },
                            )
                        });
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => {
                            "Brush smoothing angle updated. The next build will use this angle."
                                .into()
                        }
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_lighting_work_limit({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |millions| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    if window.get_lighting_work_limit_editing() {
                        let limit = session.compile_options().lighting_work_limit;
                        let stored = lighting_work::millions(limit);
                        if window.get_work_limit_before_editing() != stored {
                            let message = changed_while_typing("The limit", &stored);
                            window.set_work_limit_before_editing(stored.into());
                            window.set_message(message.into());
                            return;
                        }
                    }
                    let result = lighting_work::parse_millions(&millions).and_then(|limit| {
                        session.update_build_settings(
                            Actor::User,
                            crate::session::compilation::BuildSettingsUpdate {
                                lighting_work_limit: Some(limit),
                                ..Default::default()
                            },
                        )
                    });
                    window.set_lighting_work_limit_editing(false);
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => "Lighting work limit updated for the next build.".into(),
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_bounces({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |choice| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let settings = session.compile_settings();
                    let result = settings["bounce_choices"][choice as usize]["bounces"]
                        .as_u64()
                        .and_then(|count| u8::try_from(count).ok())
                        .ok_or_else(|| "Choose a supported indirect lighting mode".to_string())
                        .and_then(|count| {
                            session.update_compile_options(
                                Actor::User,
                                None,
                                None,
                                None,
                                None,
                                Some(count),
                            )
                        });
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => {
                            "Indirect light updated. The next build will use this setting.".into()
                        }
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_styled_model_bounces({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |enabled| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let result = session.update_build_settings(
                        Actor::User,
                        BuildSettingsUpdate {
                            styled_model_bounces: Some(enabled),
                            ..Default::default()
                        },
                    );
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) if enabled => "The game will approximate switchable light reflected onto models. The editor preview stays static.".into(),
                        Ok(_) => "Models will no longer receive bounced light from switchable lights.".into(),
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_visibility({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |choice| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let settings = session.compile_settings();
                    let result = settings["visibility_choices"][choice as usize]["name"]
                        .as_str()
                        .ok_or_else(|| "Choose a supported visibility quality".to_string())
                        .and_then(|mode| {
                            session.update_compile_options(
                                Actor::User,
                                None,
                                None,
                                None,
                                Some(mode),
                                None,
                            )
                        });
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => {
                            "Visibility quality updated. The next build will use this quality."
                                .into()
                        }
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_refine_ambient_probes({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |enabled| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let result = session.update_build_settings(
                        Actor::User,
                        crate::session::compilation::BuildSettingsUpdate {
                            refine_ambient_probes: Some(enabled),
                            ..Default::default()
                        },
                    );
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => "Ambient probe refinement updated for the next build.".into(),
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_sky_quality({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |choice| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let settings = session.compile_settings();
                    let result = settings["sky_choices"][choice as usize]["name"]
                        .as_str()
                        .ok_or_else(|| "Choose a supported sky quality".to_string())
                        .and_then(|quality| {
                            session.update_compile_settings_quality(
                                Actor::User,
                                None,
                                None,
                                Some(quality),
                            )
                        });
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => {
                            "Sky quality updated. The next build will use this quality.".into()
                        }
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_physics({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |choice| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let settings = session.compile_settings();
                    let result = settings["physics_choices"][choice as usize]["name"]
                        .as_str()
                        .ok_or_else(|| "Choose a supported physics mode".to_string())
                        .and_then(|mode| {
                            session.update_compile_settings(Actor::User, None, Some(mode))
                        });
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => "Physics mode updated. The next build will use this mode.".into(),
                        Err(error) => error.into(),
                    });
                });
            }
        });
        window.on_change_lighting({
            let (target, window, recipes) = (access.downgrade(), window.as_weak(), recipes.clone());
            move |choice| {
                admitted(&window, &target, |window, shared| {
                    let mut session = lock(shared);
                    let settings = session.compile_settings();
                    let result = settings["choices"][choice as usize]["name"]
                        .as_str()
                        .ok_or_else(|| "Choose a supported lighting mode".to_string())
                        .and_then(|mode| session.set_compile_settings(Actor::User, mode));
                    refresh_recipes(&window, &session, &recipes);
                    window.set_message(match result {
                        Ok(_) => {
                            window.set_terrain_normals_error("".into());
                            "Build lighting updated. The next build will use this mode.".into()
                        }
                        Err(error) => {
                            if settings["terrain_lighting_normals"] == "native_client" {
                                window.set_terrain_normals_error(error.clone().into());
                            }
                            error.into()
                        }
                    });
                });
            }
        });
        window.on_play_build({
            let (target, window) = (access.downgrade(), window.as_weak());
            move || {
                admitted(&window, &target, |window, shared| {
                let result = crate::runtime::start_launch(shared, Actor::User);
                window.set_message(match result {
                    Ok(()) => "Launching the last successful build with -insecure. Open Game Log for engine output.".into(),
                    Err(error) => error.into(),
                });
                });
            }
        });
        window.on_cancel_build({
            let (continuation, window, token) = (access.downgrade(), window.as_weak(), token.clone());
            move || {
                let Some(window) = window.upgrade() else { return };
                if let Some(token) = token.get() {
                    let result = continuation.upgrade().and_then(|access| access.cancel_compile(Actor::User, token));
                    window.set_message(match result {
                        Ok(_) => {
                            "Cancellation requested. Queued jobs retire immediately; running jobs stop after cleanup.".into()
                        }
                        Err(error) => error.into(),
                    });
                }
            }
        });
        window.on_close_dialog({
            let (window, capture) = (window.as_weak(), capture.clone());
            move || {
                let Some(window) = window.upgrade() else {
                    return;
                };
                capture.discard(&window);
                let _ = window.hide();
            }
        });
        window.window().on_close_requested({
            let (window, capture) = (window.as_weak(), capture.clone());
            move || {
                if let Some(window) = window.upgrade() {
                    capture.discard(&window);
                }
                slint::CloseRequestResponse::HideWindow
            }
        });
        Ok(Self {
            window,
            token,
            recipes,
            capture,
            baked_lightmaps,
            baked_prop_vertices,
            baked_surfaces,
            compiled_lights,
            compiled_details,
            compiled_visibility,
        })
    }

    pub(crate) fn set_aspect(&self, aspect: f32) {
        self.window.set_aspect(aspect);
        self.baked_lightmaps.set_aspect(aspect);
        self.compiled_lights.set_aspect(aspect);
        self.compiled_visibility.set_aspect(aspect);
        self.baked_prop_vertices.set_aspect(aspect);
        self.baked_surfaces.set_aspect(aspect);
    }

    pub(crate) fn refresh_visible(&self, session: &Session) {
        if self.window.window().is_visible()
            || self.baked_lightmaps.is_visible()
            || self.baked_prop_vertices.is_visible()
        {
            self.refresh(session);
        } else {
            self.compiled_lights.refresh(session);
            self.compiled_details.refresh(session);
            self.baked_surfaces.refresh(session);
            self.compiled_visibility.refresh(session);
        }
    }

    pub fn refresh(&self, session: &Session) {
        refresh_recipes(&self.window, session, &self.recipes);
        self.capture.refresh(&self.window, session);
        self.baked_lightmaps.refresh(session);
        self.baked_prop_vertices.refresh(session);
        self.baked_surfaces.refresh(session);
        self.compiled_lights.refresh(session);
        self.compiled_details.refresh(session);
        self.compiled_visibility.refresh(session);
        self.token.set(session.compile_token());
        self.window.set_cancellable(session.compile_cancellable());
        self.window
            .set_build_ready(!session.compiling() && !session.launching());
        let status = session.compile_status();
        let launch = &status["launch"];
        self.window
            .set_launch_ready(launch["ready"].as_bool().unwrap_or(false));
        self.window.set_launch_details(
            match launch["bsp"].as_str() {
                Some(path) => format!("Ready to play without rebuilding: {path}"),
                None if status["job"].is_null() => String::new(),
                None => format!(
                    "Play unavailable: {}",
                    launch["reason"].as_str().unwrap_or_default()
                ),
            }
            .into(),
        );
        let job = &status["job"];
        diagnostics::refresh(&self.window, job);
        if job.is_null() {
            self.window
                .set_summary("No build has run in this session".into());
            self.window.set_has_build(false);
            self.window
                .set_details("Choose Compile under Settings, or Run map in the toolbar.".into());
            return;
        }
        self.window.set_has_build(true);
        self.window
            .set_summary(if session.compile_failed() && session.compile_leaked() {
                "The build failed: the map leaks to the outside.".into()
            } else if session.compile_failed() {
                "The build failed.".into()
            } else {
                session.compile_label().into()
            });
        let queue_details = match job["queue"]["position"].as_u64() {
            Some(position) => format!(
                "\nQueue position: {position} · {} / {} jobs admitted",
                job["queue"]["admitted"].as_u64().unwrap_or_default(),
                job["queue"]["limit"].as_u64().unwrap_or_default()
            ),
            None if job["queue"].is_object() => format!(
                "\nQueue wait: {:.2}s",
                job["queue"]["waiting_ms"].as_u64().unwrap_or_default() as f64 / 1000.0
            ),
            None => String::new(),
        };
        let result = &job["result"];
        let ldr_prefix = if result["stats"]["hdr"].is_object() {
            "LDR "
        } else {
            ""
        };
        let hdr = hdr_lighting_details(&result["stats"]);
        let packed_sky = if job["status"] == "completed" && result["published"] == true {
            sky_packing::details(&result["stats"])
        } else {
            String::new()
        };
        let prop_vertex_lighting = prop_vertex_lighting::details(job);
        let material_emission = material_emission_details(&result["stats"]);
        let packed_water = water_packing::details(job);
        let packed_static_props = static_prop_packing::details(job);
        let samples = result["stats"]["cubemap_samples"]
            .as_u64()
            .map(|count| format!("\nCubemap samples: {count}"))
            .unwrap_or_default();
        let instances = result["stats"]["instances"]
            .as_object()
            .map(|_| {
                let stats = &result["stats"]["instances"];
                let mut summary = format!(
                    "\nInstances: {} · Files: {} · World brushes: {} · Detail brushes: {} · Nesting depth: {}",
                    stats["instances"].as_u64().unwrap_or_default(),
                    stats["files"].as_u64().unwrap_or_default(),
                    stats["world_brushes"].as_u64().unwrap_or_default(),
                    stats["detail_brushes"].as_u64().unwrap_or_default(),
                    stats["max_expansion_depth"]
                        .as_u64()
                        .map(|depth| depth.to_string())
                        .unwrap_or_else(|| "unavailable".into())
                );
                if let Some(patches) = stats["terrain_patches"].as_u64().filter(|&count| count > 0) {
                    summary.push_str(&format!(
                        "\nInstance terrain patches: {patches} · Authored grid vertices: {}",
                        stats["terrain_vertices"].as_u64().unwrap_or_default()
                    ));
                }
                let points = stats["point_lights"].as_u64().unwrap_or_default();
                let spots = stats["spot_lights"].as_u64().unwrap_or_default();
                let suns = stats["environment_lights"].as_u64().unwrap_or_default();
                if points > 0 || spots > 0 {
                    summary.push_str(&format!(
                        "\nExpanded static lights: {points} point · {spots} spot · before parent region filtering"
                    ));
                }
                if suns > 0 {
                    summary.push_str(&format!(
                        "\nSun and sky lights: {suns} · expanded before parent region filtering"
                    ));
                }
                if points > 0 || spots > 0 || suns > 0 {
                    summary.push('\n');
                    summary.push_str(
                        editor_core::session::instance_contents::ENVIRONMENT_LIGHT_PREVIEW_REASON,
                    );
                }
                if let Some(models) = stats["brush_models"].as_u64().filter(|&count| count > 0) {
                    summary.push_str(&format!(
                        "\nExpanded brush models: {models} · before parent region filtering\n{}",
                        editor_core::session::instance_contents::BRUSH_MODEL_PREVIEW_REASON
                    ));
                }
                if let Some(origins) = stats["consumed_origin_brushes"].as_u64().filter(|&count| count > 0) {
                    summary.push_str(&format!(
                        "\nConsumed child origin brushes: {origins} · expanded before parent region filtering"
                    ));
                }
                append_instance_helpers(&mut summary, stats);
                for dependency in stats["dependencies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(32)
                {
                    summary.push_str(&format!(
                        "\nInstance file: {} · {} bytes · SHA256 {}",
                        dependency["path"].as_str().unwrap_or_default(),
                        dependency["bytes"].as_u64().unwrap_or_default(),
                        dependency["sha256"].as_str().unwrap_or_default()
                    ));
                }
                summary
            })
            .unwrap_or_default();
        let reflections = if job["settings"]["generate_reflections"] == true {
            let bounces = job["settings"]["reflection_bounces"]
                .as_u64()
                .map(|n| crate::count::count(n as usize, "bounce", "bounces"))
                .unwrap_or_else(|| "Bounce count unavailable".into());
            format!(
                "\n{} reflection capture · {bounces} · Sample visits {} / {}",
                if job["settings"]["lighting"] == "direct_ldr_hdr" {
                    "LDR + HDR"
                } else {
                    "LDR"
                },
                job["reflections"]["samples_complete"]
                    .as_u64()
                    .unwrap_or_default(),
                job["reflections"]["samples_total"]
                    .as_u64()
                    .unwrap_or_default()
            )
        } else {
            String::new()
        };
        let props = result["stats"]["static_props"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let models = result["stats"]["static_prop_models"]
                    .as_u64()
                    .unwrap_or_default();
                let leaves = result["stats"]["static_prop_leaf_refs"]
                    .as_u64()
                    .unwrap_or_default();
                format!(
                    "\nStatic props: {count} · Model assets: {models} · Leaf references: {leaves}\nProp mesh shadows: {} props · {} triangles · {} disabled · {} alpha-texture triangles · {} alpha textures",
                    result["stats"]["prop_shadow_props"].as_u64().unwrap_or_default(),
                    result["stats"]["prop_shadow_triangles"].as_u64().unwrap_or_default(),
                    result["stats"]["prop_shadow_disabled"].as_u64().unwrap_or_default(),
                    result["stats"]["prop_shadow_alpha_triangles"].as_u64().unwrap_or_default(),
                    result["stats"]["prop_shadow_alpha_textures"].as_u64().unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let details = result["stats"]["detail_props"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let models = result["stats"]["detail_prop_models"]
                    .as_u64()
                    .unwrap_or_default();
                let sprites = result["stats"]["detail_prop_sprites"]
                    .as_u64()
                    .unwrap_or_default();
                let lighting = match result["stats"]["lighting_mode"].as_str() {
                    Some("direct_ldr") => "Baked LDR lighting",
                    Some("direct_ldr_hdr") => "Baked HDR shared lighting",
                    _ => "Unbaked white lighting",
                };
                format!("\nDetail props: {count} · Model assets: {models} · Sprite entries: {sprites} · {lighting} · No collision")
            })
            .unwrap_or_default();
        let visibility = visibility_details(&result["stats"]);
        let bumps = result["stats"]["bump_faces"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                format!(
                    "\n{ldr_prefix}Normal-map lighting: {count} faces · {} directional maps",
                    result["stats"]["bump_lightmaps"]
                        .as_u64()
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let model_maps = result["stats"]["lit_brush_models"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                format!(
                    "\n{ldr_prefix}Brush entity lightmaps: {count} models · {} faces",
                    result["stats"]["model_lighting_faces"]
                        .as_u64()
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let brush_global_shadows = if job["status"] == "completed" && result["published"] == true {
            match result["stats"]["brush_shadow_models"].as_u64() {
                Some(count) if count > 0 => {
                    format!("\nBrush global shadows: {count} baked models")
                }
                _ if result["stats"]["lighting_mode"] == "fullbright" => result["diagnostics"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|row| row["level"] == "info")
                    .filter_map(|row| row["message"].as_str())
                    .find(|message| {
                        message.starts_with("Brush global shadows:")
                            && message.ends_with("not baked in Fullbright")
                    })
                    .map(|message| format!("\n{message}"))
                    .unwrap_or_default(),
                _ => String::new(),
            }
        } else {
            String::new()
        };
        let styles = result["stats"]["light_styles"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                format!(
                    "\n{ldr_prefix}Light styles: {count} · {} styled faces · {} lightmaps · {} switched groups",
                    result["stats"]["styled_faces"].as_u64().unwrap_or_default(),
                    result["stats"]["light_style_maps"]
                        .as_u64()
                        .unwrap_or_default(),
                    result["stats"]["switchable_light_groups"]
                        .as_u64()
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let smoothing = result["stats"]["smoothed_faces"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                format!(
                    "\nBrush smoothing: {count} faces · {} corners",
                    result["stats"]["smoothed_corners"]
                        .as_u64()
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let model_bounce = result["stats"]["model_bounce_faces"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                format!(
                    "\n{ldr_prefix}Brush entity bounce: {count} faces · {} samples lit",
                    result["stats"]["model_bounce_samples"]
                        .as_u64()
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let bounce = result["stats"]["bounces"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                format!(
                    "\n{ldr_prefix}Indirect light: {} · {} rays · {} samples lit{model_bounce}",
                    compiler::bounce_label(count as u8),
                    result["stats"]["bounce_rays"].as_u64().unwrap_or_default(),
                    result["stats"]["bounce_samples"]
                        .as_u64()
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let hints = result["stats"]["hint_surfaces"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let splits = result["stats"]["hint_splits"].as_u64().unwrap_or_default();
                format!(
                    "\nHint surfaces: {count} · Added splits: {splits} · Initial priority: {}",
                    result["stats"]["hint_priority_splits"]
                        .as_u64()
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let terrain = result["stats"]["displacements"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let vertices = result["stats"]["displacement_vertices"]
                    .as_u64()
                    .unwrap_or_default();
                let triangles = result["stats"]["displacement_triangles"]
                    .as_u64()
                    .unwrap_or_default();
                let neighbors = result["stats"]["displacement_neighbor_pairs"].as_u64().unwrap_or_default();
                let corners=result["stats"]["displacement_corner_neighbor_pairs"].as_u64().unwrap_or_default();
                let mixed=result["stats"]["displacement_mixed_power_pairs"].as_u64().unwrap_or_default();
                let halves=result["stats"]["displacement_half_edge_pairs"].as_u64().unwrap_or_default();
                let disabled=result["stats"]["displacement_lod_disabled_vertices"].as_u64().unwrap_or_default();
                let snapped=result["stats"]["displacement_lod_snapped_vertices"].as_u64().unwrap_or_default();
                let smoothing=result["stats"]["displacement_smoothing_overrides"].as_u64().unwrap_or_default();
                format!(
                    "\nTerrain surfaces: {count} · Vertices: {vertices} · Triangles: {triangles} · Neighbor pairs: {neighbors} · Corner pairs: {corners}\nMixed-power pairs: {mixed} · Half-edge pairs: {halves} · LOD disabled vertices: {disabled} · Snapped vertices: {snapped}\nBorder smoothing: {smoothing} authored surfaces"
                )
            })
            .unwrap_or_default();
        let areas = result["stats"]["areaportals"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let areas = result["stats"]["areas"].as_u64().unwrap_or_default();
                let windows = result["stats"]["areaportal_windows"].as_u64().unwrap_or_default();
                let vertices = result["stats"]["areaportal_vertices"]
                    .as_u64()
                    .unwrap_or_default();
                format!(
                    "\nVisibility areas: {areas} · Areaportals: {count} · Window portals: {windows} · Clip vertices: {vertices}"
                )
            })
            .unwrap_or_default();
        let occluders = result["stats"]["occluders"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let polygons = result["stats"]["occluder_polygons"]
                    .as_u64()
                    .unwrap_or_default();
                let vertices = result["stats"]["occluder_vertex_refs"]
                    .as_u64()
                    .unwrap_or_default();
                format!(
                    "\nOccluders: {count} · Polygons: {polygons} · Vertex references: {vertices}"
                )
            })
            .unwrap_or_default();
        let overlays = result["stats"]["overlays"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let faces = result["stats"]["overlay_face_refs"]
                    .as_u64()
                    .unwrap_or_default();
                format!("\nOverlays: {count} · Surface references: {faces}")
            })
            .unwrap_or_default();
        let water = result["stats"]["water_regions"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let leaves = result["stats"]["water_leaves"].as_u64().unwrap_or_default();
                let region_label = if count == 1 { "region" } else { "regions" };
                let leaf_label = if leaves == 1 { "leaf" } else { "leaves" };
                format!("\nWater: {count} {region_label} · {leaves} submerged {leaf_label}")
            })
            .unwrap_or_default();
        let sky = result["stats"]["sky_clusters"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let label = if count == 1 { "cluster" } else { "clusters" };
                format!("\nSky visible from: {count} {label}")
            })
            .unwrap_or_default();
        let lighting = result["stats"]["lighting_faces"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let samples = result["stats"]["lightmap_samples"]
                    .as_u64()
                    .unwrap_or_default();
                let lights = result["stats"]["world_lights"].as_u64().unwrap_or_default();
                let light_label = if lights == 1 {
                    "light source"
                } else {
                    "light sources"
                };
                format!(
                    "\n{ldr_prefix}Baked lighting: {count} faces · {samples} samples · {lights} {light_label} · {} bytes\n{ldr_prefix}Light culling: {} evaluated · {} hidden · {} beyond range\n{ldr_prefix}Model ambient: {} probes · {} bytes",
                    result["stats"]["lighting_bytes"].as_u64().unwrap_or_default(),
                    result["stats"]["light_evaluations"].as_u64().unwrap_or_default(),
                    result["stats"]["light_pvs_skipped"].as_u64().unwrap_or_default(),
                    result["stats"]["light_range_skipped"].as_u64().unwrap_or_default(),
                    result["stats"]["ambient_samples"].as_u64().unwrap_or_default(),
                    result["stats"]["ambient_bytes"].as_u64().unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        let physics = result["stats"]["physics_solids"]
            .as_u64()
            .filter(|&count| count > 0)
            .map(|count| {
                let convexes = result["stats"]["physics_convexes"]
                    .as_u64()
                    .unwrap_or_default();
                let label = if count == 1 { "body" } else { "bodies" };
                let fluids = result["stats"]["physics_fluids"]
                    .as_u64()
                    .unwrap_or_default();
                let mesh = result["stats"]["physics_mesh_triangles"]
                    .as_u64()
                    .filter(|&count| count > 0)
                    .map(|count| format!(" · Terrain triangles: {count}"))
                    .unwrap_or_default();
                let fluid_label = if fluids == 1 {
                    "fluid region"
                } else {
                    "fluid regions"
                };
                format!(
                    "\nPhysics: {count} {label} · {convexes} hulls · {fluids} {fluid_label}{mesh} · Surface properties: {}",
                    result["stats"]["physics_surface_properties"].as_u64().unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let region = &job["compile_region"];
        let lighting_progress = lighting_progress::details(&result["stats"]);
        let terrain_normal_inputs = terrain_normal_input_details(&result["stats"]);
        let corners =
            |bounds: &serde_json::Value| format!("{} → {}", bounds["mins"], bounds["maxs"]);
        let region_label = if let Some(error) = region["error"].as_str() {
            format!("Invalid region: {error}")
        } else if let Some(boxes) = region["boxes"].as_array() {
            format!(
                "sealed regions {}",
                boxes.iter().map(corners).collect::<Vec<_>>().join(" · ")
            )
        } else if region["enabled"] == true {
            format!("sealed region {}", corners(region))
        } else {
            "full map".to_owned()
        };
        let postprocess_plan = job["postprocess_plan"]["summary"]
            .as_str()
            .map(|summary| format!("\nPostprocess plan at build start: {summary}"))
            .unwrap_or_default();
        self.window.set_details(
            format!(
                "Output: {}\nRecipe at build start: {}{postprocess_plan}\nCompile scope at build start: {region_label}\nBuild settings: {} · {}\nTerrain lighting normals at build start: {}\nVisibility: {} · Sampling: {}\nIndirect light: {} · Brush smoothing angle: {}°\nStage: {} · {:.2}s elapsed{queue_details}{instances}{packed_sky}{packed_water}{packed_static_props}{samples}{reflections}{props}{prop_vertex_lighting}{material_emission}{details}{visibility}{hints}{bounce}{areas}{occluders}{terrain}{overlays}{water}{sky}{lighting}{bumps}{model_maps}{brush_global_shadows}{styles}{hdr}{lighting_progress}{smoothing}{physics}{terrain_normal_inputs}\n{}",
                job["path"].as_str().unwrap_or_default(),
                job["recipe"]["name"].as_str().unwrap_or("Custom settings"),
                compiler::LightingMode::parse(job["settings"]["lighting"].as_str().unwrap_or_default()).unwrap_or_default().label(),
                compiler::PhysicsMode::parse(job["settings"]["physics"].as_str().unwrap_or_default()).unwrap_or_default().label(),
                compiler::TerrainLightingNormals::parse(job["settings"]["terrain_lighting_normals"].as_str().unwrap_or_default()).map(|mode|mode.label()).unwrap_or("unavailable"),
                compiler::VisibilityMode::parse(job["settings"]["visibility"].as_str().unwrap_or_default()).unwrap_or_default().label(),
                compiler::SkyQuality::parse(job["settings"]["sky_quality"].as_str().unwrap_or_default()).unwrap_or_default().label(),
                compiler::bounce_label(job["settings"]["bounces"].as_u64().unwrap_or_default() as u8),
                job["settings"]["smoothing_angle"].as_u64().unwrap_or_default(),
                job["stage_label"].as_str().unwrap_or_default(),
                job["elapsed_ms"].as_u64().unwrap_or_default() as f64 / 1000.0,
                if job["stale"].as_bool().unwrap_or(false) {
                    if job["instance_dependencies"].is_object() {"The map, build settings or instance dependencies changed. Compile again before playing."} else {"The map or build settings changed. Compile again before playing."}
                } else {
                    "This build uses the current map snapshot. Unsaved VMF edits are included."
                }
            )
            .into(),
        );
    }

    pub fn bind_compile(&self, compile: impl Fn() + 'static) {
        self.window.on_compile(compile);
    }

    pub fn inspect(&self, view: &str) {
        match view {
            "lightmaps" => self.window.invoke_inspect_baked_lightmaps(),
            "surfaces" => self.window.invoke_inspect_baked_surfaces(),
            "prop-vertices" => self.window.invoke_inspect_baked_prop_vertices(),
            "lights" => self.window.invoke_inspect_compiled_lights(),
            "visibility" => self.window.invoke_inspect_visibility(),
            _ => self.window.invoke_inspect_compiled_details(),
        }
    }

    pub fn show(&self, session: &Session, results: bool) -> Result<(), slint::PlatformError> {
        self.window.set_show_results(results);
        self.window.set_lighting_work_limit_editing(false);
        self.window.set_terrain_normals_error("".into());
        self.window.set_message("".into());
        self.refresh(session);
        self.window.show_in_front()
    }

    pub fn is_visible(&self) -> bool {
        self.window.window().is_visible()
            || self.baked_lightmaps.is_visible()
            || self.baked_prop_vertices.is_visible()
            || self.compiled_lights.is_visible()
            || self.baked_surfaces.is_visible()
            || self.compiled_details.is_visible()
            || self.compiled_visibility.is_visible()
    }
}
