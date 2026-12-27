use glam::{DAffine3, DMat3, DVec3};
use map_core::ObjectId;
use render::models::Instance;
use serde_json::{Value, json};
use source_formats::vmf::Entity;

use super::{Actor, Session};

pub(super) const FRAME_TOLERANCE: f64 = 0.0001;
const MAX_PARENT_ATTACHMENT: usize = 63;

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    guide: Option<Guide>,
}

struct Guide {
    token: u64,
    generation: u64,
    revision: u64,
    scene: u64,
    entity: u32,
    attachment: usize,
    model_choice: Option<u64>,
}

pub(super) fn check_parent_offset(frame: DAffine3, origin: DVec3) -> Result<(), String> {
    let local = frame.inverse().transform_point3(origin);
    if !local.is_finite()
        || local.abs().max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT
        || frame.transform_point3(local).distance(origin) > FRAME_TOLERANCE
    {
        return Err(
            "The child offset from its model attachment exceeds Source map coordinates".into(),
        );
    }
    Ok(())
}

pub(super) fn validate_model_view(view: render::ViewOptions) -> Result<(), String> {
    if !view.authored_models || view.particle_preview != render::particle_preview::Scope::Off {
        return Err("Turn Models on and Particles off".into());
    }
    Ok(())
}

pub(super) fn fixed_parent_frame(
    instance: &Instance,
    attachment: Option<&str>,
    extent: f64,
) -> Result<DAffine3, String> {
    if !instance.asset.model.header.is_static_prop() {
        return Err("Parent model needs fixed static-prop bones; reference poses of animated models are unsupported".into());
    }
    parent_frame(instance, attachment, extent)
}

pub(super) fn parent_frame(
    instance: &Instance,
    attachment: Option<&str>,
    extent: f64,
) -> Result<DAffine3, String> {
    if let Some(attachment) = attachment {
        return named_attachment_frame(instance, attachment, extent, true).map(|(frame, _)| frame);
    }
    if instance.scale != 1.0 {
        return Err("Fixed model parents require modelscale 1".into());
    }
    let frame = DAffine3::from_rotation_translation(instance.rotation, instance.origin);
    validate_parent_frame(frame, extent)?;
    Ok(frame)
}

pub(super) fn named_attachment_frame<'a>(
    instance: &'a Instance,
    name: &str,
    extent: f64,
    bind: bool,
) -> Result<(DAffine3, &'a source_formats::model::Attachment), String> {
    if instance.scale != 1.0 {
        return Err("Model parents require modelscale 1".into());
    }
    if let Some(error) = &instance.asset.model.attachment_error {
        return Err(error.clone());
    }
    let mut attachments = instance
        .asset
        .model
        .attachments
        .iter()
        .enumerate()
        .filter(|(_, attachment)| attachment.name.eq_ignore_ascii_case(name));
    let (index, attachment) = attachments
        .next()
        .ok_or("Parent model has no attachment with the authored name")?;
    if attachments.next().is_some() {
        return Err("Parent model attachment name is ambiguous".into());
    }
    if bind && index >= MAX_PARENT_ATTACHMENT {
        return Err("Parent attachment index exceeds the native parent attachment field".into());
    }
    let frame = instance
        .attachment(index + 1)
        .ok_or("Parent model attachment transform is unavailable")?;
    validate_parent_frame(frame, extent)?;
    Ok((frame, attachment))
}

fn validate_parent_frame(frame: DAffine3, extent: f64) -> Result<(), String> {
    let basis = frame.matrix3;
    if !frame.is_finite()
        || frame.translation.abs().max_element() > extent
        || !(basis.transpose() * basis).abs_diff_eq(DMat3::IDENTITY, FRAME_TOLERANCE)
        || (basis.determinant() - 1.0).abs() > FRAME_TOLERANCE
    {
        return Err(format!(
            "Parent attachment needs a finite proper rigid frame within ±{extent}"
        ));
    }
    Ok(())
}

pub(super) fn validate_fixed_parent_properties(entity: &Entity) -> Result<(), String> {
    if parent_model_sequence(entity)?.is_some() {
        return Err("Animated or separately attached model parents are unsupported".into());
    }
    Ok(())
}

pub(super) fn parent_model_sequence(entity: &Entity) -> Result<Option<&str>, String> {
    for key in [
        "model",
        "origin",
        "angles",
        "angle",
        "modelscale",
        "skin",
        "body",
    ] {
        unique_property(entity, key)?;
    }
    if unique_property(entity, "RandomAnimation")?.is_some_and(|value| value.trim() != "0")
        || unique_property(entity, "parentattachment")?
            .is_some_and(|value| !matches!(value.trim(), "" | "0"))
    {
        return Err("Animated or separately attached model parents are unsupported".into());
    }
    if render::models::scale(entity)? != 1.0 {
        return Err("Fixed model parents require modelscale 1".into());
    }
    let sequence = unique_property(entity, "DefaultAnim")?.filter(|value| !value.is_empty());
    if sequence.is_some_and(|value| value != value.trim()) {
        return Err(
            "Default Animation needs a literal sequence name without surrounding whitespace".into(),
        );
    }
    Ok(sequence)
}

pub(super) fn unique_property<'a>(
    entity: &'a Entity,
    key: &str,
) -> Result<Option<&'a str>, String> {
    let mut field = None;
    for (name, value) in entity.properties.iter() {
        let trimmed = name.trim_end_matches(' ');
        let base = trimmed.split_once('#').map_or(trimmed, |(base, _)| base);
        if base.eq_ignore_ascii_case(key)
            && (base.len() != name.len() || field.replace(value).is_some())
        {
            return Err(format!(
                "Entity {} needs one unambiguous {key} field",
                entity.id
            ));
        }
    }
    Ok(field)
}

pub(super) fn report(
    attachment: &source_formats::model::Attachment,
    index: usize,
    transform: DAffine3,
) -> Value {
    json!({
        "index":index,"name":attachment.name,"bone":attachment.bone,
        "flags":attachment.flags,"world_aligned":attachment.world_aligned(),
        "position":transform.translation.to_array(),
        "axes":[transform.matrix3.x_axis.to_array(),transform.matrix3.y_axis.to_array(),transform.matrix3.z_axis.to_array()]
    })
}

impl State {
    pub(super) fn choice_changed(&mut self, owner: Option<u64>) {
        if self
            .guide
            .as_ref()
            .is_some_and(|guide| guide.model_choice == owner)
        {
            self.guide = None;
            self.serial += 1;
        }
    }

    pub(super) fn materials_reloaded(&mut self, previous: u64, current: u64) {
        if let Some(guide) = &mut self.guide
            && guide.scene == previous
        {
            guide.scene = current;
        }
    }
}

impl Session {
    fn model_attachment(&self, entity: u32, index: usize) -> Result<Value, String> {
        if !std::ptr::eq(self.geometry.document(&self.document), &self.document) {
            return Err("Apply or cancel the active geometry preview first".into());
        }
        let document = self.render_document();
        let source = document.entity(entity).ok_or("Model entity is missing")?;
        if source.hidden {
            return Err(
                "Show the model entity before inspecting its attachment in the viewport".into(),
            );
        }
        let models = self.model_instances(document);
        let instance = models
            .instances
            .iter()
            .find(|instance| instance.id == ObjectId::Entity(entity))
            .map(|instance| self.display_model(document, instance))
            .ok_or_else(|| {
                models
                    .issues
                    .get(&entity)
                    .cloned()
                    .unwrap_or("A supported model is required".into())
            })?;
        let transform = instance
            .attachment(index)
            .ok_or("Choose a valid one-based model attachment index")?;
        let attachment = &instance.asset.model.attachments[index - 1];
        Ok(report(attachment, index, transform))
    }

    pub fn show_model_attachment(
        &mut self,
        entity: u32,
        attachment: usize,
    ) -> Result<Value, String> {
        let point = self.model_attachment(entity, attachment)?;
        self.model_attachments.serial += 1;
        let token = self.model_attachments.serial;
        let previous = self.scene_serial;
        self.scene_serial += 1;
        self.model_browser
            .scene_changed(previous, self.scene_serial);
        self.model_attachments.guide = Some(Guide {
            token,
            generation: self.document_generation,
            revision: self.document.revision(),
            scene: self.scene_serial,
            entity,
            attachment,
            model_choice: self.model_choice_preview_token(),
        });
        self.view_serial += 1;
        Ok(
            json!({"token":token,"entity":format!("entity:{entity}"),"valid":true,"model_choice_token":self.model_choice_preview_token(),"attachment":point}),
        )
    }

    fn checked_model_attachment_guide(&self, guide: &Guide) -> Result<Value, String> {
        if guide.generation != self.document_generation
            || guide.revision != self.document.revision()
            || guide.scene != self.scene_serial
            || guide.model_choice != self.model_choice_preview_token()
        {
            return Err("Map, selection or model assets changed; show the attachment again".into());
        }
        self.model_attachment(guide.entity, guide.attachment)
    }

    pub fn model_attachment_guide(&self) -> Value {
        let Some(guide) = &self.model_attachments.guide else {
            return json!({"token":null,"valid":false});
        };
        match self.checked_model_attachment_guide(guide) {
            Ok(point) => {
                json!({"token":guide.token,"entity":format!("entity:{}",guide.entity),"valid":true,"model_choice_token":guide.model_choice,"attachment":point})
            }
            Err(error) => {
                json!({"token":guide.token,"entity":format!("entity:{}",guide.entity),"valid":false,"model_choice_token":guide.model_choice,"error":error})
            }
        }
    }

    pub fn clear_model_attachment(&mut self, token: u64) -> Result<(), String> {
        if !self
            .model_attachments
            .guide
            .as_ref()
            .is_some_and(|guide| guide.token == token)
        {
            return Err("Model attachment guide was cleared or replaced".into());
        }
        self.model_attachments.clear_document_draft();
        let previous = self.scene_serial;
        self.scene_serial += 1;
        self.model_browser
            .scene_changed(previous, self.scene_serial);
        self.view_serial += 1;
        Ok(())
    }

    pub fn frame_model_attachment(
        &mut self,
        actor: Actor,
        entity: u32,
        attachment: usize,
        aspect: f32,
    ) -> Result<Value, String> {
        if !aspect.is_finite() || aspect <= 0.0 {
            return Err("Viewport aspect must be positive and finite".into());
        }
        let point = self.model_attachment(entity, attachment)?;
        let origin = position(&point);
        self.try_set_camera(self.camera.frame_bounds(
            (origin - DVec3::splat(18.0)).as_vec3(),
            (origin + DVec3::splat(18.0)).as_vec3(),
            aspect,
        ))?;
        self.log(
            actor,
            format!(
                "framed model attachment {}",
                point["name"].as_str().unwrap()
            ),
        );
        Ok(point)
    }

    pub(super) fn append_model_attachment_guide(&self, mesh: &mut render::SceneMesh) {
        let Some(guide) = &self.model_attachments.guide else {
            return;
        };
        if !self.working_object_visible(self.render_document(), ObjectId::Entity(guide.entity)) {
            return;
        }
        let Ok(point) = self.checked_model_attachment_guide(guide) else {
            return;
        };
        let origin = position(&point);
        for (index, color) in [
            [240, 90, 90, 255],
            [95, 220, 125, 255],
            [100, 155, 255, 255],
        ]
        .into_iter()
        .enumerate()
        {
            let axis = DVec3::from_array(std::array::from_fn(|component| {
                point["axes"][index][component].as_f64().unwrap()
            }))
            .normalize();
            for end in [origin, origin + axis * 16.0] {
                mesh.lines.push(render::scene::LineVertex {
                    position: end.as_vec3().to_array(),
                    color,
                });
            }
        }
        for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
            for sign in [-1.0, 1.0] {
                mesh.lines.push(render::scene::LineVertex {
                    position: (origin + axis * sign * 1.5).as_vec3().to_array(),
                    color: [255, 245, 190, 255],
                });
            }
        }
    }
}

fn position(report: &Value) -> DVec3 {
    DVec3::from_array(std::array::from_fn(|axis| {
        report["position"][axis].as_f64().unwrap()
    }))
}

impl State {
    pub(super) fn clear_document_draft(&mut self) {
        self.guide = None;
    }

    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.guide
            .as_ref()
            .map(|guide| serde_json::json!([self.serial, guide.token]))
    }
}
