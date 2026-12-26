use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};

use glam::DVec3;
use map_core::references::InstanceRecipient;
use map_core::{Document, EditError, ObjectId, Transaction, edit, transfer};
use serde_json::{Value, json};

use super::document_close::PASTE;
use super::link_check::{
    DIFFERS_FROM_PREVIEW, InstancesAtCut, InstancesRead, Previewed, Reach, Tried,
};
use super::{Actor, NewNames, SelectMode, Session};

mod native;
use native::Native;

pub trait Transport: Send {
    fn read(&mut self) -> Result<String, String>;
    fn write(&mut self, text: &str) -> Result<(), String>;
}

pub struct Preview {
    pub document: Document,
    pub result: transfer::Result,
    reach: Option<Reach>,
    token: u64,
    generation: u64,
    revision: u64,
    definitions: u64,
    content: u64,
    options: transfer::Options,
    prefab_source: Option<crate::prefabs::Entry>,
    source_error: std::sync::OnceLock<String>,
}

pub(super) struct PreparedPaste {
    pasted: Tried<transfer::Result>,
    options: transfer::Options,
    prefab_source: Option<crate::prefabs::Entry>,
}

struct Receipt {
    generation: u64,
    revision: u64,
    definitions: u64,
    content: u64,
    in_instances: Arc<InstancesAtCut>,
}

pub struct State {
    payload: Option<Arc<transfer::Payload>>,
    pub(super) content: u64,
    serial: u64,
    receipt: Option<Receipt>,
    transport: Box<dyn Transport>,
    pub preview: Option<Preview>,
    /// The instances of the last preview that the user saw in the open panel.
    seen: Option<InstancesRead>,
    shown_prefab: Option<u64>,
    refused: Option<u64>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            payload: None,
            content: 0,
            serial: 0,
            receipt: None,
            transport: Box::<Native>::default(),
            preview: None,
            seen: None,
            shown_prefab: None,
            refused: None,
        }
    }
}

const MAX_LISTED_LINKS: usize = 256;
const MAX_LISTED_MATCHES: usize = 32;
const MAX_FREE_PLACE_STEPS: u32 = 64;
const FOOTPRINT_STEPS_PER_UNIT: f64 = 8.0;

type Footprint = (Option<String>, [i64; 6]);

fn footprint(document: &Document, id: ObjectId, shift: DVec3) -> Option<Footprint> {
    let classname = match id {
        ObjectId::Entity(id) => document
            .entity(id)?
            .classname()
            .map(str::to_ascii_lowercase),
        ObjectId::Solid(_) => None,
    };
    let (mins, maxs) = map_core::query::bounds(document, id)?;
    let corners = [mins + shift, maxs + shift]
        .map(|corner| corner.to_array())
        .concat();
    Some((
        classname,
        std::array::from_fn(|axis| (corners[axis] * FOOTPRINT_STEPS_PER_UNIT).round() as i64),
    ))
}

fn ids(ids: &[ObjectId]) -> Vec<String> {
    ids.iter()
        .copied()
        .map(crate::identity::id_string)
        .collect()
}

pub(super) fn external_links_json(links: &[transfer::External]) -> Value {
    let (only_with_cut_names, always_outside): (Vec<_>, Vec<_>) =
        links.iter().partition(|link| link.with_cut_name);
    always_outside
        .into_iter()
        .chain(only_with_cut_names)
        .take(MAX_LISTED_LINKS)
        .map(|link| {
            json!({
                "source":link.source,
                "target":link.target,
                "location":link.location,
                "destination_match_count":link.matches.len()+link.matches_in_instances,
                "destination_matches_in_instances":link.matches_in_instances,
                "destination_matches":&link.matches[..link.matches.len().min(MAX_LISTED_MATCHES)],
                "only_with_cut_names":link.with_cut_name,
            })
        })
        .collect()
}

fn result_json(result: &transfer::Result) -> Value {
    json!({
        "objects":ids(&result.objects),
        "object_ids":result.mapping.iter().map(|(old,new)|json!({"source":crate::identity::id_string(*old),"copy":crate::identity::id_string(*new)})).collect::<Vec<_>>(),
        "side_ids":result.sides,
        "visgroup_ids":result.visgroups,
        "group_ids":result.groups,
        "names":result.names.iter().map(|name|json!({"source":name.source,"copy":name.copy,"before":name.before,"after":name.after})).collect::<Vec<_>>(),
        "remapped_references":result.remapped_references,
        "external_link_count":result.external.len(),
        "external_links":external_links_json(&result.external)
    })
}

fn cut_objects(
    tx: &mut map_core::Transaction,
    sources: &[ObjectId],
    solids: &BTreeSet<u32>,
) -> Result<(), EditError> {
    map_core::partition_metadata::transfer::remove_for_solids(tx, solids)?;
    map_core::free_partition_metadata::transfer::remove_for_solids(tx, solids)?;
    edit::delete(tx, sources)
}

fn names_of_paste<'a>(options: &transfer::Options, at_cut: &'a InstancesAtCut) -> NewNames<'a> {
    if options.restore_names {
        NewNames::Restored(at_cut)
    } else {
        NewNames::Unplanned
    }
}

fn narrowed_by_paste(payload: &transfer::Payload, options: &transfer::Options) -> usize {
    if options.restore_names {
        0
    } else {
        payload.narrowed_references()
    }
}

pub fn narrowed_links_note(links: usize) -> Option<String> {
    (links > 0).then(|| {
        format!(
            "{} will reach only the copies, not the other objects with that name",
            crate::count::count(links, "link", "links")
        )
    })
}

impl Session {
    pub fn clipboard_stamp(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            self.buffer_review_scope,
            self.document_generation,
            self.document.revision(),
            self.definitions_serial,
            self.scene_serial,
            self.geometry.clipboard.content,
            self.geometry.clipboard.serial
        )
    }

    pub fn clipboard_contents(&self) -> u64 {
        self.geometry.clipboard.content
    }

    pub fn paste_token(&self) -> Option<u64> {
        self.geometry
            .clipboard
            .preview
            .as_ref()
            .map(|preview| preview.token)
    }

    /// The user sees the paste preview now. Tells whether they saw one that was
    /// made from other instances before, if they saw any.
    pub fn show_paste_preview(&mut self) -> Option<bool> {
        let clipboard = &mut self.geometry.clipboard;
        let preview = clipboard.preview.as_ref()?;
        clipboard.shown_prefab = preview.prefab_source.as_ref().map(|_| preview.token);
        preview.reach.as_ref()?.is_new_to(&mut clipboard.seen)
    }

    pub fn lost_prefab_preview(&self) -> bool {
        self.geometry
            .clipboard
            .shown_prefab
            .is_some_and(|shown| self.paste_token() != Some(shown))
    }

    pub fn forget_shown_paste(&mut self) {
        self.geometry.clipboard.seen = None;
        self.geometry.clipboard.shown_prefab = None;
        self.set_paste_refused(false);
    }

    /// The user waits for a preview that was not possible.
    pub fn set_paste_refused(&mut self, refused: bool) {
        self.geometry.clipboard.refused = refused.then(|| self.outside_changes().instances);
    }

    /// Whether the user should see another paste preview, because an instance changed.
    pub fn paste_is_behind(&self) -> bool {
        let State {
            preview, refused, ..
        } = &self.geometry.clipboard;
        if self.can_try_again(&[PASTE], *refused) {
            return true;
        }
        preview.as_ref().is_some_and(|preview| {
            self.checked_paste(preview.token).is_ok()
                && self.may_renew(&[PASTE])
                && self.has_other_instances(&preview.document, preview.reach.as_ref())
        })
    }

    pub fn can_restore_cut_names(&self) -> bool {
        self.geometry
            .clipboard
            .receipt
            .as_ref()
            .is_some_and(|receipt| {
                receipt.generation == self.document_generation
                    && receipt.revision == self.document.revision()
                    && receipt.definitions == self.definitions_serial
                    && receipt.content == self.geometry.clipboard.content
            })
    }

    pub fn clipboard_report(&self) -> Value {
        let _look = self.one_look();
        let payload = self.geometry.clipboard.payload.as_ref().map(|payload| {
            let in_instances=self.shown_to_copies(payload.document());
            let links=payload.external(&self.definitions,&self.document,&in_instances,self.can_restore_cut_names());
            json!({
            "content_revision":self.geometry.clipboard.content,
            "bytes":payload.text().len(),
            "objects":ids(payload.ids()),
            "groups":payload.document().vmf().world.groups.len(),
            "layers":map_core::layers::Graph::read(payload.document()).map(|graph|graph.records.len()).ok(),
            "sides":payload.document().vmf().side_ids().count(),
            "bounds":map_core::query::bounds_of(payload.document(),payload.ids()).map(|(mins,maxs)|[mins.to_array(),maxs.to_array()]),
            "external_link_count":links.as_ref().ok().map(Vec::len),
            "external_link_count_only_with_cut_names":links.as_ref().ok().map(|links|links.iter().filter(|link|link.with_cut_name).count()),
            "external_links":links.as_ref().ok().map(|links|external_links_json(links)),
            "reference_error":links.err().map(|error|error.to_string()),
            "instances_error":self.problem_for_copies(payload.document()),
            "narrowed_references":payload.narrowed_references(),
        }) });
        let preview = self.geometry.clipboard.preview.as_ref().map(|preview| {
            let stale_reason = self.checked_paste(preview.token).err();
            json!({
            "token":preview.token,
            "valid":stale_reason.is_none(),
            "stale_reason":stale_reason,
            "prefab_source":preview.prefab_source.as_ref().map(|source|&source.name),
            "content_revision":preview.content,
            "offset":preview.options.offset.to_array(),
            "rotation":preview.options.rotation.to_array(),
            "scale":preview.options.scale.to_array(),
            "pivot":preview.options.pivot.map(|pivot|pivot.to_array()),
            "pivot_policy":if preview.options.pivot.is_some(){"custom"}else{"bounds_center"},
            "texture_lock":preview.options.texture_lock,
            "keep_external_links":preview.options.keep_external,
            "restore_cut_names":preview.options.restore_names,
            "narrowed_references":self.geometry.clipboard.payload.as_ref().map(|payload|narrowed_by_paste(payload,&preview.options)),
            "instances_error":preview.reach.as_ref().and_then(|reach|reach.problem.as_ref()),
            "bounds":map_core::query::bounds_of(&preview.document,&preview.result.objects).map(|(mins,maxs)|[mins.to_array(),maxs.to_array()]),
            "result":result_json(&preview.result),
        })});
        json!({"snapshot":self.clipboard_stamp(),"payload":payload,"preview":preview,"can_restore_cut_names":self.can_restore_cut_names(),
            "native_format":"UTF-8 VMF text; system access is explicit and may be unavailable on headless displays. Hammer++ 8872 uses a process-local object clipboard; exchange VMF files with Hammer.",
            "limits":{"bytes":transfer::MAX_BYTES,"objects":map_core::repeat::MAX_SOURCES,"objects_including_owned_brushes":map_core::repeat::MAX_OBJECTS,"sides":map_core::repeat::MAX_SIDES,"groups":transfer::MAX_GROUPS,"layers":transfer::MAX_GROUPS,"depth":transfer::MAX_DEPTH,"nodes":transfer::MAX_NODES},
            "reference_policy":"Unique names and exact internal FGD/I/O/parent links remap. External links require explicit keep-by-name. Resolvable saved partitions transfer with their attached materials and texture projections. Uncertain/script-driven links, numeric references and unsupported partition extensions reject. Other opaque metadata remains verbatim.",
            "placement_order":"Scale in world XYZ, rotate world X/Y/Z around the source pivot (bounds centre by default), then apply the world offset.",
        })
    }

    fn check_clipboard_stamp(&self, snapshot: &str) -> Result<(), String> {
        if self.clipboard_stamp() != snapshot {
            return Err("Map, selection or clipboard changed; inspect the clipboard again".into());
        }
        Ok(())
    }

    fn install_clipboard(&mut self, payload: transfer::Payload) {
        self.clear_paste_preview();
        self.geometry.clipboard.payload = Some(Arc::new(payload));
        self.geometry.clipboard.content += 1;
        self.geometry.clipboard.receipt = None;
        self.view_serial += 1;
    }

    fn publish(&mut self, text: &str) -> Result<(), String> {
        let _write = self.begin_clipboard_write();
        self.geometry.clipboard.transport.write(text)
    }

    pub fn capture_clipboard(
        &mut self,
        actor: Actor,
        sources: &[ObjectId],
        snapshot: &str,
        cut: bool,
        system: bool,
    ) -> Result<Value, String> {
        self.check_clipboard_stamp(snapshot)?;
        self.ensure_rename_decided()?;
        self.require_root_objects(sources)?;
        self.ensure_partitions_resolved()?;
        let in_instances = self.reached_by_copies(sources).unwrap_or_default();
        let payload =
            transfer::Payload::capture(&self.document, sources, &self.definitions, &in_instances)
                .map_err(|error| error.to_string())?;
        let solids = payload
            .document()
            .vmf()
            .solids()
            .map(|solid| solid.id)
            .collect::<BTreeSet<_>>();
        let mut at_cut = InstancesAtCut::default();
        if cut {
            let entities = self.whole_entities(sources).map(|entity| entity.id);
            let entities = entities.collect::<HashSet<_>>();
            at_cut = self.link_check().around_cut(&self.document, &entities);
            let mut draft = self.document.preview_snapshot();
            draft
                .edit("prepare cut", |tx| cut_objects(tx, sources, &solids))
                .map_err(|error| error.to_string())?;
            let paste_back = transfer::Options {
                keep_external: true,
                restore_names: true,
                ..Default::default()
            };
            let in_instances =
                |map: &Document| self.link_check().map(map).recipients_in_instances();
            self.paste_into(draft, &payload, paste_back, &at_cut, in_instances)
                .map_err(|error| {
                    format!("Not cut, because these objects could not be pasted back: {error}")
                })?;
        }
        if system {
            self.publish(payload.text())?;
        }
        if cut {
            self.edit(actor, "cut objects", |tx| cut_objects(tx, sources, &solids))?;
            self.install_clipboard(payload);
            self.geometry.clipboard.receipt = Some(Receipt {
                generation: self.document_generation,
                revision: self.document.revision(),
                definitions: self.definitions_serial,
                content: self.geometry.clipboard.content,
                in_instances: Arc::new(at_cut),
            });
        } else {
            let note = narrowed_links_note(payload.narrowed_references())
                .map_or_else(String::new, |note| format!(". {note}"));
            self.install_clipboard(payload);
            self.log(
                actor,
                format!(
                    "copied {} to clipboard{note}",
                    crate::count::count(sources.len(), "object", "objects")
                ),
            );
        }
        Ok(self.clipboard_report())
    }

    pub fn import_clipboard(
        &mut self,
        actor: Actor,
        text: Option<&str>,
        snapshot: &str,
    ) -> Result<Value, String> {
        self.check_clipboard_stamp(snapshot)?;
        let native;
        let text = if let Some(text) = text {
            text
        } else {
            native = self.read_system_clipboard()?;
            &native
        };
        self.install_clipboard_text(actor, text)?;
        Ok(self.clipboard_report())
    }

    fn read_system_clipboard(&mut self) -> Result<String, String> {
        self.read_steady_clipboard(|session| session.geometry.clipboard.transport.read())
    }

    fn install_clipboard_text(&mut self, actor: Actor, text: &str) -> Result<(), String> {
        if self
            .geometry
            .clipboard
            .payload
            .as_ref()
            .is_some_and(|payload| payload.text() == text)
        {
            return Ok(());
        }
        let payload = transfer::Payload::decode(text, &self.definitions)
            .map_err(|error| error.to_string())?;
        self.install_clipboard(payload);
        self.log(actor, "imported VMF clipboard payload");
        Ok(())
    }

    /// A user pastes what the system clipboard holds, never an older copy in this map.
    pub fn update_clipboard(&mut self, actor: Actor) -> Result<(), String> {
        let text = self.read_system_clipboard()?;
        self.install_clipboard_text(actor, &text).map_err(|error| {
            format!("The clipboard has no map objects that can be pasted. {error}")
        })
    }

    pub fn export_clipboard(&mut self, content: u64, system: bool) -> Result<Value, String> {
        if content != self.geometry.clipboard.content {
            return Err("Clipboard changed; inspect it again".into());
        }
        let payload = self
            .geometry
            .clipboard
            .payload
            .clone()
            .ok_or("Clipboard is empty")?;
        if system {
            self.publish(payload.text())?;
            Ok(json!({"published":true,"content_revision":content,"bytes":payload.text().len()}))
        } else {
            Ok(json!({"content_revision":content,"format":"vmf","text":payload.text()}))
        }
    }

    pub fn clear_paste_preview(&mut self) {
        if self.geometry.clipboard.preview.take().is_some() {
            self.geometry.clipboard.serial += 1;
            self.scene_serial += 1;
            self.view_serial += 1;
        }
    }

    fn checked_paste(&self, token: u64) -> Result<&Preview, String> {
        let preview = self
            .geometry
            .clipboard
            .preview
            .as_ref()
            .filter(|preview| preview.token == token)
            .ok_or("Paste preview was closed or replaced")?;
        if preview.generation != self.document_generation
            || preview.revision != self.document.revision()
            || preview.definitions != self.definitions_serial
            || preview.content != self.geometry.clipboard.content
        {
            return Err(
                "Map, clipboard or entity definitions changed; preview the paste again".into(),
            );
        }
        if preview.options.restore_names && !self.can_restore_cut_names() {
            return Err("Cut-name receipt changed; preview with unique names".into());
        }
        if let Some(error) = preview.source_error.get() {
            return Err(error.clone());
        }
        if let Some(source) = &preview.prefab_source {
            let result = self.check_prefab_preview_source(source);
            if let Err(error) = result {
                let _ = preview.source_error.set(error.clone());
                return Err(error);
            }
        }
        Ok(preview)
    }

    pub fn preview_paste(
        &mut self,
        options: transfer::Options,
        snapshot: &str,
    ) -> Result<Value, String> {
        let source = self
            .geometry
            .clipboard
            .preview
            .as_ref()
            .and_then(|preview| preview.prefab_source.clone());
        if source.is_some() {
            let token = self.geometry.clipboard.preview.as_ref().unwrap().token;
            self.checked_paste(token)?;
        }
        self.check_clipboard_stamp(snapshot)?;
        let payload = self
            .geometry
            .clipboard
            .payload
            .clone()
            .ok_or("Copy objects or import VMF text first")?;
        let prepared = self.prepare_paste(&payload, options, source)?;
        self.install_prepared_paste(prepared);
        Ok(self.clipboard_report())
    }

    pub(super) fn stale_prefab_preview(&self, name: &str, new_name: &str) {
        if let Some(preview) = &self.geometry.clipboard.preview
            && preview
                .prefab_source
                .as_ref()
                .is_some_and(|source| source.name == name)
        {
            let _ = preview.source_error.set(format!(
                "Prefab was renamed to {new_name}; choose it in Prefabs and preview again"
            ));
        }
    }

    fn instances_at_cut(&self) -> Arc<InstancesAtCut> {
        let receipt = self.geometry.clipboard.receipt.as_ref();
        receipt.map_or_else(Arc::default, |receipt| receipt.in_instances.clone())
    }

    fn paste_into(
        &self,
        document: Document,
        payload: &transfer::Payload,
        options: transfer::Options,
        at_cut: &InstancesAtCut,
        in_instances: impl FnOnce(&Document) -> Vec<InstanceRecipient>,
    ) -> Result<Tried<transfer::Result>, String> {
        let links = self.link_check();
        let has_links = !payload.document().vmf().entities.is_empty();
        let in_instances = has_links.then(|| in_instances(&document));
        let new_names = names_of_paste(&options, at_cut);
        let pasted = links.try_edit(document, "preview paste", new_names, |tx| {
            tx.set_recipients_in_instances(in_instances);
            transfer::paste(tx, payload, options, &self.definitions)
        });
        pasted.map_err(|error| error.to_string())
    }

    pub(super) fn prepare_paste(
        &self,
        payload: &transfer::Payload,
        options: transfer::Options,
        prefab_source: Option<crate::prefabs::Entry>,
    ) -> Result<PreparedPaste, String> {
        self.ensure_partitions_resolved()?;
        if options.restore_names && !self.can_restore_cut_names() {
            return Err(
                "Give cut objects their old names back requires an unchanged same-map Cut; use unique names".into(),
            );
        }
        let document = self.document.preview_snapshot();
        let at_cut = self.instances_at_cut();
        let in_instances = |_: &Document| self.recipients_in_instances();
        let pasted = self.paste_into(document, payload, options, &at_cut, in_instances)?;
        if let Some(source) = &prefab_source {
            self.check_prefab_preview_source(source)?;
        }
        Ok(PreparedPaste {
            pasted,
            options,
            prefab_source,
        })
    }

    pub(super) fn install_prefab_paste(
        &mut self,
        actor: Actor,
        payload: transfer::Payload,
        prepared: PreparedPaste,
    ) -> Value {
        if !self
            .geometry
            .clipboard
            .payload
            .as_ref()
            .is_some_and(|current| current.text() == payload.text())
        {
            self.install_clipboard(payload);
            self.log(actor, "imported VMF clipboard payload");
        }
        self.install_prepared_paste(prepared);
        self.clipboard_report()
    }

    fn install_prepared_paste(&mut self, prepared: PreparedPaste) {
        let PreparedPaste {
            pasted,
            options,
            prefab_source,
        } = prepared;
        self.changed();
        self.clear_paint_stroke();
        self.clip_tool = false;
        self.geometry.paint.enabled = false;
        self.spatial.draw_block = false;
        self.geometry.clipboard.serial += 1;
        self.geometry.clipboard.refused = None;
        self.geometry.clipboard.preview = Some(Preview {
            document: pasted.document,
            result: pasted.result,
            reach: pasted.reach,
            token: self.geometry.clipboard.serial,
            generation: self.document_generation,
            revision: self.document.revision(),
            definitions: self.definitions_serial,
            content: self.geometry.clipboard.content,
            options,
            prefab_source,
            source_error: Default::default(),
        });
        self.scene_serial += 1;
        self.view_serial += 1;
    }

    pub fn paste_options(&self) -> Option<transfer::Options> {
        let preview = self.geometry.clipboard.preview.as_ref()?;
        self.checked_paste(preview.token).ok()?;
        Some(preview.options)
    }

    pub fn paste_preview_bounds(&self) -> Option<(DVec3, DVec3)> {
        let preview = self.geometry.clipboard.preview.as_ref()?;
        self.checked_paste(preview.token).ok()?;
        self.object_bounds_in(&preview.document, &preview.result.objects)
    }

    pub fn frame_paste_preview(&mut self, aspect: f32) -> Result<(), String> {
        if !aspect.is_finite() || aspect <= 0.0 {
            return Err("View aspect must be finite and positive".into());
        }
        let (mins, maxs) = self
            .paste_preview_bounds()
            .ok_or("There is no paste preview to show")?;
        self.try_set_camera(
            self.camera
                .frame_bounds(mins.as_vec3(), maxs.as_vec3(), aspect),
        )
    }

    fn free_paste_offset(&self, payload: &transfer::Payload) -> DVec3 {
        let taken = self
            .document
            .objects()
            .filter_map(|id| footprint(&self.document, id, DVec3::ZERO))
            .collect::<HashSet<_>>();
        let step = DVec3::new(self.spatial.grid_size, self.spatial.grid_size, 0.0);
        (0..MAX_FREE_PLACE_STEPS)
            .map(|count| step * f64::from(count))
            .find(|&offset| {
                !payload.ids().iter().any(|&id| {
                    footprint(payload.document(), id, offset)
                        .is_some_and(|place| taken.contains(&place))
                })
            })
            .unwrap_or_default()
    }

    pub fn paste_at_source_options(&mut self, actor: Actor) -> Result<transfer::Options, String> {
        self.update_clipboard(actor)?;
        let payload = self.geometry.clipboard.payload.clone();
        let payload = payload.ok_or("Copy objects first")?;
        let puts_back = self.can_restore_cut_names();
        Ok(transfer::Options {
            offset: if puts_back {
                DVec3::ZERO
            } else {
                self.free_paste_offset(&payload)
            },
            keep_external: true,
            restore_names: puts_back,
            ..Default::default()
        })
    }

    pub fn paste_at_source(&mut self, actor: Actor) -> Result<usize, String> {
        let options = self.paste_at_source_options(actor)?;
        let snapshot = self.clipboard_stamp();
        let report = self.preview_paste(options, &snapshot)?;
        let token = report["preview"]["token"]
            .as_u64()
            .ok_or("Paste preview was closed or replaced")?;
        let applied = self.apply_paste(actor, token);
        if applied.is_err() {
            self.clear_paste_preview();
        }
        applied.map(|result| result["objects"].as_array().map_or(0, Vec::len))
    }

    pub fn apply_paste(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.applied_draft = Some(PASTE);
        let preview = self.checked_paste(token)?;
        let expected = preview.document.vmf().clone();
        let expected_result = preview.result.clone();
        let options = preview.options;
        let payload = self.geometry.clipboard.payload.clone().unwrap();
        let catalog = self.definitions.clone();
        let shown = preview.reach.clone();
        let in_instances = self.still_reached(shown.as_ref())?;
        let paste = |tx: &mut Transaction| {
            tx.set_recipients_in_instances(in_instances);
            let result = transfer::paste(tx, &payload, options, &catalog)?;
            if result != expected_result {
                return Err(EditError::Invalid(DIFFERS_FROM_PREVIEW.into()));
            }
            Ok(result)
        };
        let at_cut = self.instances_at_cut();
        let new_names = names_of_paste(&options, &at_cut);
        let previewed = Some(Previewed {
            map: &expected,
            reach: shown.as_ref(),
        });
        let result = self.edit_as_shown(actor, "paste objects", new_names, previewed, paste)?;
        self.select(&result.objects, SelectMode::Replace)?;
        if let Some(note) = narrowed_links_note(narrowed_by_paste(&payload, &options)) {
            self.log(actor, format!("pasted objects. {note}"));
        }
        self.geometry.clipboard.receipt = None;
        Ok(result_json(&result))
    }

    pub fn cancel_paste(&mut self, token: u64) -> Result<Value, String> {
        self.geometry
            .clipboard
            .preview
            .as_ref()
            .filter(|preview| preview.token == token)
            .ok_or("Paste preview was closed or replaced")?;
        self.clear_paste_preview();
        Ok(self.clipboard_report())
    }
}

impl State {
    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.preview
            .as_ref()
            .map(|preview| serde_json::json!([self.serial, preview.token]))
    }
}
