use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use render::ViewOptions;
use render::icons::{Asset, MAX_INSTANCES};
use render::references::Point;

use super::{Presentation, Session, Source};
use crate::session::fgd_helpers::{SpriteGuides, sprites};

pub(super) const MAX_ERROR_BYTES: usize = 512;

fn sprite_error(report: &sprites::Report) -> Option<Cow<'static, str>> {
    if let Some(reason) = report.suppression_reason {
        return Some(Cow::Borrowed(match reason {
            "render_mode_none" | "sprite_starts_off" | "view_disabled" => return None,
            "scene_image_limit" => "Scene image limit reached",
            "specialized_helper" => "Sprite declaration conflicts with another specialized helper",
            "brush_or_nonpoint" => "Sprite requires a point class",
            "invalid_fgd_size" => "Invalid sprite FGD size",
            "invalid_origin" => "Sprite origin is outside the supported range",
            reason => reason,
        }));
    }
    if let Some(error) = &report.error {
        return Some(Cow::Owned(crate::sprite_resource::preview(
            error,
            MAX_ERROR_BYTES,
        )));
    }
    let preview = &report.blend_preview;
    let message = if let Some(error) = &preview.error {
        format!("Showing the raw sprite image. {error}")
    } else if preview.appearance_supported {
        format!(
            "HDR uses the raw sprite image. {}",
            preview.hdrcolorscale.error.as_ref()?
        )
    } else {
        return None;
    };
    Some(Cow::Owned(crate::sprite_resource::preview(
        &message,
        MAX_ERROR_BYTES,
    )))
}

impl Source {
    pub(super) fn sprite_marker(&self, session: &Session, view: ViewOptions) -> bool {
        if !view.sprite_resources {
            return false;
        }
        let Ok((report, _)) = sprites::reference_row(
            session,
            &self.entity,
            self.style.helper.invalid_size,
            view,
            0,
            false,
        ) else {
            return true;
        };
        !matches!(
            report.suppression_reason,
            Some("render_mode_none" | "sprite_starts_off")
        )
    }
}

struct Images<'a> {
    displayed: usize,
    icons: BTreeMap<&'a str, Arc<Asset>>,
}

impl<'a> Images<'a> {
    fn new(displayed: usize) -> Self {
        Self {
            displayed,
            icons: BTreeMap::new(),
        }
    }

    fn point(
        &mut self,
        session: &Session,
        source: &'a Source,
        view: ViewOptions,
        guides: Option<&mut SpriteGuides>,
    ) -> Point<'a> {
        let mut point = Point {
            owner: source.owner,
            source,
            entity: &source.entity,
            helper: &source.style.helper,
            has_model: source.model,
            resource_error: None,
            icon: None,
        };
        if !source.model && source.style.sprite && (view.sprite_resources || guides.is_some()) {
            match sprites::reference_row(
                session,
                point.entity,
                point.helper.invalid_size,
                view,
                self.displayed,
                true,
            ) {
                Ok((report, icon)) => {
                    point.resource_error = sprite_error(&report);
                    point.icon = icon;
                    if let Some(guides) = guides {
                        guides.push_reference(
                            source.owner,
                            source.child,
                            source.occurrence.clone(),
                            report,
                        );
                    }
                }
                Err(error) => point.resource_error = Some(Cow::Borrowed(error)),
            }
        } else if let Some(path) = source.icon_path() {
            let library = &session.materials.icons;
            let asset = if !view.entity_images || self.displayed >= MAX_INSTANCES {
                if view.entity_images {
                    point.resource_error = Some(Cow::Borrowed("Scene icon limit reached"));
                }
                library
                    .cached(path)
                    .filter(|asset| asset.report.error.is_some())
            } else {
                Some(
                    self.icons
                        .entry(path)
                        .or_insert_with(|| library.load(&session.game, path))
                        .clone(),
                )
            };
            point.icon = asset.map(|asset| Session::fgd_icon_instance(point.entity, asset));
        }
        if point
            .icon
            .as_ref()
            .is_some_and(|icon| icon.asset.material.is_some())
        {
            self.displayed += 1;
        }
        point
    }
}

impl Presentation {
    pub(in crate::session) fn point_helpers<'a>(
        &'a self,
        session: &Session,
        view: ViewOptions,
        displayed: usize,
    ) -> Vec<Point<'a>> {
        let mut images = Images::new(displayed);
        let mut points = Vec::with_capacity(self.points.len());
        let cached = session.cached_instance_models();
        let geometry = cached
            .as_ref()
            .and_then(|cached| cached.result.as_ref().ok());
        for source in self.visible_points() {
            let mut point = images.point(session, source, view, None);
            if let Some(error) = geometry.and_then(|g| g.fallback.get(&source.entity.id)) {
                point.has_model = false;
                point.resource_error = error.clone().map(Cow::Owned);
            }
            points.push(point);
        }
        points
    }
}

impl Session {
    pub(in crate::session) fn instance_sprite_guides(
        &self,
        view: ViewOptions,
        displayed: usize,
        guides: &mut SpriteGuides,
    ) {
        if !view.instance_contents || self.instance_contents_suppression().is_some() {
            return;
        }
        let rendered = &self.instance_contents.rendered_report;
        if rendered["token"].as_u64() == Some(self.instance_contents.serial)
            && rendered["status"] == "failed"
        {
            return;
        }
        let Some(ready) = self
            .current_instance_contents()
            .filter(|ready| ready.point_budget.sprites > 0)
        else {
            return;
        };
        if ready.point_budget.models > 0 && self.prepare_instance_models(ready).result.is_err() {
            return;
        }
        let owners = self.visible_instance_owners(ready);
        let mut images = Images::new(displayed);
        for source in ready
            .points
            .iter()
            .filter(|point| owners.contains(&point.owner))
        {
            images.point(self, source, view, Some(guides));
        }
    }
}
