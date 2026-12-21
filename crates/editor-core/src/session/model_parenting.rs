use std::sync::Arc;

use glam::DVec3;
use map_core::{
    EditError, ObjectId,
    checks::SOURCE_COORDINATE_LIMIT,
    fog::{ParentContext, fixed_parent_binding},
};
use render::models::Instance;
use source_formats::vmf::{Entity, format_vec3, parse_vec3};

use super::checks::verify_dynamic_prop_data;
use super::model_attachments::{
    check_parent_offset, named_attachment_frame, parent_model_sequence, unique_property,
    validate_model_view,
};
use super::model_motion::{self, Motion};
use super::{Actor, Session};

const MAX_BINDING_BYTES: usize = 255;

#[derive(serde::Serialize)]
pub struct AttachmentChange {
    pub parent: u32,
    pub child: u32,
    pub attachment: String,
    pub origin: [f64; 3],
    pub parentname: Option<String>,
}

#[derive(Debug, Clone, Copy, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Parent,
    Place,
    PlaceAndParent,
}

impl Mode {
    pub fn binds(self) -> bool {
        matches!(self, Self::Parent | Self::PlaceAndParent)
    }

    pub fn places(self) -> bool {
        matches!(self, Self::Place | Self::PlaceAndParent)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Parent => "Parent to model attachment",
            Self::Place => "Place at model attachment",
            Self::PlaceAndParent => "Place and parent at model attachment",
        }
    }
}

fn attachment_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > MAX_BINDING_BYTES
        || name.trim() != name
        || name.contains([',', '"'])
        || name.chars().any(char::is_control)
    {
        return Err("Choose an exact model attachment name without commas, quotes, surrounding whitespace or control characters".into());
    }
    Ok(())
}

fn checked_root(context: &ParentContext<'_>, entity: &Entity) -> Result<DVec3, String> {
    for key in ["angles", "angle", "parentname", "parentattachment"] {
        unique_property(entity, key)?;
    }
    if fixed_parent_binding(entity)?.is_some() {
        return Err(format!("entity:{} is already parented", entity.id));
    }
    context.fixed_parent_chain(entity)?;
    unique_property(entity, "origin")?
        .and_then(parse_vec3)
        .filter(|origin| in_bounds(*origin))
        .ok_or_else(|| {
            format!(
                "entity:{} needs a finite origin within Source map coordinates",
                entity.id
            )
        })
}

fn in_bounds(point: DVec3) -> bool {
    point.is_finite() && point.abs().max_element() <= SOURCE_COORDINATE_LIMIT
}

fn binding(
    context: &ParentContext<'_>,
    parent: &Entity,
    attachment: &str,
) -> Result<String, String> {
    let name = unique_property(parent, "targetname")?
        .filter(|s| !s.is_empty())
        .ok_or("Give the model parent a unique targetname first")?;
    if !std::ptr::eq(
        context.named_entity(name, "Model parent targetname")?,
        parent,
    ) {
        return Err("The model parent's targetname resolves to a different entity".into());
    }
    let binding = format!("{name},{attachment}");
    if binding.len() > MAX_BINDING_BYTES {
        return Err(format!(
            "The combined parentname and attachment exceed {MAX_BINDING_BYTES} bytes"
        ));
    }
    Ok(binding)
}

fn visible_model(models: &super::models::Models, id: u32) -> Result<&Instance, String> {
    if let Some(issue) = models.issues.get(&id) {
        return Err(format!("entity:{id}: {issue}"));
    }
    models
        .instances
        .iter()
        .find(|instance| {
            instance.id == ObjectId::Entity(id)
                && instance.has_geometry()
                && instance.appearance.can_be_visible()
        })
        .ok_or_else(|| format!("entity:{id} needs a visible model mesh"))
}

pub fn check_pair(parent_entity: &Entity, child_entity: &Entity) -> Result<bool, String> {
    model_motion::validate_target(parent_entity)?;
    let child_class = unique_property(child_entity, "classname")?
        .ok_or("Model attachment child has no classname")?
        .to_ascii_lowercase();
    let child_is_model = model_motion::dynamic_class(&child_class);
    if child_entity.hidden
        || !child_entity.solids.is_empty()
        || !(child_is_model
            || matches!(child_class.as_str(), "info_particle_system" | "info_target"))
    {
        return Err("Choose a visible info_particle_system, info_target or dynamic prop as the attachment child".into());
    }
    if !parent_entity.extra.is_empty() || !child_entity.extra.is_empty() {
        return Err(
            "Model attachment entities need ordinary editable pose data without opaque blocks"
                .into(),
        );
    }
    Ok(child_is_model)
}

impl Session {
    pub fn attach_to_model(
        &mut self,
        actor: Actor,
        parent: u32,
        child: u32,
        attachment: &str,
        mode: Mode,
    ) -> Result<AttachmentChange, String> {
        self.ensure_not_closing()?;
        if self.face_mode
            || self.clip_tool
            || self.spatial.draw_block
            || self.geometry.paint.enabled
            || self.component_picking().is_some()
            || !self.component_selection().is_empty()
            || self.history_navigation_blocked().is_some()
            || self.has_entity_edit_draft()
        {
            return Err(
                "Finish the active tool, draft, build or launch before using a model attachment"
                    .into(),
            );
        }
        if let Some(draft) = self
            .document_close_review()
            .first_draft_except("model_attachment")
        {
            return Err(format!(
                "Apply or cancel the {draft} draft before using a model attachment"
            ));
        }
        validate_model_view(self.view())?;
        attachment_name(attachment)?;
        if parent == child {
            return Err("Choose a child different from the model parent".into());
        }
        let objects = [ObjectId::Entity(parent), ObjectId::Entity(child)];
        self.require_root_objects(&objects)?;
        let parent_entity = self
            .document
            .entity(parent)
            .ok_or("Model parent is missing")?;
        let child_entity = self
            .document
            .entity(child)
            .ok_or("Model attachment child is missing")?;
        let child_is_model = check_pair(parent_entity, child_entity)?;
        let context = ParentContext::new(self.document.vmf())?;
        checked_root(&context, parent_entity)?;
        let previous_origin = checked_root(&context, child_entity)?;
        if unique_property(parent_entity, "StartDisabled")?
            .is_some_and(|value| !matches!(value, "" | "0"))
        {
            return Err("Enable the model parent at map start before using its attachment".into());
        }
        let evaluation = self.working_evaluation(&self.document);
        if !objects.iter().all(|id| evaluation.objects.contains(id)) {
            return Err("Show both attachment entities in the working view".into());
        }
        let original = visible_model(&evaluation.models, parent)?;
        let initial = if let Some(sequence) = parent_model_sequence(parent_entity)? {
            Motion::prepare(
                &self.game,
                parent_entity,
                original,
                sequence,
                &render::models::AnimationStart::Initial(Default::default()),
            )?
            .at(0.0)?
        } else {
            original.clone()
        };
        let (frame, canonical) =
            named_attachment_frame(&initial, attachment, SOURCE_COORDINATE_LIMIT, mode.binds())?;
        attachment_name(&canonical.name)?;
        let origin = if mode.places() {
            frame.translation
        } else {
            previous_origin
        };
        let mut changes = Vec::with_capacity(2);
        if mode.places() && origin != previous_origin {
            changes.push(("origin".into(), Some(format_vec3(origin))));
        }
        let parentname = if mode.binds() {
            check_parent_offset(frame, origin)?;
            let binding = binding(&context, parent_entity, &canonical.name)?;
            changes.push(("parentname".into(), Some(binding.clone())));
            Some(binding)
        } else {
            unique_property(child_entity, "parentname")?.map(str::to_owned)
        };
        let child_asset = if child_is_model {
            for key in ["model", "modelscale", "skin", "body"] {
                unique_property(child_entity, key)?;
            }
            let child_instance = visible_model(&evaluation.models, child)?;
            let (low, high) = child_instance.bounds();
            let delta = origin - previous_origin;
            if !in_bounds(low + delta) || !in_bounds(high + delta) {
                return Err(
                    "The attachment child model would exceed Source map coordinates".into(),
                );
            }
            Some(child_instance.asset.clone())
        } else {
            None
        };
        let changes = self.checked_entity_property_changes(child, &changes)?;
        let game = self.game.clone();
        let parent_asset = original.asset.clone();
        let report = AttachmentChange {
            parent,
            child,
            attachment: canonical.name.clone(),
            origin: origin.to_array(),
            parentname,
        };
        if changes.is_empty() {
            return Err("The child is already at the attachment".into());
        }
        self.edit(actor, mode.label(), |tx| {
            map_core::edit::set_properties(tx, child, &changes)?;
            parent_asset
                .verify_source(&game)
                .map_err(EditError::Invalid)?;
            if let Some(asset) = child_asset
                && !Arc::ptr_eq(&asset, &parent_asset)
            {
                asset.verify_source(&game).map_err(EditError::Invalid)?;
            }
            for id in [parent, child] {
                let entity = tx
                    .document()
                    .entity(id)
                    .ok_or_else(|| EditError::Invalid(format!("Missing entity:{id}")))?;
                verify_dynamic_prop_data(&game, entity).map_err(EditError::Invalid)?;
            }
            Ok(report)
        })
    }
}
