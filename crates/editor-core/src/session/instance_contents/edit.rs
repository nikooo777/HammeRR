use super::*;
use crate::identity::id_string;
use map_core::transform::{self, Transform};
use source_formats::file_publication::{BoundDestination, Policy};

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChildChange {
    Move { delta: [f64; 3] },
    Rotate { degrees: [f64; 3], pivot: [f64; 3] },
    Scale { factors: [f64; 3], pivot: [f64; 3] },
    Prefix { name: String },
    Postfix { name: String },
    NoFixup {},
}

pub(super) struct Proposal {
    pub guard: DependencyGuard,
    pub actor: Actor,
    pub file: String,
    pub ids: Vec<ObjectId>,
    pub change: ChildChange,
}

pub(super) struct Preview {
    pub actor: Actor,
    pub file: String,
    pub ids: Vec<ObjectId>,
    pub change: ChildChange,
    pub text: Box<str>,
}

fn load(
    guard: &DependencyGuard,
    file: &str,
    control: &compiler::Control,
) -> Result<Document, String> {
    guard.verify_metadata().map_err(|error| error.to_string())?;
    let source = guard.child_source(file)?;
    let (_, bytes) = compiler::FileIdentity::read_bounded(
        source.path(),
        instances::MAX_FILE_BYTES as u64,
        control,
    )
    .map_err(|error| error.to_string())?;
    source
        .verify_bytes(&bytes)
        .map_err(|error| error.to_string())?;
    guard.verify_metadata().map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    let nodes = source_formats::keyvalues::parse_bounded(
        text,
        instances::MAX_DEPTH,
        instances::MAX_FILE_NODES,
    )
    .map_err(|error| error.to_string())?;
    let vmf = Vmf::from_nodes(&nodes).map_err(|error| error.to_string())?;
    if vmf.assets.is_some() {
        return Err("Open the portable child separately to update its packaged assets".into());
    }
    Ok(Document::new(vmf))
}

fn editable_objects(vmf: &Vmf) -> impl Iterator<Item = ObjectId> + '_ {
    let brushes = vmf
        .world
        .solids
        .iter()
        .filter(|s| !s.hidden)
        .map(|s| ObjectId::Solid(s.id));
    let entities = vmf
        .entities
        .iter()
        .filter(|entity| {
            !entity.hidden
                && !entity.solids.iter().any(|solid| solid.hidden)
                && (map_core::brush::is_detail(entity)
                    || entity.classname().is_some_and(|class| {
                        class.eq_ignore_ascii_case("func_instance")
                            || source_formats::entity_resources::ModelUse::prop(
                                &class.to_ascii_lowercase(),
                            )
                            .is_some()
                    }))
        })
        .map(|entity| ObjectId::Entity(entity.id));
    brushes.chain(entities)
}

impl ChildChange {
    fn description(&self) -> String {
        let xyz = |v| source_formats::vmf::format_vec3(DVec3::from_array(v));
        match self {
            Self::Move { delta } => format!("Move by {}", xyz(*delta)),
            Self::Rotate { degrees, pivot } => {
                format!("Rotate {}° about {}", xyz(*degrees), xyz(*pivot))
            }
            Self::Scale { factors, pivot } => {
                format!("Scale by {} about {}", xyz(*factors), xyz(*pivot))
            }
            Self::Prefix { name } if name.is_empty() => "Prefix names automatically".into(),
            Self::Postfix { name } if name.is_empty() => "Postfix names automatically".into(),
            Self::Prefix { name } => format!("Prefix names with {name}"),
            Self::Postfix { name } => format!("Postfix names with {name}"),
            Self::NoFixup {} => "No name fixup".into(),
        }
    }

    fn transform(&self) -> Option<Transform> {
        let mut transform = Transform::default();
        match *self {
            Self::Move { delta } => transform.translation = DVec3::from_array(delta),
            Self::Rotate { degrees, pivot } => {
                transform.rotation = DVec3::from_array(degrees);
                transform.pivot = DVec3::from_array(pivot);
            }
            Self::Scale { factors, pivot } => {
                transform.scale = DVec3::from_array(factors);
                transform.pivot = DVec3::from_array(pivot);
            }
            _ => return None,
        }
        Some(transform)
    }

    fn apply(&self, doc: &mut Document, ids: &[ObjectId]) -> Result<(), String> {
        let available = editable_objects(doc.vmf()).collect::<BTreeSet<_>>();
        for &id in ids {
            if !available.contains(&id) {
                return Err(format!(
                    "Cannot edit {id} here. Select a visible child brush, whole detail, prop or nested reference"
                ));
            }
            if matches!(self, Self::Scale { .. })
                && matches!(id, ObjectId::Entity(n) if !doc.entity(n).is_some_and(map_core::brush::is_detail))
            {
                return Err("Scale only world brushes or whole detail entities".into());
            }
        }
        doc.edit("Edit instance source", |tx| {
            if let Some(transform) = self.transform() {
                return transform::transform(tx, ids, transform);
            }
            let [ObjectId::Entity(id)] = ids else {
                return Err(map_core::EditError::Invalid(
                    "Choose one nested reference to change its name scope".into(),
                ));
            };
            let entity = tx.entity_mut(*id)?;
            let (style, name) = match self {
                Self::Prefix { name } => ("0", Some(name)),
                Self::Postfix { name } => ("1", Some(name)),
                Self::NoFixup {} => ("2", None),
                _ => unreachable!(),
            };
            if let Some(name) = name {
                if name.is_empty() {
                    if entity
                        .properties
                        .get("name")
                        .is_some_and(|value| !value.is_empty())
                    {
                        return Err(map_core::EditError::Invalid(
                            "Clear the legacy name in the child before using automatic names"
                                .into(),
                        ));
                    }
                    entity.properties.remove("targetname");
                } else {
                    if instances::entity_parameter("func_instance", "targetname", name).is_none() {
                        instances::validate_fixup_name(name)
                            .map_err(|error| map_core::EditError::Invalid(error.into()))?;
                    }
                    entity.properties.set("targetname", name);
                }
            }
            entity.properties.set("fixup_style", style);
            instances::helper_template_admission(entity).map_err(map_core::EditError::Invalid)
        })
        .map_err(|error| error.to_string())?;
        if !doc.is_dirty() {
            return Err("The edit does not change this child".into());
        }
        Ok(())
    }
}

impl Proposal {
    pub fn prepare(&self, control: &compiler::Control) -> Result<Preview, String> {
        let mut doc = load(&self.guard, &self.file, control)?;
        self.change.apply(&mut doc, &self.ids)?;
        let child = doc.snapshot_for_save();
        let text = super::super::serialize_instance_child(&child)?;
        Ok(Preview {
            actor: self.actor,
            file: self.file.clone(),
            ids: self.ids.clone(),
            change: self.change.clone(),
            text: text.into_boxed_str(),
        })
    }
}

impl Preview {
    /// The open map may still link to what has another name now.
    pub(super) fn keep_links(&self, session: &Session) -> Result<(), String> {
        let links = session.link_check();
        links.check_file(session.document(), &self.file, &self.text)
    }

    pub fn report(&self) -> Value {
        json!({"file":self.file,"ids":self.ids.iter().copied().map(id_string).collect::<Vec<_>>(),
            "change":self.change,"description":self.change.description(),"owner":self.actor.label()})
    }
}

impl Session {
    fn child_contents(&self, token: u64) -> Result<&Ready, String> {
        self.current_instance_contents()
            .filter(|_| self.instance_contents.serial == token)
            .ok_or_else(|| "Instance contents changed. Refresh and choose the child again".into())
    }

    fn child_source_guard(&self, token: u64) -> Result<&DependencyGuard, String> {
        let ready = self.child_contents(token)?;
        if self.instance_contents.preview.is_some() {
            return Err("Save or discard the child preview first".into());
        }
        ready
            .dependencies
            .as_ref()
            .ok_or_else(|| "No child VMFs in this map".into())
    }

    pub fn instance_source_objects(
        &self,
        token: u64,
        file: &str,
        offset: usize,
    ) -> Result<Value, String> {
        let doc = load(
            self.child_source_guard(token)?,
            file,
            &compiler::Control::default(),
        )?;
        let objects = editable_objects(doc.vmf()).collect::<Vec<_>>();
        let rows = objects
            .iter()
            .skip(offset)
            .take(MAX_ROWS)
            .map(|&id| {
                let bounds = map_core::query::bounds(&doc, id);
                let mut row = match id {
                    ObjectId::Solid(n) => json!(super::super::ObjectReport::from_solid(
                        doc.solid(n).unwrap(),
                        bounds
                    )),
                    ObjectId::Entity(n) => json!(super::super::ObjectReport::from_entity(
                        doc.entity(n).unwrap(),
                        bounds
                    )),
                };
                if let ObjectId::Entity(n) = id {
                    let props = &doc.entity(n).unwrap().properties;
                    row["file"] = json!(props.get("file"));
                    row["fixup_style"] = json!(props.get("fixup_style"));
                    if props.get("classname") == Some("func_instance") {
                        row["legacy_name"] = json!(props.get("name"));
                    }
                    row["model"] = json!(props.get("model"));
                }
                row
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"token":token,"file":file,"objects":rows,"offset":offset,"total":objects.len(),
            "has_more":offset.saturating_add(MAX_ROWS) < objects.len()}),
        )
    }

    pub fn begin_instance_source_preview(
        &mut self,
        actor: Actor,
        token: u64,
        file: String,
        ids: Vec<ObjectId>,
        change: ChildChange,
    ) -> Result<Request, String> {
        if ids.is_empty()
            || ids.len() > MAX_ROWS
            || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
        {
            return Err(format!("Select 1–{MAX_ROWS} distinct child objects"));
        }
        let guard = self.child_source_guard(token)?;
        guard.child_source(&file)?;
        let proposal = Proposal {
            guard: guard.clone(),
            actor,
            file,
            ids,
            change,
        };
        self.begin_contents(actor, Some(proposal))
    }

    pub fn discard_instance_source(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        if self.instance_contents.preview.is_none() {
            return Err("No child preview to discard".into());
        }
        self.clear_instance_contents(actor, token)
    }

    pub fn save_instance_source(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.ensure_not_closing()?;
        if self.compiling() || self.launching() {
            return Err("Wait for the build or launch to finish before saving the child".into());
        }
        let ready = self.child_contents(token)?;
        let edit = self
            .instance_contents
            .preview
            .clone()
            .ok_or("Preview a child edit first")?;
        authorize(edit.actor, actor)?;
        edit.keep_links(self)?;
        let guard = ready.dependencies.clone().ok_or("No child dependencies")?;
        let source = guard.child_source(&edit.file)?;
        let destination = BoundDestination::capture(source.path(), Policy::DirectSource)
            .map_err(|error| error.to_string())?;
        let control = compiler::Control::default();
        guard.verify_metadata().map_err(|error| error.to_string())?;
        let (_claim, _, warnings, ()) = self.publish_map_text(destination, |_, output| {
            output.write(edit.text.as_bytes())?;
            guard.verify(&control).map_err(|error| error.to_string())
        })?;
        self.reset_instance_contents();
        self.log(actor, format!("Saved instance source {}", edit.file));
        for warning in &warnings {
            self.log(actor, format!("{}: {warning}", edit.file));
        }
        Ok(json!({"saved":edit.file,"warnings":warnings,"refresh_required":true}))
    }
}

pub(super) fn authorize(owner: Actor, actor: Actor) -> Result<(), String> {
    if actor == Actor::Agent && owner != actor {
        return Err("This preview belongs to the editor. Save or discard it there".into());
    }
    Ok(())
}
