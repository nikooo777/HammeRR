use super::*;
use crate::present::Present;
use editor_core::materials::MAX_MATERIAL_PAGE;
use editor_core::runtime::{DocumentAccess, DocumentContinuation};
use slint::Model;
use std::time::Duration;

pub(crate) fn preview_image(preview: &session::MaterialPreview) -> slint::Image {
    preview
        .image
        .as_ref()
        .map_or_else(slint::Image::default, |image| {
            pixels_image(&image.pixels, image.width, image.height)
        })
}

pub(crate) fn pixels_image(pixels: &[u8], width: u32, height: u32) -> slint::Image {
    slint::Image::from_rgba8(
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(pixels, width, height),
    )
}

pub(super) fn refresh_material_preview(app: &AppWindow, session: &mut Session) {
    match session.material_preview(&app.get_material()) {
        Ok(preview) => {
            app.set_has_material_preview(preview.image.is_some());
            app.set_material_preview(preview_image(&preview));
        }
        Err(_) => {
            app.set_has_material_preview(false);
            app.set_material_preview(slint::Image::default());
        }
    }
}

pub(crate) fn refresh_material_window(window: &MaterialWindow, session: &mut Session) {
    let favorites = session.material_favorites_snapshot();
    refresh_material_window_with_favorites(window, session, &favorites);
}

fn refresh_material_window_with_favorites(
    window: &MaterialWindow,
    session: &mut Session,
    favorites: &material_favorites::Snapshot,
) {
    if window.get_favorites_revision() != favorites.serial.to_string()
        || window.get_fgd_definitions_state() != definitions_state(session)
    {
        refresh_material_catalog_with_favorites(window, session, favorites);
    } else {
        refresh_favorites_status(window, favorites);
    }
    window.set_asset_generation(session.materials().generation().to_string().into());
    window.set_reload_status(
        session
            .material_reload_report()
            .map_or_else(String::new, |report| {
                std::iter::once(report.summary.clone())
                    .chain(
                        report
                            .failures
                            .iter()
                            .map(|failure| format!("{}: {}", failure.material, failure.error)),
                    )
                    .chain((report.failed > report.failures.len()).then(|| {
                        format!(
                            "Only the first {} unavailable previews are listed.",
                            render::materials::MAX_RELOAD_FAILURES
                        )
                    }))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .into(),
    );
    let channel = if window.get_preview_channel() == 1 {
        session::MaterialPreviewChannel::Alpha
    } else {
        session::MaterialPreviewChannel::Color
    };
    let layer = if window.get_preview_layer() == 1 {
        session::MaterialPreviewLayer::Secondary
    } else {
        session::MaterialPreviewLayer::Primary
    };
    match material_picker_reference(window, &window.get_material())
        .and_then(|material| session.material_preview_layer_channel(&material, layer, channel))
    {
        Ok(preview) => {
            window.set_available(preview.image.is_some());
            window.set_preview(preview_image(&preview));
            let mut detail = format!(
                "{}\n{} × {}{}",
                preview.name,
                preview.width,
                preview.height,
                if preview.missing {
                    " · Missing texture"
                } else if preview.tool {
                    " · Tool material"
                } else {
                    ""
                },
            );
            if let Some([low, high]) = preview.alpha_range
                && low < 255
            {
                detail.push_str(&format!(" · Alpha {low}–{high}"));
            }
            if let Some(source) = &preview.source
                && !source.texture.is_empty()
            {
                detail.push_str(&format!("\n{}", source.texture));
            }
            match session.material_catalog_provenance(&preview.name) {
                Ok(provenance) => match provenance.source {
                    Some(source) => detail.push_str(&format!(
                        "\nFrom {}",
                        short_mount(&source.mount.to_string())
                    )),
                    None => detail.push_str("\nSource unavailable"),
                },
                Err(error) => detail.push_str(&format!("\nSource unavailable: {error}")),
            }
            window.set_detail(detail.into());
        }
        Err(error) => {
            window.set_available(false);
            window.set_preview(slint::Image::default());
            window.set_detail(error.into());
        }
    }
}

fn with_material_window<R>(
    window: &slint::Weak<MaterialWindow>,
    target: &DocumentContinuation,
    body: impl FnOnce(&MaterialWindow, &SharedSession) -> R,
) -> Option<R> {
    let window = window.upgrade()?;
    let result = target
        .upgrade()
        .and_then(|access| access.with_shared(|shared| Ok(body(&window, shared))));
    match result {
        Ok(result) => Some(result),
        Err(error) => {
            window.set_detail(error.into());
            window.set_shader_scan_pending(false);
            window.set_search_pending(false);
            None
        }
    }
}

fn bind_material_preview_with_access(window: &MaterialWindow, access: &DocumentAccess) {
    window.on_preview_layer_changed({
        let window = window.as_weak();
        let target = access.downgrade();
        move || {
            with_material_window(&window, &target, |window, shared| {
                let mut session = lock(shared);
                refresh_material_catalog(window, &mut session);
                refresh_material_window(window, &mut session);
            });
        }
    });
    window.on_preview_material({
        let window = window.as_weak();
        let target = access.downgrade();
        move || {
            with_material_window(&window, &target, |window, shared| {
                refresh_material_window(window, &mut lock(shared));
            });
        }
    });
}

pub(crate) fn bind_material_search_input(window: &MaterialWindow) {
    let window_ref = window.as_weak();
    let timer = slint::Timer::default();
    window.on_queue_search(move || {
        let window_ref = window_ref.clone();
        timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(160),
            move || {
                if let Some(window) = window_ref.upgrade()
                    && window.get_search_pending()
                {
                    window.set_search_pending(false);
                    if window.window().is_visible() {
                        window.invoke_search();
                    }
                }
            },
        );
    });
}

pub(crate) fn load_more_materials(window: &MaterialWindow, session: &mut Session) {
    let favorites = session.material_favorites_snapshot();
    let start = window.get_loaded().max(0) as usize;
    load_material_tiles(window, session, &favorites, start, TILE_PAGE);
}

fn bind_material_search_with_access(
    window: &MaterialWindow,
    access: &DocumentAccess,
    alive: impl Fn() -> bool + 'static,
) {
    let alive: Rc<dyn Fn() -> bool> = Rc::new(alive);
    window.on_continue_shader_scan({
        let window = window.as_weak();
        let target = access.downgrade();
        let alive = alive.clone();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if !alive() || !window.window().is_visible() {
                window.set_shader_scan_pending(false);
                return;
            }
            with_material_window(&window.as_weak(), &target, |window, shared| {
                refresh_material_catalog(window, &mut lock(shared));
            });
        }
    });
    window.on_load_more({
        let window = window.as_weak();
        let target = access.downgrade();
        move || {
            with_material_window(&window, &target, |window, shared| {
                load_more_materials(window, &mut lock(shared));
            });
        }
    });
    window.on_search({
        let window = window.as_weak();
        let target = access.downgrade();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if !alive() {
                window.set_shader_scan_pending(false);
                window.set_search_pending(false);
                return;
            }
            with_material_window(&window.as_weak(), &target, |window, shared| {
                refresh_material_catalog(window, &mut lock(shared));
            });
        }
    });
}

pub(crate) fn common_face_number(
    document: &map_core::Document,
    faces: &[map_core::surface::FaceId],
    value: fn(&source_formats::vmf::Side) -> f64,
) -> SharedString {
    let values: Vec<_> = faces
        .iter()
        .filter_map(|face| map_core::surface::side(document, *face))
        .map(value)
        .collect();
    values
        .first()
        .filter(|first| values.iter().all(|value| value == *first))
        .map(|value| ((value * 1e4).round() / 1e4).to_string())
        .unwrap_or_default()
        .into()
}

pub(super) fn material_browser(app: slint::Weak<AppWindow>, ui: WeakUi) -> impl Fn(&str) {
    let target = ui.upgrade().map(|ui| file_access(&ui).downgrade());
    move |key| {
        let (Some(app), Some(ui), Some(target)) = (app.upgrade(), ui.upgrade(), target.as_ref())
        else {
            return;
        };
        let result = target.upgrade().and_then(|access| {
            access.with_shared(|_| {
                show_material_window(&app, &ui, key);
                Ok(())
            })
        });
        if let Err(error) = result {
            app.set_message(error.into());
        }
    }
}

pub(super) fn show_atlas_window(app: &AppWindow, ui: &SharedUi, material: &str) {
    if ui.borrow().atlas.is_none() {
        let controller = match atlas_ui::Controller::new_with_access(&file_access(ui)) {
            Ok(controller) => controller,
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        };
        controller.window.on_browse({
            let (window, app, owner, access) = (
                controller.window.as_weak(),
                app.as_weak(),
                Rc::downgrade(ui),
                file_access(ui).downgrade(),
            );
            move || {
                let (Some(_window), Some(app), Some(ui)) =
                    (window.upgrade(), app.upgrade(), owner.upgrade())
                else {
                    return;
                };
                let result = access.upgrade().and_then(|access| {
                    access.with_shared(|_| {
                        show_material_window(&app, &ui, "@atlas");
                        Ok(())
                    })
                });
                if let Err(error) = result {
                    app.set_message(error.into());
                }
            }
        });
        ui.borrow_mut().atlas = Some(controller);
    }
    let shared = session_of(ui);
    let initialized = ui.borrow().atlas.as_ref().map(|controller| {
        (
            controller.initialize(&mut lock(&shared), material),
            controller.window.clone_strong(),
        )
    });
    if let Some((result, window)) = initialized {
        let result =
            result.and_then(|()| window.show_in_front().map_err(|error| error.to_string()));
        if let Err(error) = result {
            app.set_message(error.into());
        }
    }
}

fn short_mount(mount: &str) -> String {
    let parts = mount
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    parts[parts.len().saturating_sub(2)..].join("/")
}

fn refresh_favorites_status(window: &MaterialWindow, favorites: &material_favorites::Snapshot) {
    let status = &favorites.status;
    window.set_favorites_reload_available(
        status.reload_available
            && status.persistence != material_favorites::Persistence::Persistent,
    );
    window.set_favorite(favorites.contains(&window.get_material()));
    window.set_favorites_status(
        status
            .error
            .as_deref()
            .unwrap_or(match status.persistence {
                material_favorites::Persistence::Session => "Favorites last for this session",
                material_favorites::Persistence::Persistent => "",
                material_favorites::Persistence::Blocked => "Favorites storage unavailable",
            })
            .into(),
    );
}

pub(super) fn refresh_shared_favorites(
    window: Option<&MaterialWindow>,
    session: &mut Session,
    seen: u64,
) -> u64 {
    let serial = session.material_favorites_serial();
    if serial != seen
        && let Some(window) = window
        && window.window().is_visible()
    {
        refresh_material_catalog(window, session);
    }
    serial
}

fn bind_material_favorites_with_access(
    window: &MaterialWindow,
    access: &DocumentAccess,
    alive: impl Fn() -> bool + 'static,
) {
    let alive: Rc<dyn Fn() -> bool> = Rc::new(alive);
    window.on_toggle_favorite({
        let window = window.as_weak();
        let target = access.downgrade();
        let alive = alive.clone();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if !alive() {
                return;
            }
            with_material_window(&window.as_weak(), &target, |window, shared| {
                let mut session = lock(shared);
                let _ = session.favorite_material(&window.get_material(), !window.get_favorite());
                refresh_material_catalog(window, &mut session);
            });
        }
    });
    window.on_reload_favorites({
        let window = window.as_weak();
        let target = access.downgrade();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if !alive() {
                return;
            }
            with_material_window(&window.as_weak(), &target, |window, shared| {
                let mut session = lock(shared);
                let _ = session.reload_material_favorites();
                refresh_material_catalog(window, &mut session);
            });
        }
    });
}

const TILE_COLUMNS: usize = 5;
const TILE_PAGE: usize = TILE_COLUMNS * 12;

pub(crate) fn refresh_material_catalog(window: &MaterialWindow, session: &mut Session) {
    let favorites = session.material_favorites_snapshot();
    refresh_material_catalog_with_favorites(window, session, &favorites);
}

fn definitions_state(session: &Session) -> String {
    format!(
        "{}:{}",
        session.definitions_serial(),
        session.definitions_status_serial()
    )
}

fn refresh_material_catalog_with_favorites(
    window: &MaterialWindow,
    session: &mut Session,
    favorites: &material_favorites::Snapshot,
) {
    let limit = (window.get_loaded().max(0) as usize).clamp(TILE_PAGE, MAX_MATERIAL_PAGE);
    load_material_tiles(window, session, favorites, 0, limit);
}

fn load_material_tiles(
    window: &MaterialWindow,
    session: &mut Session,
    favorites: &material_favorites::Snapshot,
    start: usize,
    limit: usize,
) {
    window.set_search_pending(false);
    window.set_favorites_revision(favorites.serial.to_string().into());
    window.set_fgd_definitions_state(definitions_state(session).into());
    refresh_favorites_status(window, favorites);
    let source = window
        .get_source_ids()
        .row_data(window.get_source_index().max(0) as usize)
        .map(|source| source.to_string())
        .unwrap_or_else(|| "all".into());
    let filter = editor_core::materials::CatalogFilter {
        source: Some(source.clone()),
        exclude_generated_map_materials: window.get_exclude_generated_map_materials(),
        exclude_fgd_materials: window.get_exclude_fgd_materials(),
        match_mode: match window.get_match_mode() {
            0 => editor_core::materials::NameMatch::Substring,
            1 => editor_core::materials::NameMatch::Prefix,
            _ => editor_core::materials::NameMatch::Regex,
        },
        shader: Some(window.get_shader_filter().to_string()),
    };
    let browse = |session: &mut Session, offset, limit| {
        session.material_catalog_filtered_with_favorites(
            &window.get_filter(),
            &window.get_group(),
            offset,
            limit,
            &filter,
            favorites,
        )
    };
    let mut loaded = browse(session, start, limit);
    if start == 0
        && window.get_group() == "used"
        && window.get_filter().is_empty()
        && loaded.as_ref().is_ok_and(|catalog| catalog.total == 0)
    {
        window.set_group("all".into());
        loaded = browse(session, start, limit);
    }
    let catalog = match loaded {
        Ok(catalog) => catalog,
        Err(error) => {
            window.set_rows(ModelRc::new(VecModel::from(Vec::<MaterialTileRow>::new())));
            window.set_groups(ModelRc::new(VecModel::from(Vec::<AssetGroup>::new())));
            window.set_total(0);
            window.set_catalog_label("Material catalog unavailable".into());
            window.set_shader_scan_pending(false);
            window.set_shader_scan_status(error.clone().into());
            window.set_available(false);
            window.set_preview(slint::Image::default());
            window.set_detail(error.into());
            window.set_fgd_exclusion_status(if window.get_exclude_fgd_materials() {
                "FGD directory filter requested · Catalog unavailable. Turn off Hide FGD-excluded folders to override this filter."
            } else {
                "FGD directory filter off · Catalog unavailable."
            }.into());
            return;
        }
    };
    let exclusions = &catalog.fgd_material_exclusions;
    window.set_fgd_exclusion_status(if exclusions.applied {
        format!("FGD directory rules enabled · {} prefixes · {} matching candidates hidden. Turn off this option to include them.", exclusions.prefix_count, exclusions.excluded_candidates)
    } else if exclusions.ready {
        format!("FGD directory rules off · {} prefixes available", exclusions.prefix_count)
    } else {
        "FGD directory rules off · No valid FGD catalog available".into()
    }.into());
    window.set_shader_scan_pending(catalog.shader_scan.required && !catalog.shader_scan.complete);
    let scan = &catalog.shader_scan;
    let status = if scan.required {
        let mut status = format!(
            "Shader scan: {} / {} materials · {} unavailable{}",
            scan.classified,
            scan.candidates,
            scan.failed,
            if scan.complete {
                ""
            } else {
                " · scanning; counts are partial"
            }
        );
        for failure in &scan.failures {
            status.push_str(&format!("\n{}: {}", failure.material, failure.error));
        }
        if scan.failures_truncated {
            status.push_str("\nFurther classification failures omitted; refine the name/source filters to inspect them.");
        }
        status.push_str("\nShader declarations stay cached until Reload material assets; unresolved materials are not assumed to match.");
        status
    } else {
        String::new()
    };
    window.set_shader_scan_status(status.into());
    let mut source_ids = vec![
        "all".into(),
        "directory".into(),
        "vpk".into(),
        "unavailable".into(),
    ];
    let mut source_labels = vec![
        "All sources".into(),
        "Directories".into(),
        "VPK archives".into(),
        "Unavailable".into(),
    ];
    for source in &catalog.sources {
        source_ids.push(slint::SharedString::from(source.id.as_str()));
        source_labels.push(format!("{} · {}", source.kind, source.mount).into());
    }
    window.set_source_index(
        source_ids
            .iter()
            .position(|candidate| candidate.as_str() == source)
            .unwrap_or(0) as i32,
    );
    window.set_source_ids(ModelRc::new(VecModel::from(source_ids)));
    window.set_source_labels(ModelRc::new(VecModel::from(source_labels)));
    window.set_groups(asset_catalog::group_rows(
        catalog
            .groups
            .iter()
            .map(|group| (group.id.as_str(), group.label.as_str(), group.count)),
    ));
    window.set_total(catalog.total as i32);
    window.set_catalog_label(if catalog.total == 0 {
        if catalog.shader_scan.required && !catalog.shader_scan.matches_complete {
            "No confirmed material matches; shader scan details above".into()
        } else {
            "No matching materials".into()
        }
    } else {
        format!(
            "{}{}",
            crate::count::count(catalog.total, "material", "materials"),
            if catalog.shader_scan.required && !catalog.shader_scan.matches_complete {
                " · confirmed matches"
            } else {
                ""
            }
        )
        .into()
    });
    let layer = if window.get_preview_layer() == 1 {
        session::MaterialPreviewLayer::Secondary
    } else {
        session::MaterialPreviewLayer::Primary
    };
    let loaded_count = catalog.entries.len();
    let tiles = catalog
        .entries
        .into_iter()
        .map(|entry| {
            let preview = material_picker_reference(window, &entry.name).and_then(|material| {
                session.material_preview_layer_channel(
                    &material,
                    layer,
                    session::MaterialPreviewChannel::Color,
                )
            });
            let (image, preview_error) = match preview {
                Ok(preview) => (
                    preview_image(&preview),
                    if preview.image.is_none() {
                        "No display image".into()
                    } else {
                        slint::SharedString::default()
                    },
                ),
                Err(error) => (slint::Image::default(), error.into()),
            };
            let (folder, label) = entry.name.rsplit_once('/').unwrap_or(("", &entry.name));
            MaterialTile {
                label: label.into(),
                folder: folder.into(),
                preview: image,
                preview_error,
                name: entry.name.into(),
                favorite: entry.favorite,
                source: entry.provenance.source.as_ref().map_or_else(
                    || "Current VMT source unavailable".into(),
                    |source| format!("Current VMT: {} · {}", source.kind, source.mount).into(),
                ),
            }
        })
        .collect::<Vec<_>>();
    let rows = tiles
        .chunks(TILE_COLUMNS)
        .map(|tiles| MaterialTileRow {
            tiles: ModelRc::new(VecModel::from(tiles.to_vec())),
        })
        .collect::<Vec<_>>();
    let model = window.get_rows();
    match model.as_any().downcast_ref::<VecModel<MaterialTileRow>>() {
        Some(shown) if start > 0 => shown.extend(rows),
        _ => window.set_rows(ModelRc::new(VecModel::from(rows))),
    }
    window.set_loaded((start + loaded_count) as i32);
    window.set_favorite(favorites.contains(&window.get_material()));
}

const NEXT_MATERIAL: &str = "@next";
const PAINT_TEXTURE_TOOL: i32 = 5;

fn bind_material_choice(window: &MaterialWindow, app: &AppWindow, ui: &SharedUi) {
    let target = file_access(ui).downgrade();
    window.on_use_material({
        let (window, app, ui) = (window.as_weak(), app.as_weak(), Rc::downgrade(ui));
        move || {
            let (Some(window), Some(app), Some(ui)) =
                (window.upgrade(), app.upgrade(), ui.upgrade())
            else {
                return;
            };
            with_material_window(&window.as_weak(), &target, |window, shared| {
                let material = window.get_material();
                let mut session = lock(shared);
                if !review_material_choice(window, &mut session) {
                    return;
                }
                if let Some(target) = ui.borrow().carve_material_target.clone() {
                    if let Err(error) = crate::carve_ui::choose_material(
                        &app.global::<crate::CarveTool>(),
                        &session,
                        &target,
                        &material,
                    ) {
                        window.set_detail(error.into());
                        return;
                    }
                } else if ui.borrow().material_for_texture_tool {
                    if let Some(controller) = &ui.borrow().texture_tool {
                        controller.choose_material(&session, &material);
                    }
                } else if ui.borrow().material_for_overlay_tool {
                    if let Some(controller) = &ui.borrow().overlay_tool {
                        controller.choose_material(&session, &material);
                    }
                } else if ui.borrow().material_for_rope {
                    crate::rope_tool_ui::choose_material(
                        &app.global::<crate::RopeTool>(),
                        &session,
                        &material,
                    );
                } else if let Some(replacement) = ui.borrow().material_for_replace {
                    if let Some(controller) = &ui.borrow().material_replace {
                        controller.choose_material(&mut session, replacement, &material);
                    }
                } else if ui.borrow().material_for_clip {
                    app.set_clip_material(material);
                    if let Some(points) = session.clip_points().map(|d| d.points.clone()) {
                        if let Err(error) = change_clip_points(&app, &mut session, points) {
                            window.set_detail(error.into());
                            return;
                        }
                    } else {
                        session.cancel_clip_preview();
                    }
                    refresh_clip(&app, &session);
                } else if ui.borrow().material_for_primitive {
                    if app.get_docked_tool() == crate::DockedTool::Shape {
                        primitive_ui::choose_material(
                            &app.global::<crate::ShapeTool>(),
                            &mut session,
                            &material,
                        );
                    }
                } else if ui.borrow().material_for_polygon {
                    if app.get_docked_tool() == crate::DockedTool::Polygon
                        && let Some(polygon) = &ui.borrow().polygon
                    {
                        polygon.choose_material(&mut session, &material);
                    }
                } else if ui.borrow().material_for_partition {
                    if app.get_docked_tool() == crate::DockedTool::Reshape {
                        let components = &app.global::<crate::ReshapeTool>();
                        let Some(target) = ui.borrow().partition_material_target.clone() else {
                            return;
                        };
                        if let Err(error) = components_ui::choose_partition_material(
                            components,
                            &mut session,
                            &target,
                            Some(material.as_str()),
                        ) {
                            window.set_detail(error.into());
                            return;
                        }
                    }
                } else if ui.borrow().material_for_extrusion {
                    if app.get_docked_tool() == crate::DockedTool::Reshape {
                        let components = &app.global::<crate::ReshapeTool>();
                        let Some(target) = ui.borrow().extrusion_material_target else {
                            return;
                        };
                        if let Err(error) = components_ui::choose_extrusion_material(
                            components,
                            &mut session,
                            target,
                            &material,
                        ) {
                            window.set_detail(error.into());
                            return;
                        }
                    }
                } else if ui.borrow().material_for_decal {
                    if let Some(controller) = &ui.borrow().entity_tool {
                        controller.choose_material(&session, &material);
                    }
                } else if ui.borrow().material_for_atlas {
                    if let Some(controller) = &ui.borrow().atlas {
                        controller.choose_material(&mut session, &material);
                    }
                } else if ui.borrow().material_for_group {
                    if let Some(controller) = &ui.borrow().surface_group {
                        controller.choose_material(&session, &material);
                    }
                } else {
                    app.set_material(material.clone());
                    refresh_material_preview(&app, &mut session);
                    let targets = session.material_targets();
                    let painting = app.get_handles_mode_index() == PAINT_TEXTURE_TOOL;
                    if !ui.borrow().material_for_next
                        && !painting
                        && !targets.is_empty()
                        && let Err(error) =
                            session.apply_material(Actor::User, &targets, material.trim())
                    {
                        window.set_detail(error.into());
                        return;
                    }
                }
                drop(session);
                let _ = window.hide();
            });
        }
    });
}

pub(super) fn show_material_window(app: &AppWindow, ui: &SharedUi, key: &str) {
    if ui.borrow().material_window.is_none() {
        let window = match MaterialWindow::new() {
            Ok(window) => window,
            Err(error) => {
                app.set_message(error.to_string().into());
                return;
            }
        };
        let access = file_access(ui);
        let owner = Rc::downgrade(ui);
        bind_material_search_input(&window);
        bind_material_search_with_access(&window, &access, {
            let owner = owner.clone();
            move || owner.upgrade().is_some()
        });
        bind_material_cancel(&window);
        bind_material_favorites_with_access(&window, &access, move || owner.upgrade().is_some());
        bind_material_preview_with_access(&window, &access);
        bind_material_reload_with_access(&window, &access);
        let source = material_source_ui::bind_with_access(&window, &file_access(ui));
        let mut ui = ui.borrow_mut();
        ui.material_window = Some(window);
        ui.material_source = Some(source);
    }
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let target = if key.is_empty()
        || key == NEXT_MATERIAL
        || key == "@carve"
        || key == "@rope"
        || key == "@place-overlay"
        || key == "@textures"
        || key == "@clip"
        || key == "@primitive"
        || key == "@polygon"
        || key == "@partition"
        || key == "@extrusion"
        || key.starts_with("@replace-")
        || key == "@group"
        || key == "@atlas"
        || key == "@decal"
    {
        None
    } else {
        let Some(id) = inspected_entity(app, &mut session) else {
            return;
        };
        Some((id, key.to_owned(), session.document_generation()))
    };
    let carve_target = if key == "@carve" {
        Some(crate::carve_ui::material_target(
            &app.global::<crate::CarveTool>(),
            &session,
        ))
    } else {
        None
    };
    ui.borrow_mut().carve_material_target = carve_target;
    ui.borrow_mut().material_for_next = key == NEXT_MATERIAL;
    ui.borrow_mut().material_for_rope = key == "@rope";
    ui.borrow_mut().material_for_overlay_tool = key == "@place-overlay";
    ui.borrow_mut().material_for_texture_tool = key == "@textures";
    ui.borrow_mut().material_for_replace = match key {
        "@replace-source" => Some(false),
        "@replace-target" => Some(true),
        _ => None,
    };
    ui.borrow_mut().material_for_group = key == "@group";
    ui.borrow_mut().material_for_atlas = key == "@atlas";
    ui.borrow_mut().material_for_decal = key == "@decal";
    ui.borrow_mut().material_for_clip = key == "@clip";
    ui.borrow_mut().material_for_primitive = key == "@primitive";
    ui.borrow_mut().material_for_polygon = key == "@polygon";
    ui.borrow_mut().material_for_extrusion = key == "@extrusion";
    ui.borrow_mut().material_for_partition = key == "@partition";
    ui.borrow_mut().partition_material_target =
        (key == "@partition").then(|| components_ui::partition_material_target(&session));
    ui.borrow_mut().extrusion_material_target = (key == "@extrusion").then(|| {
        (
            session.partition_preview_token(),
            session.document_generation(),
        )
    });
    let material = if let Some(replacement) = ui.borrow().material_for_replace {
        ui.borrow()
            .material_replace
            .as_ref()
            .map(|controller| {
                if replacement {
                    controller.window.get_replacement().to_string()
                } else {
                    controller.window.get_source().to_string()
                }
            })
            .unwrap_or_default()
    } else if key == "@textures" {
        app.global::<crate::TextureTool>()
            .get_material()
            .to_string()
    } else if key == "@place-overlay" {
        app.global::<crate::OverlayTool>()
            .get_material()
            .to_string()
    } else if key == "@rope" {
        app.global::<crate::RopeTool>().get_material().to_string()
    } else if key == "@carve" {
        app.global::<crate::CarveTool>()
            .get_cut_material()
            .to_string()
    } else if key == "@decal" {
        app.global::<crate::EntityTool>().get_material().to_string()
    } else if key == "@atlas" {
        ui.borrow()
            .atlas
            .as_ref()
            .map(|controller| controller.window.get_material().to_string())
            .unwrap_or_default()
    } else if key == "@partition" {
        app.global::<crate::ReshapeTool>()
            .get_top_material()
            .to_string()
    } else if key == "@extrusion" {
        app.global::<crate::ReshapeTool>()
            .get_wall_material()
            .to_string()
    } else if key == "@primitive" {
        app.global::<crate::ShapeTool>().get_material().to_string()
    } else if key == "@polygon" {
        app.global::<crate::PolygonTool>()
            .get_material()
            .to_string()
    } else if key == "@group" {
        app.global::<crate::GroupTextureTool>()
            .get_material()
            .to_string()
    } else if key == "@clip" {
        app.get_clip_material().to_string()
    } else {
        target
            .as_ref()
            .and_then(|(id, key, _)| {
                session
                    .entity_inspector(*id)
                    .ok()?
                    .properties
                    .into_iter()
                    .find(|field| field.key == *key)
                    .map(|field| field.value)
            })
            .unwrap_or_else(|| app.get_material().to_string())
    };
    let sprite_target = target.as_ref().is_some_and(|(id, key, _)| {
        key.eq_ignore_ascii_case("model")
            && session.document().entity(*id).is_some_and(|entity| {
                editor_core::sprite_resource::is_source(
                    entity
                        .classname()
                        .and_then(|name| session.definitions().class(name)),
                )
            })
    });
    let (material, initial_error) = if sprite_target {
        match editor_core::sprite_resource::picker_name(&material) {
            Ok(material) => (material, None),
            Err(error) => (String::new(), Some(error)),
        }
    } else {
        (material, None)
    };
    ui.borrow_mut().material_target = target.clone();
    let window = ui.borrow().material_window.as_ref().unwrap().clone_strong();
    window.set_sprite_resource(sprite_target);
    if let Some(target) = ui.borrow().material_target.clone() {
        bind_entity_material_choice_with_access(&window, &file_access(ui), target);
    } else {
        bind_material_choice(&window, app, ui);
    }
    window.set_filter("".into());
    window.set_material(material.into());
    window.set_group(
        if sprite_target {
            "all"
        } else if matches!(key, "@place-overlay" | "@overlay" | "@decal") {
            "category:Decals"
        } else {
            "used"
        }
        .into(),
    );
    window.set_loaded(0);
    refresh_material_catalog(&window, &mut session);
    refresh_material_window(&window, &mut session);
    if let Some(error) = initial_error {
        window.set_detail(error.into());
    }
    drop(session);
    if let Err(error) = window.show_in_front() {
        app.set_message(error.to_string().into());
    }
}

fn bind_material_cancel(window: &MaterialWindow) {
    window.on_cancel({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                let _ = window.hide();
            }
        }
    });
}

fn bind_entity_material_choice_with_access(
    window: &MaterialWindow,
    access: &DocumentAccess,
    target: (u32, String, u64),
) {
    window.on_use_material({
        let window = window.as_weak();
        let access = access.downgrade();
        move || {
            with_material_window(&window, &access, |window, shared| {
                let mut session = lock(shared);
                if session.document_generation() != target.2 {
                    window.set_detail("Map changed. Open this picker again.".into());
                    return;
                }
                let material = match material_picker_reference(window, &window.get_material()) {
                    Ok(material) => material,
                    Err(error) => {
                        window.set_detail(error.into());
                        return;
                    }
                };
                if !review_material_choice(window, &mut session) {
                    return;
                }
                let result = session.set_entity_properties(
                    Actor::User,
                    target.0,
                    &[(target.1.clone(), Some(material))],
                );
                if let Err(error) = result {
                    window.set_detail(error.into());
                    return;
                }
                drop(session);
                let _ = window.hide();
            });
        }
    });
}

pub(crate) fn material_picker_reference(
    window: &MaterialWindow,
    material: &str,
) -> Result<String, String> {
    if window.get_sprite_resource() {
        editor_core::sprite_resource::browse_reference(material)
    } else {
        Ok(material.into())
    }
}

fn reload_material_window(window: &MaterialWindow, session: &mut Session) {
    session.reload_material_assets(Actor::User);
    refresh_material_catalog(window, session);
    refresh_material_window(window, session);
}

pub(crate) fn bind_material_reload_with_access(window: &MaterialWindow, access: &DocumentAccess) {
    window.on_reload_material_assets({
        let window = window.as_weak();
        let target = access.downgrade();
        move || {
            with_material_window(&window, &target, |window, shared| {
                reload_material_window(window, &mut lock(shared));
            });
        }
    });
}

pub(crate) fn review_material_choice(window: &MaterialWindow, session: &mut Session) -> bool {
    if window.get_asset_generation().as_str() == session.materials().generation().to_string() {
        return true;
    }
    refresh_material_catalog(window, session);
    refresh_material_window(window, session);
    window.set_detail(
        "Material assets changed. Review the refreshed preview and choose again.".into(),
    );
    false
}
