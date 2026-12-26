use compiler::instances::{self, REPLACEMENT_KEYS, ReferencePath, SourceLocation};
use serde_json::{Value, json};
use source_formats::entity_resources::ModelUse;
use source_formats::vmf::Entity;

use super::*;

pub(super) fn light_value_binding_scope() -> Value {
    use map_core::light::ValueKind;

    let runtime_fields = ModelUse::RUNTIME_PROPS
        .into_iter()
        .map(|(class, _)| {
            (
                class,
                map_core::instance_parameters::runtime_prop_fields(class)
                    .collect::<BTreeMap<_, _>>(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let fields: Vec<_> = map_core::light::value_fields().collect();
    let mut classes = Vec::new();
    for &(_, supported, _) in &fields {
        for &class in supported {
            if !classes.contains(&class) {
                classes.push(class);
            }
        }
    }
    let class_properties: serde_json::Map<String, Value> = classes
        .iter()
        .map(|class| {
            let properties: Vec<_> = fields
                .iter()
                .filter_map(|&(key, supported, _)| supported.contains(class).then_some(key))
                .collect();
            (class.to_string(), json!(properties))
        })
        .collect();
    let common_properties: Vec<_> = fields
        .iter()
        .filter_map(|&(key, supported, _)| {
            classes
                .iter()
                .all(|class| supported.contains(class))
                .then_some(key)
        })
        .collect();
    let scalar_properties: Vec<_> = fields
        .iter()
        .filter_map(|&(key, _, kind)| (kind != ValueKind::Color).then_some(key))
        .collect();
    let properties_for_kind = |kind| {
        fields
            .iter()
            .filter_map(|&(key, _, field_kind)| (field_kind == kind).then_some(key))
            .collect::<Vec<_>>()
    };
    let classes_for_kind = |kind| {
        classes
            .iter()
            .copied()
            .filter(|class| {
                fields.iter().any(|&(_, supported, field_kind)| {
                    field_kind == kind && supported.contains(class)
                })
            })
            .collect::<Vec<_>>()
    };
    json!({
        "classes":classes,"properties":common_properties,"class_properties":class_properties,
        "scope":"direct_visible_child_of_immediately_containing_func_instance",
        "helper_fields":REPLACEMENT_KEYS,
        "binding_form":"$identifier literal","binding_separator":"first ASCII space",
        "token_form":"whole_value_$identifier","identifier":"1–64 ASCII bytes: letter or underscore first, then letters, digits or underscores",
        "case_insensitive_names":true,"field_bytes":instances::MAX_FIELD_BYTES,
        "literal_only":false,"root_literal_only":true,"empty_replacement_fields":true,
        "nested_forwarding":true,"forwarding_operand":"whole_value_$identifier",
        "forwarding_scope":"immediately_containing_func_instance","forwarding_same_name":true,
        "forwarding_sibling_lookup":false,"forwarding_recursive":false,
        "forwarding_max_helper_levels":instances::MAX_EXPANSION_DEPTH,
        "rejected":["duplicates","missing","unused","recursive","embedded","unsupported_context","implicit_ancestor_search"],
        "runtime_prop_fields":runtime_fields,
        "static_prop_fields":instances::STATIC_PROP_FIELDS.iter().copied().collect::<BTreeMap<_,_>>(),
        "brush_side_material":{
            "owners":["worldspawn","func_detail","func_brush","func_wall","func_water","func_water_analog"],
            "terrain_owners":["worldspawn","func_detail"],
            "literal":"Relative material name such as brick/brickwall001a, without materials/ or a .vmt or .vtf extension",
            "whole_field_only":true,
            "effective_material_checks":["refresh","child_edit_preview","collapse","compile"]
        },
        "other_parameter_contexts":false,"scalar_parameters":true,
        "scalar_properties":scalar_properties,
        "sun_spread_properties":properties_for_kind(ValueKind::SunSpreadAngle),"sun_spread_classes":classes_for_kind(ValueKind::SunSpreadAngle),"sun_spread_degrees":[0,90],
        "falloff_distance_properties":properties_for_kind(ValueKind::FalloffDistance),
        "falloff_distance_classes":classes_for_kind(ValueKind::FalloffDistance),
        "falloff_radius_properties":properties_for_kind(ValueKind::FalloffRadius),
        "falloff_radius_classes":classes_for_kind(ValueKind::FalloffRadius),
        "falloff_radius_precedence":"positive 50% distance selects percentage falloff instead",
        "hard_falloff_properties":properties_for_kind(ValueKind::HardFalloff),
        "hard_falloff_classes":classes_for_kind(ValueKind::HardFalloff),
        "hard_falloff_values":[0,1],"hard_falloff_requires_positive_half_when_one":true,
        "attenuation_coefficient_properties":properties_for_kind(ValueKind::AttenuationCoefficient),
        "attenuation_coefficient_classes":classes_for_kind(ValueKind::AttenuationCoefficient),
        "attenuation_coefficient_precedence":"positive 50% distance selects percentage falloff instead",
        "attenuation_coefficient_all_zero":"ordinary constant falloff",
        "spotlight_angle_properties":properties_for_kind(ValueKind::SpotlightAngle),
        "spotlight_angle_classes":classes_for_kind(ValueKind::SpotlightAngle),
        "spotlight_angle_degrees":[0,90],"spotlight_point_angles":[180,180],
        "spotlight_focus_properties":properties_for_kind(ValueKind::SpotlightFocus),
        "spotlight_focus_classes":classes_for_kind(ValueKind::SpotlightFocus),
        "spotlight_pitch_properties":properties_for_kind(ValueKind::SpotlightPitch),
        "spotlight_pitch_classes":classes_for_kind(ValueKind::SpotlightPitch),"spotlight_pitch_degrees":[-90,90],
        "scalar_literal":"one finite number; nonnegative except spotlight pitch; hard falloff zero or one","entity_fields":instances::ENTITY_BINDING_FIELDS, "func_instance_parms":true,
        "declaration_scope":"Optional parm1 through parm10 type hints. Set each value on the reference.",
        "standalone_unresolved_compilation":false,"authored_lighting_preview_resolution":true,
        "authored_lighting_preview_scope":"Visible placements in refreshed, enabled Instance contents. Unresolved standalone lights remain excluded."
    })
}

#[derive(Clone, Debug, Default)]
pub struct Changes {
    pub file: Option<String>,
    pub origin: Option<String>,
    pub angles: Option<String>,
    pub replacements: BTreeMap<String, String>,
}

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    form: Option<Form>,
}

#[derive(Clone, PartialEq, serde::Serialize)]
struct Fields {
    file: String,
    origin: String,
    angles: String,
    replacements: BTreeMap<String, String>,
}

struct Form {
    token: u64,
    owner: Actor,
    entity: Option<u32>,
    generation: u64,
    revision: u64,
    definitions: u64,
    saved: u64,
    path: Option<PathBuf>,
    location: Option<SourceLocation>,
    source_error: Option<String>,
    original: Fields,
    values: Fields,
    checked: Option<ReferencePath>,
    candidate_error: Option<String>,
}

impl Form {
    fn changes(&self, entity: &Entity) -> Vec<(String, Option<String>)> {
        let mut changes = Vec::new();
        if self.entity.is_some() {
            for (key, original, value) in [
                ("file", &self.original.file, &self.values.file),
                ("origin", &self.original.origin, &self.values.origin),
                ("angles", &self.original.angles, &self.values.angles),
            ] {
                if original != value {
                    changes.push((key.to_owned(), Some(value.clone())));
                }
            }
        }
        for (key, value) in &self.values.replacements {
            if self.original.replacements.get(key) != Some(value) {
                if !value.is_empty()
                    && entity
                        .properties
                        .iter()
                        .any(|(stored, _)| stored != key && stored.eq_ignore_ascii_case(key))
                {
                    changes.push((key.clone(), None));
                }
                changes.push((key.clone(), (!value.is_empty()).then(|| value.clone())));
            }
        }
        changes
    }
}

impl Session {
    pub(super) fn retire_clean_instance_reference(&mut self, actor: Actor) -> Result<(), String> {
        if let Some(form) = &self.instance_reference.form {
            self.instance_reference_form(form.token, Some(actor))?;
            if form.values != form.original {
                return Err(
                    "Apply or cancel edited instance reference fields before collapse".into(),
                );
            }
            self.cancel_instance_reference(actor, form.token)?;
        }
        Ok(())
    }
    fn instance_reference_context(&self) -> Result<(), String> {
        if self.history_navigation_blocked().is_some() || self.has_entity_edit_draft() {
            return Err("Finish the active build, launch or editing draft before authoring an instance reference".into());
        }
        Ok(())
    }

    fn instance_reference_form(&self, token: u64, actor: Option<Actor>) -> Result<&Form, String> {
        let form = self
            .instance_reference
            .form
            .as_ref()
            .filter(|form| form.token == token)
            .ok_or("Instance reference form changed; reopen it")?;
        if actor.is_some_and(|actor| actor != form.owner) {
            return Err("Review the shared instance reference form before changing it".into());
        }
        if form.generation != self.document_generation
            || form.revision != self.document.revision()
            || form.definitions != self.definitions_serial
            || form.saved != self.history_save_serial
            || form.path != self.path
        {
            return Err("Map, saved source or definitions changed; cancel and reopen the instance reference form".into());
        }
        if let Some(location) = &form.location {
            location
                .verify_metadata()
                .map_err(|error| format!("Saved instance source changed: {error}"))?;
        }
        Ok(form)
    }

    fn instance_reference_candidate(&self, form: &Form) -> Result<Entity, String> {
        let mut entity = if let Some(id) = form.entity {
            let entity = self
                .document
                .entity(id)
                .ok_or("Instance helper is missing")?;
            if !entity
                .classname()
                .is_some_and(|name| name.eq_ignore_ascii_case("func_instance"))
            {
                return Err("Select an existing func_instance helper".into());
            }
            entity.clone()
        } else {
            let properties = BTreeMap::from([
                ("file".into(), form.values.file.clone()),
                ("origin".into(), form.values.origin.clone()),
                ("angles".into(), form.values.angles.clone()),
            ]);
            let (classname, properties) =
                self.entity_properties("func_instance", ClassKind::Point, properties)?;
            let mut entity = Entity::new(0, &classname);
            for (key, value) in properties {
                entity.properties.set(key, value);
            }
            entity
        };
        let changes = form.changes(&entity);
        for (key, value) in &changes {
            entity.properties.unique(key)?;
            self.validate_property(
                entity.classname().unwrap_or("func_instance"),
                key,
                value.as_deref(),
            )?;
        }
        map_core::edit::change_properties(&mut entity, &changes)
            .map_err(|error| error.to_string())?;
        instances::helper_template_admission(&entity)?;
        Ok(entity)
    }

    fn instance_reference_entity(&self, id: u32) -> Result<&Entity, String> {
        self.document
            .entity(id)
            .filter(|entity| {
                entity
                    .classname()
                    .is_some_and(|name| name.eq_ignore_ascii_case("func_instance"))
            })
            .ok_or_else(|| "Select an existing func_instance helper".into())
    }

    pub fn editable_instance_reference(&self) -> Result<u32, String> {
        if let [ObjectId::Entity(id)] = self.selected_ids().as_slice() {
            self.instance_reference_entity(*id)?;
            return Ok(*id);
        }
        let roots = self.selected_references()?;
        match roots.first() {
            Some(ObjectId::Entity(id)) => Ok(*id),
            _ => Err("Select complete visible root instance references".into()),
        }
    }

    pub fn begin_instance_reference(
        &mut self,
        actor: Actor,
        entity: Option<u32>,
    ) -> Result<Value, String> {
        self.instance_reference_context()?;
        if self
            .instance_reference
            .form
            .as_ref()
            .is_some_and(|form| form.owner != actor)
        {
            return Err(
                "Review or cancel the shared instance reference form before replacing it".into(),
            );
        }
        let current = entity
            .map(|id| self.instance_reference_entity(id))
            .transpose()?;
        let replacements = REPLACEMENT_KEYS
            .into_iter()
            .map(|key| {
                let value = if let Some(entity) = current {
                    entity.properties.get(key).map(str::to_owned)
                } else {
                    self.definitions
                        .class("func_instance")
                        .and_then(|class| class.property(key))
                        .filter(|property| !property.read_only)
                        .and_then(fgd::Property::default_value)
                };
                (key.to_owned(), value.unwrap_or_default())
            })
            .collect();
        let values = if let Some(entity) = current {
            Fields {
                file: entity.properties.get("file").unwrap_or("").into(),
                origin: entity.properties.get("origin").unwrap_or("0 0 0").into(),
                angles: entity.properties.get("angles").unwrap_or("0 0 0").into(),
                replacements,
            }
        } else {
            let point = self.placement_origin();
            Fields {
                file: String::new(),
                origin: format!("{} {} {}", point.x, point.y, point.z),
                angles: "0 0 0".into(),
                replacements,
            }
        };
        if [&values.file, &values.origin, &values.angles]
            .into_iter()
            .chain(values.replacements.values())
            .any(|value| value.len() > instances::MAX_FIELD_BYTES)
        {
            return Err(
                "Instance reference fields exceed 512 bytes; correct the raw properties first"
                    .into(),
            );
        }
        let (location, source_error) = match self.instance_location() {
            Ok(location) => (Some(location), None),
            Err(error) => (None, Some(error)),
        };
        self.instance_reference.serial = self.instance_reference.serial.wrapping_add(1);
        let token = self.instance_reference.serial;
        self.instance_reference.form = Some(Form {
            token,
            owner: actor,
            entity,
            generation: self.document_generation,
            revision: self.document.revision(),
            definitions: self.definitions_serial,
            saved: self.history_save_serial,
            path: self.path.clone(),
            location,
            source_error,
            original: values.clone(),
            values,
            checked: None,
            candidate_error: None,
        });
        let error = self
            .instance_reference_candidate(self.instance_reference.form.as_ref().unwrap())
            .err();
        self.instance_reference
            .form
            .as_mut()
            .unwrap()
            .candidate_error = error;
        self.instance_reference.serial += 1;
        Ok(self.get_instance_reference())
    }

    pub fn get_instance_reference(&self) -> Value {
        let Some(form) = &self.instance_reference.form else {
            return json!({"token":null,"valid":false,"contents_validation":"not_checked","light_value_bindings":light_value_binding_scope()});
        };
        let context = self.instance_reference_form(form.token, None);
        let error = self
            .instance_reference_context()
            .err()
            .or_else(|| context.err())
            .or_else(|| form.source_error.clone())
            .or_else(|| form.candidate_error.clone());
        let checked = form
            .checked
            .as_ref()
            .map(|reference| reference.verify_metadata());
        let presence_error = checked
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .map(ToString::to_string);
        let components = |raw: &str| {
            source_formats::vmf::parse_vec3(raw)
                .filter(|value| value.is_finite() && value.as_vec3().is_finite())
                .map(|_| {
                    raw.split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
        };
        json!({
            "token":form.token,"owner":form.owner.label(),"entity":form.entity.map(|id|format!("entity:{id}")),
            "mode":if form.entity.is_some(){"edit"}else{"create"},"modified":form.values!=form.original,"valid":error.is_none() && presence_error.is_none(),"error":error,
            "file":form.values.file,"origin":form.values.origin,"angles":form.values.angles,
            "replacements":form.values.replacements,
            "origin_components":components(&form.values.origin),"angle_components":components(&form.values.angles),
            "source":form.path.as_ref().map(|path|path.display().to_string()),
            "directory":form.path.as_ref().and_then(|path|path.parent()).map(|path|path.display().to_string()),
            "source_admitted":form.location.is_some(),"presence_checked":checked.as_ref().is_some_and(Result::is_ok),
            "presence_error":presence_error,"bytes":form.checked.as_ref().map(ReferencePath::bytes),
            "contents_validation":"not_checked",
            "light_value_bindings":light_value_binding_scope(),
            "limits":"Path and file presence only: explicit relative .vmf inside the saved referring parent tree, no child symlinks or path substitution, at most 4 MiB. Load contents and Compile check child keys, whole-value entity and brush material bindings and aggregate/transformed geometry limits. Refresh, child-edit preview, Collapse and Compile check mounted materials for bound sides. Compile checks native validity. Update replacements by slot (replace01 through replace10). An empty string clears the slot. Other slots keep their values. Nested assemblies support four levels with all paths relative to the saved root, including unnamed unparented ordinary func_brush children and ordinary opaque func_wall children with absent or zero source angles. Both require resolved finite origins from an explicit origin or one consumed origin volume. Unnamed func_water and func_water_analog children require an explicit origin, one nodraw cuboid and upright references with yaw in multiples of 90 degrees. Admitted func_brush nonzero initial poses are baked into stationary geometry before helper transforms. Child func_wall cutouts, brush-only controls and global shadow requests are unsupported. Edit supported child objects through Instance contents. See light_value_bindings for the supported fields, including env_sprite. Other substitutions are unavailable.",
        })
    }

    pub fn update_instance_reference(
        &mut self,
        actor: Actor,
        token: u64,
        changes: Changes,
    ) -> Result<Value, String> {
        self.instance_reference_context()?;
        self.instance_reference_form(token, Some(actor))?;
        if changes
            .replacements
            .keys()
            .any(|key| !REPLACEMENT_KEYS.contains(&key.as_str()))
        {
            return Err("Use only replace01 through replace10 in replacements".into());
        }
        if [&changes.file, &changes.origin, &changes.angles]
            .into_iter()
            .flatten()
            .chain(changes.replacements.values())
            .any(|value| value.len() > instances::MAX_FIELD_BYTES || value.contains('\0'))
        {
            return Err("Instance reference fields must fit 512 UTF-8 bytes without NUL".into());
        }
        let form = self.instance_reference.form.as_mut().unwrap();
        if let Some(file) = changes.file
            && form.values.file != file
        {
            form.checked = None;
            form.values.file = file;
        }
        if let Some(origin) = changes.origin {
            form.values.origin = origin;
        }
        if let Some(angles) = changes.angles {
            form.values.angles = angles;
        }
        form.values.replacements.extend(changes.replacements);
        let error = self
            .instance_reference_candidate(self.instance_reference.form.as_ref().unwrap())
            .err();
        self.instance_reference
            .form
            .as_mut()
            .unwrap()
            .candidate_error = error;
        Ok(self.get_instance_reference())
    }

    pub fn check_instance_reference(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.instance_reference_context()?;
        let form = self.instance_reference_form(token, Some(actor))?;
        self.instance_reference_candidate(form)?;
        let location = form.location.as_ref().ok_or_else(|| {
            form.source_error
                .clone()
                .unwrap_or("Save the parent first".into())
        })?;
        let reference = location
            .reference(&form.values.file)
            .map_err(|error| error.to_string())?;
        self.instance_reference.form.as_mut().unwrap().checked = Some(reference);
        self.instance_reference.serial += 1;
        Ok(self.get_instance_reference())
    }

    pub fn instance_reference_file(
        &mut self,
        actor: Actor,
        token: u64,
        selected: &Path,
    ) -> Result<Value, String> {
        self.instance_reference_context()?;
        let form = self.instance_reference_form(token, Some(actor))?;
        let location = form.location.as_ref().ok_or_else(|| {
            form.source_error
                .clone()
                .unwrap_or("Save the parent first".into())
        })?;
        let reference = location
            .reference_from_path(selected)
            .map_err(|error| error.to_string())?;
        let form = self.instance_reference.form.as_mut().unwrap();
        form.values.file = reference.relative().into();
        form.checked = Some(reference);
        let error = self
            .instance_reference_candidate(self.instance_reference.form.as_ref().unwrap())
            .err();
        self.instance_reference
            .form
            .as_mut()
            .unwrap()
            .candidate_error = error;
        self.instance_reference.serial += 1;
        Ok(self.get_instance_reference())
    }

    pub fn review_instance_reference(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        if self
            .instance_reference
            .form
            .as_ref()
            .is_none_or(|form| form.token != token)
        {
            return Err("Instance reference form changed; inspect it again".into());
        }
        self.instance_reference.serial = self.instance_reference.serial.wrapping_add(1);
        let form = self.instance_reference.form.as_mut().unwrap();
        form.token = self.instance_reference.serial;
        form.owner = actor;
        Ok(self.get_instance_reference())
    }

    pub fn cancel_instance_reference(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        if self
            .instance_reference
            .form
            .as_ref()
            .is_none_or(|form| form.token != token || form.owner != actor)
        {
            return Err("Instance reference form belongs to another owner or was replaced".into());
        }
        self.instance_reference.clear_document_draft();
        Ok(json!({"cancelled":true}))
    }

    pub fn apply_instance_reference(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.instance_reference_context()?;
        let form = self.instance_reference_form(token, Some(actor))?;
        let candidate = self.instance_reference_candidate(form)?;
        let location = form.location.as_ref().ok_or_else(|| {
            form.source_error
                .clone()
                .unwrap_or("Save the parent first".into())
        })?;
        let reference = match &form.checked {
            Some(reference) => reference.clone(),
            None => location
                .reference(&form.values.file)
                .map_err(|error| error.to_string())?,
        };
        reference
            .verify_metadata()
            .map_err(|error| error.to_string())?;
        let id = if let Some(id) = form.entity {
            let edits = form.changes(self.instance_reference_entity(id)?);
            self.set_entity_properties(actor, id, &edits)?;
            ObjectId::Entity(id)
        } else {
            let properties = candidate
                .properties
                .iter()
                .filter(|(key, _)| !key.eq_ignore_ascii_case("classname"))
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect::<Vec<_>>();
            let classname = candidate
                .classname()
                .ok_or("Instance classname is missing")?;
            let id = self.edit(actor, "create instance reference", |tx| {
                map_core::edit::create_entity(tx, classname, None, &properties, Vec::new())
            })?;
            self.select(&[id], SelectMode::Replace)?;
            id
        };
        self.instance_reference.clear_document_draft();
        Ok(
            json!({"id":crate::identity::id_string(id),"applied":true,"presence_checked":true,"contents_validation":"not_checked"}),
        )
    }
}

impl State {
    pub(super) fn clear_document_draft(&mut self) {
        self.form = None;
    }

    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.form.as_ref().map(|form| {
            serde_json::json!([
                self.serial,
                form.token,
                form.owner.label(),
                form.values,
                form.checked.is_some(),
                form.candidate_error
            ])
        })
    }
}
