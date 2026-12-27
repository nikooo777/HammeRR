use std::collections::HashSet;

use compiler::lighting::PointLight;
use compiler::lighting::preview::{MAX_CONTRIBUTION, Parameters, Styles, Sun, SunParameters};
use map_core::ObjectId;
use render::lighting::{Light, MAX_LIGHTS, MAX_SUNS, Preview, Report};
use render::{Camera, ResolvedSceneDisplay, SurfaceView, ViewOptions};
use source_formats::bsp::LightingKind;
use source_formats::vmf::{Entity, Vmf};

use super::{Session, instance_contents::Presentation};

fn validate_source(entity: &Entity, is_sun: bool) -> Result<(), String> {
    if !entity.solids.is_empty() {
        return Err("Lighting preview requires point entities without brush geometry".into());
    }
    entity.properties.unique("classname")?;
    entity.properties.unique("origin")?;
    if entity
        .properties
        .unique("parentname")?
        .is_some_and(|name| !name.is_empty())
    {
        return Err("Lighting preview excludes parented lights".into());
    }
    if is_sun {
        for key in ["style", "defaultstyle"] {
            let raw = entity
                .properties
                .unique(key)?
                .map(str::trim)
                .filter(|raw| !raw.is_empty())
                .unwrap_or("0");
            if raw.parse::<u8>() != Ok(0) {
                return Err(format!("Sun preview requires {key} 0"));
            }
        }
        if map_core::light::spawnflags(&entity.properties.0)? & 1 != 0 {
            return Err("Sun preview excludes Initially dark lights".into());
        }
    }
    Ok(())
}

fn pack(parameters: Parameters) -> Light {
    let cone = parameters.cone;
    let fade = parameters.fade.unwrap_or([0.0; 2]);
    Light {
        origin_radius: [
            parameters.origin[0],
            parameters.origin[1],
            parameters.origin[2],
            parameters.radius,
        ],
        intensity_cap: [
            parameters.intensity[0],
            parameters.intensity[1],
            parameters.intensity[2],
            parameters.cap.unwrap_or(0.0),
        ],
        coefficients_spot: [
            parameters.coefficients[0],
            parameters.coefficients[1],
            parameters.coefficients[2],
            if cone.is_some() {
                render::lighting::SPOT_KIND
            } else {
                render::lighting::POINT_KIND
            },
        ],
        direction_inner: cone.map_or([0.0; 4], |cone| {
            [
                cone.direction[0],
                cone.direction[1],
                cone.direction[2],
                cone.inner,
            ]
        }),
        outer_exponent_fade: [
            cone.map_or(0.0, |cone| cone.outer),
            cone.map_or(0.0, |cone| cone.exponent),
            fade[0],
            fade[1],
        ],
    }
}

fn pack_sun(parameters: SunParameters) -> Light {
    Light {
        origin_radius: [
            parameters.ambient[0],
            parameters.ambient[1],
            parameters.ambient[2],
            0.0,
        ],
        intensity_cap: [
            parameters.intensity[0],
            parameters.intensity[1],
            parameters.intensity[2],
            0.0,
        ],
        coefficients_spot: [0.0, 0.0, 0.0, render::lighting::SUN_KIND],
        direction_inner: [
            parameters.direction[0],
            parameters.direction[1],
            parameters.direction[2],
            0.0,
        ],
        ..Default::default()
    }
}

pub(super) fn prepare(
    session: &Session,
    vmf: &Vmf,
    visible: &HashSet<ObjectId>,
    view: ViewOptions,
    references: &Presentation,
) -> Preview {
    let mut preview = Preview {
        report: Report {
            requested: view.lighting_preview,
            channel: view.lighting_channel,
            active: view.lighting_preview && view.surface == SurfaceView::Textured,
            sky_ambient: view.lighting_sky_ambient,
            ..Default::default()
        },
        ..Default::default()
    };
    if !preview.report.active {
        return preview;
    }
    if !view.lighting_exposure_ev.is_finite() || !(-8.0..=8.0).contains(&view.lighting_exposure_ev)
    {
        preview.report.active = false;
        preview.report.unavailable =
            Some("Lighting exposure must be finite and between -8 and 8 EV".into());
        return preview;
    }
    if view.normal_maps && view.lighting_quality == render::lighting::Quality::Fast {
        preview.report.active = false;
        preview.report.unavailable = Some(
            "Fast quality does not support normal maps; choose Detail or turn off Normal maps"
                .into(),
        );
        return preview;
    }
    let root = vmf
        .entities
        .iter()
        .filter(|entity| !entity.hidden && visible.contains(&ObjectId::Entity(entity.id)))
        .map(|entity| (entity, None));
    let children = references
        .visible_points()
        .map(|source| (&source.entity, Some(source)));
    let entities = root.chain(children);
    let suns = entities
        .clone()
        .filter(|(entity, _)| {
            entity
                .classname()
                .is_some_and(|class| class.eq_ignore_ascii_case("light_environment"))
        })
        .count();
    let visible_entities = entities
        .clone()
        .map(|(entity, _)| entity)
        .chain(references.visible_brush_targets())
        .collect::<Vec<_>>();
    let mut styles = match Styles::from_entities(&visible_entities) {
        Ok(styles) => styles,
        Err(error) => {
            preview.report.active = false;
            preview.report.unavailable = Some(error);
            return preview;
        }
    };
    let targets =
        map_core::light::scene_targets(&visible_entities, |name| session.is_origin_material(name));
    let mut valid = 0;
    let mut headroom = 0.0;
    let kind = match view.lighting_channel {
        render::LightingChannel::Ldr => LightingKind::Ldr,
        render::LightingChannel::Hdr => LightingKind::Hdr,
    };
    for (entity, child) in entities {
        let classname = entity.classname().unwrap_or_default();
        let class = classname.to_ascii_lowercase();
        if class != "light" && !class.starts_with("light_") {
            continue;
        }
        let is_sun = class == "light_environment";
        let owner = child.map_or(entity.id, |source| source.owner);
        let result = if !["light", "light_spot", "light_environment"].contains(&class.as_str()) {
            Err(format!(
                "Lighting preview does not support {class}; ambient and dynamic lights are excluded"
            ))
        } else if let Some((key, value)) = entity.properties.iter().find(|(key, value)| {
            compiler::instances::entity_parameter(classname, key, value).is_some()
        }) {
            Err(format!(
                "Unresolved template light value {key}={value}. Bind it through replace01–replace10 on the immediately containing func_instance and refresh Instance contents in the parent."
            ))
        } else if is_sun && suns > MAX_SUNS {
            Err("Conflicting visible light_environment sources; every sun is excluded until only one remains visible".into())
        } else {
            validate_source(entity, is_sun).and_then(|()| {
                let mut source = compiler::map::MapEntity {
                    id: entity.id,
                    classname: class.clone(),
                    properties: entity.properties.0.clone(),
                    brushes: Vec::new(),
                    origin: entity.origin(),
                };
                if is_sun {
                    let light =
                        Sun::from_entity_kind(&source, &targets, kind, view.lighting_sky_ambient);
                    light
                        .and_then(Sun::preview_parameters)
                        .map(|parameters| (pack_sun(parameters), 0, parameters.contribution_bound))
                } else {
                    styles.prepare(&mut source, &mut preview.patterns)?;
                    PointLight::from_entity_kind(&source, -1, kind)
                        .and_then(|light| {
                            if class == "light_spot" {
                                light.with_spotlight(&source, &targets)
                            } else {
                                Ok(light)
                            }
                        })
                        .and_then(|light| light.preview_parameters(&preview.patterns))
                        .map(|parameters| {
                            (
                                pack(parameters),
                                parameters.style,
                                parameters.contribution_bound,
                            )
                        })
                }
            })
        };
        match result {
            Ok((light, style, contribution_bound)) => {
                valid += 1;
                preview.report.admitted_suns += usize::from(is_sun);
                headroom += contribution_bound;
                if preview.lights.len() < MAX_LIGHTS {
                    preview.lights.push(light);
                    preview.style_ids.push(style);
                    preview.report.admitted_entities.push(owner);
                }
            }
            Err(error) => {
                preview.report.excluded_lights += 1;
                preview.report.excluded_suns += usize::from(is_sun);
                let reason = child.map_or_else(
                    || format!("Entity {owner}: {error}"),
                    |source| format!("{source}: {error}"),
                );
                preview.report.diagnostic(Some(owner), None, &reason);
            }
        }
    }
    if valid > MAX_LIGHTS || headroom > MAX_CONTRIBUTION {
        preview.report.active = false;
        preview.report.unavailable = Some(if valid > MAX_LIGHTS {
            format!(
                "{valid} supported lights exceed the {MAX_LIGHTS}-light editor budget; no lights were selected"
            )
        } else {
            "Summed light radiance exceeds editor preview headroom; no lights were selected".into()
        });
        preview.lights.clear();
        preview.style_ids.clear();
        preview.report.admitted_entities.clear();
        preview.report.excluded_lights += valid;
        preview.report.excluded_suns += preview.report.admitted_suns;
        preview.report.admitted_suns = 0;
    } else {
        preview.report.admitted_lights = valid;
    }
    preview
}

impl Session {
    pub fn lighting_preview_state(&mut self) -> serde_json::Value {
        let view = self.view();
        let camera = self.camera();
        let report = self.build_scene_for_view(view).lighting.report;
        let display = self.resolve_scene_display_for_render(view, &camera);
        let mut state = self.lighting_preview_report(view, camera, display, &report);
        state["active_pane"] = serde_json::json!(self.active_view_pane());
        state["panes"] = serde_json::json!(self.visible_view_panes().iter().map(|pane| {
            let display = self.resolve_scene_display_for_render(view, &pane.camera);
            serde_json::json!({"index":pane.index,"active":pane.index==self.active_view_pane(),"projection":pane.camera.projection.name(),"effective_exposure_ev":display.as_ref().ok().map(|display|display.effective_exposure_ev(view.lighting_exposure_ev)),"exposure_owner":display.as_ref().ok().map(|display|if display.active {display.exposure_owner()}else{"authored_lighting"}),"display_curve":display.as_ref().ok().map(|_|"reinhard_per_channel"),"hdr_active":display.as_ref().is_ok_and(|display|display.active),"error":display.as_ref().err()})
        }).collect::<Vec<_>>());
        state
    }

    pub fn lighting_preview_state_for_render(
        &self,
        view: ViewOptions,
        camera: Camera,
        display: ResolvedSceneDisplay,
        report: &Report,
    ) -> serde_json::Value {
        self.lighting_preview_report(view, camera, Ok(display), report)
    }

    fn lighting_preview_report(
        &self,
        view: ViewOptions,
        camera: Camera,
        display: Result<ResolvedSceneDisplay, String>,
        report: &Report,
    ) -> serde_json::Value {
        serde_json::json!({
            "enabled":view.lighting_preview, "channel":view.lighting_channel.name(), "sky_ambient":view.lighting_sky_ambient, "quality":view.lighting_quality.name(), "exposure_ev":view.lighting_exposure_ev,
            "style_time_seconds":view.material_animation_time,
            "requested_channel":view.lighting_channel.name(),"effective_channel":report.active.then_some(view.lighting_channel.name()),
            "requested_exposure_ev":view.lighting_exposure_ev,"effective_exposure_ev":display.as_ref().ok().map(|display|display.effective_exposure_ev(view.lighting_exposure_ev)),
            "hdr_active":display.as_ref().is_ok_and(|display|display.active),"exposure_owner":display.as_ref().ok().map(|display|if display.active {display.exposure_owner()}else{"authored_lighting"}),
            "display_curve":display.as_ref().ok().map(|_|"reinhard_per_channel"),"exposure_error":display.as_ref().err(),"projection":camera.projection.name(),"surface_view":view.surface.name(),
            "display_policy":if display.as_ref().is_ok_and(|display|display.active) {"Authored compiler contributions retain source /255 normalization and compose in linear scene space before shared scene exposure and one Reinhard display pass"}else{"Authored compiler contributions use component exposure and per-channel Reinhard before the legacy scene composition"},
            "summary":report.summary(), "report":report,
            "source":report.source,"source_scope":"Current render document and visible working region, including pending geometry previews. Enabled, current Instance contents contribute visible child lights and targets. Each child light reports its outer reference ID.",
            "limits":{"lights":MAX_LIGHTS,"suns":MAX_SUNS,"diagnostics":render::lighting::MAX_DIAGNOSTICS,"summed_linear_headroom":MAX_CONTRIBUTION,"exposure_ev":[-8,8],"receiver_counts":render::lighting::RECEIVER_COUNTS,"policy":render::lighting::POLICY}
        })
    }
}
