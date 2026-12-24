use std::collections::BTreeMap;

use map_core::references::{self, InstanceRecipient, Reach, Reference, RenamePlan};
use serde::Serialize;

use super::{Actor, NewNames, Session};

#[derive(Debug, Clone, Serialize)]
pub struct RenameDraft {
    pub token: u64,
    /// The first token, which tells a new draft from a changed one.
    pub(super) begun: u64,
    pub entity: u32,
    pub new_name: String,
    pub rename_group: bool,
    pub accept_review: bool,
    #[serde(skip)]
    pub(super) reviews: Reviews,
    pub show_details: bool,
    pub waits_for_user: bool,
    pub generation: u64,
    pub revision: u64,
    pub definitions_serial: u64,
    pub batch: Option<Vec<(u32, String)>>,
}

/// The links of a rename that need a decision, and what they can reach in
/// instances. The file of an instance can change while the user decides.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Review {
    links: Vec<String>,
    recipients_in_instances: Vec<InstanceRecipient>,
}

impl Review {
    fn of(plan: &RenamePlan) -> Self {
        let links = plan.references.iter().filter(|change| change.review);
        Self {
            links: links.map(|change| format!("{change:?}")).collect(),
            recipients_in_instances: plan.recipients_in_instances.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Reviews {
    shown_to_user: Option<Review>,
    shown_to_agent: Option<Review>,
    accepted: Option<Review>,
}

impl Reviews {
    fn shown_to(&mut self, actor: Actor) -> &mut Option<Review> {
        match actor {
            Actor::Agent => &mut self.shown_to_agent,
            Actor::User | Actor::System => &mut self.shown_to_user,
        }
    }
}

fn rename_label(plan: &RenamePlan) -> String {
    let renamed = if plan.new_name.is_empty() {
        format!("remove the name {}", plan.old_name)
    } else if plan.old_name.is_empty() {
        format!("name an entity {}", plan.new_name)
    } else if plan.entities.len() == 1 {
        format!("rename {} to {}", plan.old_name, plan.new_name)
    } else {
        format!(
            "rename {} entities from {} to {}",
            plan.entities.len(),
            plan.old_name,
            plan.new_name
        )
    };
    let stays = plan
        .references
        .iter()
        .filter(|change| matches!(change.reach, Reach::Left { .. }))
        .count();
    let mut notes = Vec::new();
    if plan.count_joined() > 0 {
        notes.push(format!(
            "{} entities now have this name",
            plan.entities.len() + plan.count_joined()
        ));
    }
    if stays > 0 {
        notes.push(format!(
            "{} with {}",
            crate::count::count(stays, "link stays", "links stay"),
            crate::count::count(plan.count_left(), "other entity", "other entities")
        ));
    }
    if notes.is_empty() {
        renamed
    } else {
        format!("{renamed} · {}", notes.join(" · "))
    }
}

impl Session {
    pub fn rename_waits_for_user(&self) -> bool {
        self.rename_draft
            .as_ref()
            .is_some_and(|draft| draft.waits_for_user)
    }

    pub(super) fn ensure_rename_decided(&self) -> Result<(), String> {
        if self.rename_waits_for_user() {
            return Err("A rename waits in the rename window. Apply or cancel it first".into());
        }
        Ok(())
    }

    pub fn begin_entity_rename_batch(&mut self, entities: &[u32]) -> Result<u64, String> {
        self.ensure_rename_decided()?;
        if self.document.vmf().entities.len() > references::MAX_BULK_RENAME_MAP_ENTITIES {
            return Err(format!(
                "Bulk rename admits maps with at most {} entities",
                references::MAX_BULK_RENAME_MAP_ENTITIES
            ));
        }
        let entities = if entities.is_empty() {
            self.selection
                .iter()
                .map(|id| match id {
                    map_core::ObjectId::Entity(id) => Ok(*id),
                    _ => Err("Select complete entities for bulk rename".to_owned()),
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            entities.to_vec()
        };
        if entities.is_empty()
            || entities.len() > references::MAX_BULK_RENAME_ENTITIES
            || entities
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != entities.len()
        {
            return Err(format!(
                "Capture 1–{} distinct complete entities",
                references::MAX_BULK_RENAME_ENTITIES
            ));
        }
        let names = entities
            .iter()
            .map(|id| {
                let entity = self
                    .document
                    .entity(*id)
                    .ok_or_else(|| format!("Entity {id} no longer exists"))?;
                let name = entity.properties.get("targetname").unwrap_or_default();
                if name.len() > map_core::repeat::MAX_NAME_BYTES {
                    return Err(format!(
                        "Entity {id} name exceeds the {}-byte bulk rename limit",
                        map_core::repeat::MAX_NAME_BYTES
                    ));
                }
                Ok((*id, name.to_owned()))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let token = self
            .rename_serial
            .checked_add(1)
            .ok_or("Rename draft token capacity exhausted")?;
        self.rename_draft = Some(RenameDraft {
            token,
            begun: token,
            entity: names[0].0,
            new_name: names[0].1.clone(),
            rename_group: false,
            accept_review: false,
            reviews: Reviews::default(),
            show_details: true,
            waits_for_user: false,
            generation: self.document_generation,
            revision: self.document.revision(),
            definitions_serial: self.definitions_serial,
            batch: Some(names),
        });
        self.rename_serial = token;
        Ok(token)
    }

    fn checked_rename_batch(&self, token: u64) -> Result<&[(u32, String)], String> {
        self.check_rename_draft(token)?;
        let draft = self.rename_draft.as_ref().unwrap();
        if draft.generation != self.document_generation
            || draft.revision != self.document.revision()
            || draft.definitions_serial != self.definitions_serial
        {
            return Err(
                "Map or definitions changed; cancel and capture the rename set again".into(),
            );
        }
        draft
            .batch
            .as_deref()
            .ok_or("The active rename draft is not a batch".into())
    }

    pub fn update_entity_rename_batch(
        &mut self,
        token: u64,
        names: &[(u32, String)],
    ) -> Result<u64, String> {
        let captured = self.checked_rename_batch(token)?;
        if names.len() != captured.len()
            || names
                .iter()
                .any(|(_, name)| name.len() > map_core::repeat::MAX_NAME_BYTES)
        {
            return Err(format!(
                "Supply every captured name, each at most {} UTF-8 bytes",
                map_core::repeat::MAX_NAME_BYTES
            ));
        }
        let requested = names
            .iter()
            .cloned()
            .collect::<std::collections::BTreeMap<_, _>>();
        if requested.len() != names.len()
            || names.len() != captured.len()
            || captured.iter().any(|(id, _)| !requested.contains_key(id))
        {
            return Err("Supply exactly one proposed name for every captured entity".into());
        }
        let names = captured
            .iter()
            .map(|(id, _)| (*id, requested[id].clone()))
            .collect::<Vec<_>>();
        if names == captured {
            return Ok(token);
        }
        let token = self
            .rename_serial
            .checked_add(1)
            .ok_or("Rename draft token capacity exhausted")?;
        let draft = self.rename_draft.as_mut().unwrap();
        draft.token = token;
        draft.batch = Some(names);
        self.rename_serial = token;
        Ok(token)
    }

    pub fn entity_rename_batch_preview(
        &self,
        token: u64,
    ) -> Result<references::BulkRenamePlan, String> {
        references::plan_many(
            &self.document,
            &self.definitions,
            self.checked_rename_batch(token)?,
        )
    }

    pub fn commit_entity_rename_batch(
        &mut self,
        actor: Actor,
        token: u64,
    ) -> Result<references::BulkRenamePlan, String> {
        self.require_seen_draft(actor, "rename")?;
        let plan = self.entity_rename_batch_preview(token)?;
        if let Some(error) = &plan.error {
            return Err(error.clone());
        }
        if !plan
            .names
            .iter()
            .any(|name| name.old_name.as_deref() != Some(name.new_name.as_str()))
        {
            return Err("Enter at least one changed name before Apply renames".into());
        }
        let label = "rename entity names and references";
        self.edit_with_names(actor, label, NewNames::Planned(&[]), |tx| {
            references::apply_many(tx, &plan)
        })?;
        self.cancel_entity_rename();
        Ok(plan)
    }

    pub fn cancel_entity_rename_batch(&mut self, token: u64) -> Result<(), String> {
        self.check_rename_draft(token)?;
        if self.rename_draft.as_ref().unwrap().batch.is_none() {
            return Err("The active rename draft is not a batch".into());
        }
        self.cancel_entity_rename();
        Ok(())
    }

    pub fn rename_serial(&self) -> u64 {
        self.rename_serial
    }

    pub fn rename_draft(&self) -> Option<&RenameDraft> {
        self.rename_draft.as_ref()
    }

    /// Beside a rename preview they come from the same instances as its links.
    pub fn entity_references(&self, entity: u32) -> Result<Vec<Reference>, String> {
        let map = match self.rename_draft {
            Some(_) => self.map_now(),
            None => self.shown_map(),
        };
        references::incoming(&map, &self.definitions, entity)
    }

    pub fn begin_entity_rename(&mut self, entity: u32) -> Result<(), String> {
        self.ensure_rename_decided()?;
        let entity = self
            .document
            .entity(entity)
            .ok_or("Entity no longer exists")?;
        self.rename_draft = Some(RenameDraft {
            token: self.rename_serial + 1,
            begun: self.rename_serial + 1,
            entity: entity.id,
            new_name: entity
                .properties
                .get("targetname")
                .unwrap_or_default()
                .into(),
            rename_group: false,
            accept_review: false,
            reviews: Reviews::default(),
            show_details: false,
            waits_for_user: false,
            generation: self.document_generation,
            revision: self.document.revision(),
            definitions_serial: self.definitions_serial,
            batch: None,
        });
        self.rename_serial += 1;
        Ok(())
    }

    pub fn check_rename_draft(&self, token: u64) -> Result<(), String> {
        if self
            .rename_draft
            .as_ref()
            .is_none_or(|draft| draft.token != token)
        {
            return Err("Rename draft changed. Reopen References and rename.".into());
        }
        Ok(())
    }

    /// Accepting counts for the links that `actor` was shown last. Without an
    /// answer, an earlier one stays.
    pub fn update_entity_rename(
        &mut self,
        actor: Actor,
        new_name: String,
        rename_group: bool,
        accept_review: Option<bool>,
    ) -> Result<(), String> {
        let token = self.rename_serial + 1;
        let draft = self
            .rename_draft
            .as_mut()
            .ok_or("Begin an entity rename first")?;
        if draft.batch.is_some() {
            return Err("A batch rename is active; use the captured batch controls".into());
        }
        if draft.new_name != new_name || draft.rename_group != rename_group {
            draft.token = token;
            draft.reviews = Reviews::default();
        } else if let Some(accept) = accept_review {
            let shown = draft.reviews.shown_to(actor).clone();
            draft.reviews.accepted = shown.filter(|_| accept);
        }
        draft.new_name = new_name;
        draft.rename_group = rename_group;
        draft.accept_review = draft.reviews.accepted.is_some();
        self.rename_serial = token;
        Ok(())
    }

    pub fn review_is_accepted(&self, plan: &RenamePlan) -> bool {
        let accepted = self.rename_draft.as_ref();
        let accepted = accepted.and_then(|draft| draft.reviews.accepted.as_ref());
        accepted.is_some_and(|accepted| *accepted == Review::of(plan))
    }

    /// The preview that `actor` will see and can accept.
    pub fn show_rename_preview(&mut self, actor: Actor) -> Result<RenamePlan, String> {
        let plan = self.rename_preview()?;
        let is_accepted = self.review_is_accepted(&plan);
        if let Some(draft) = &mut self.rename_draft {
            *draft.reviews.shown_to(actor) = Some(Review::of(&plan));
            if !is_accepted {
                draft.reviews.accepted = None;
                draft.accept_review = false;
            }
        }
        Ok(plan)
    }

    pub fn rename_preview(&self) -> Result<RenamePlan, String> {
        let draft = self
            .rename_draft
            .as_ref()
            .ok_or("Begin an entity rename first")?;
        if draft.batch.is_some() {
            return Err("A batch rename is active; inspect the batch preview".into());
        }
        if draft.generation != self.document_generation
            || draft.revision != self.document.revision()
            || draft.definitions_serial != self.definitions_serial
        {
            return Err("Map or definitions changed. Cancel and reopen the rename preview.".into());
        }
        let mut plan = references::plan(
            &self.map_now(),
            &self.definitions,
            draft.entity,
            &draft.new_name,
            draft.rename_group,
        )?;
        if plan.error.is_none() {
            let problem = self.rename_problem(&plan.recipients_in_instances, |tx| {
                references::apply(tx, &plan, true)
            });
            if let Some((error, link)) = problem {
                plan.error = Some(error);
                plan.show_link(link);
            }
        }
        Ok(plan)
    }

    pub fn commit_entity_rename(&mut self, actor: Actor) -> Result<RenamePlan, String> {
        self.require_seen_draft(actor, "rename")?;
        self.write_entity_rename(actor)
    }

    fn write_entity_rename(&mut self, actor: Actor) -> Result<RenamePlan, String> {
        let plan = self.rename_preview()?;
        let accepted = self.review_is_accepted(&plan);
        let was_accepted = self
            .rename_draft
            .as_ref()
            .is_some_and(|draft| draft.accept_review);
        if was_accepted && !accepted {
            return Err("The links changed after you checked them. Check the list again".into());
        }
        let new_names = NewNames::Planned(&plan.recipients_in_instances);
        self.edit_with_names(actor, &rename_label(&plan), new_names, |tx| {
            references::apply(tx, &plan, accepted)
        })?;
        self.cancel_entity_rename();
        Ok(plan)
    }

    /// Whether the user must decide in the rename window about this name.
    pub fn rename_needs_decision(&mut self, entity: u32, name: &str) -> bool {
        let draft = self.rename_draft.take();
        let serial = self.rename_serial;
        let plan = self
            .begin_entity_rename(entity)
            .and_then(|_| self.update_entity_rename(Actor::System, name.into(), false, None))
            .and_then(|_| self.rename_preview());
        let needs_decision = plan.is_ok_and(|plan| {
            plan.new_name != plan.old_name && plan.error.is_none() && !self.rename_can_apply(&plan)
        });
        self.rename_serial = serial;
        self.rename_draft = draft;
        needs_decision
    }

    pub fn rename_entity_directly(
        &mut self,
        actor: Actor,
        entity: u32,
        name: &str,
    ) -> Result<bool, String> {
        self.begin_entity_rename(entity)?;
        self.update_entity_rename(actor, name.into(), false, None)?;
        let plan = self.rename_preview()?;
        if plan.new_name == plan.old_name {
            self.cancel_entity_rename();
            return Ok(true);
        }
        if self.rename_can_apply(&plan) {
            self.write_entity_rename(actor)?;
            return Ok(true);
        }
        if let Some(error) = plan.error {
            self.cancel_entity_rename();
            return Err(error);
        }
        if let Some(draft) = &mut self.rename_draft {
            draft.waits_for_user = true;
        }
        Ok(false)
    }

    pub(super) fn plan_name_change(
        &self,
        entity: u32,
        changes: &[(String, Option<String>)],
    ) -> Result<Option<RenamePlan>, String> {
        let requested = |name: &str| {
            changes
                .iter()
                .rev()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_deref())
        };
        let class = requested("classname").flatten();
        let name = requested("targetname").map(Option::unwrap_or_default);
        if let Some(class) = class {
            references::check_new_classes(
                &self.document,
                &name.map(|name| (entity, name)).into_iter().collect(),
                &BTreeMap::from([(entity, class)]),
            )?;
        }
        let Some(name) = name else {
            return Ok(None);
        };
        let stored = self
            .document
            .entity(entity)
            .and_then(|entity| entity.properties.get("targetname"))
            .unwrap_or_default();
        if name == stored {
            return Ok(None);
        }
        self.ensure_rename_decided()?;
        let mut changed = self
            .document
            .entity(entity)
            .cloned()
            .ok_or("Entity no longer exists")?;
        map_core::edit::change_properties(&mut changed, changes)
            .map_err(|error| error.to_string())?;
        let plan = references::plan_with_changes(
            &self.map_now(),
            &self.definitions,
            entity,
            name,
            false,
            Some(&changed),
        )?;
        if let Some(error) = plan.error {
            return Err(error);
        }
        let undecided = plan
            .references
            .iter()
            .filter(|change| change.review)
            .count();
        if undecided > 0 {
            return Err(format!(
                "The new name affects {} that you must check first. Use begin_entity_rename, or References and rename in the editor",
                crate::count::count(undecided, "link", "links")
            ));
        }
        Ok(Some(plan))
    }

    pub fn entities_named(&self, name: &str) -> usize {
        self.document
            .vmf()
            .entities
            .iter()
            .filter_map(|entity| entity.properties.get("targetname"))
            .filter(|other| !name.is_empty() && other.eq_ignore_ascii_case(name))
            .count()
    }

    pub fn rename_can_apply(&self, plan: &RenamePlan) -> bool {
        plan.error.is_none()
            && self.rename_draft.is_some()
            && (self.review_is_accepted(plan)
                || !plan.references.iter().any(|change| change.review))
            && plan.entities.iter().any(|id| {
                self.document.entity(*id).is_some_and(|entity| {
                    entity.properties.get("targetname").unwrap_or_default() != plan.new_name
                })
            })
    }

    pub fn set_rename_details(&mut self, show_details: bool) -> Result<(), String> {
        let draft = self
            .rename_draft
            .as_mut()
            .ok_or("Begin an entity rename first")?;
        if draft.show_details != show_details {
            draft.show_details = show_details;
            self.rename_serial += 1;
        }
        Ok(())
    }

    pub fn cancel_entity_rename(&mut self) {
        if self.rename_draft.take().is_some() {
            self.rename_serial += 1;
        }
    }
}
