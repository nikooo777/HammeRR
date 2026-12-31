use super::components::ridge_bindings;
use super::previews;
use map_core::hollow::{self, Spec};
use map_core::surface::FaceId;
use map_core::{Document, EditError, ObjectId, subobject};
use serde_json::{Value, json};
use std::collections::BTreeSet;

use super::{Actor, SelectMode, Session};
use crate::identity::{face_json, id_string};

#[derive(
    Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum HollowSelection {
    #[default]
    Objects,
    Floors,
    Ceilings,
    Walls,
    Slopes,
    Interior,
}

impl HollowSelection {
    pub fn faces(self, result: &hollow::Result) -> Result<Option<Vec<FaceId>>, String> {
        use hollow::Interior;
        let (kind, label) = match self {
            Self::Objects => return Ok(None),
            Self::Floors => (Some(Interior::Floor), "floor"),
            Self::Ceilings => (Some(Interior::Ceiling), "ceiling"),
            Self::Walls => (Some(Interior::Wall), "vertical wall"),
            Self::Slopes => (Some(Interior::Slope), "sloped"),
            Self::Interior => (None, "interior"),
        };
        let faces: Vec<_> = result
            .interior
            .iter()
            .filter(|(_, surface)| kind.is_none_or(|wanted| *surface == wanted))
            .map(|(face, _)| *face)
            .collect();
        if faces.is_empty() {
            return Err(format!(
                "No {label} faces to select. Choose another surface or change the openings."
            ));
        }
        Ok(Some(faces))
    }
}

pub struct OpeningFace {
    pub id: FaceId,
    pub normal: glam::DVec3,
    pub center: glam::DVec3,
    pub material: String,
}

pub struct Preview {
    pub document: Document,
    pub result: hollow::Result,
    pub spec: Spec,
    pub token: u64,
    cubemap_bindings: ridge_bindings::Plan,
    ids: Vec<ObjectId>,
    generation: u64,
    revision: u64,
}

#[derive(Default)]
pub struct State {
    pub preview: Option<Preview>,
    serial: u64,
}

fn passages_json(passages: &hollow::Passages) -> Value {
    let fields = |size: hollow::PassageSize| json!({"width": size.width, "height": size.height, "offset": size.offset, "sill": size.sill});
    let mut settings = fields(passages.common);
    settings["overrides"] = Value::Array(
        passages
            .overrides
            .iter()
            .map(|(brushes, size)| {
                let mut entry = fields(*size);
                entry["brushes"] = json!(brushes);
                entry
            })
            .collect(),
    );
    settings
}

pub fn result_json(result: &hollow::Result) -> Value {
    json!({
        "objects": result.objects.iter().copied().map(id_string).collect::<Vec<_>>(),
        "brushes": result.brushes,
        "sources": result.sources,
        "side_mapping": result.side_mapping,
        "cavities": result.cavities.iter().map(|cavity| json!({
            "source": cavity.source, "center": cavity.center.to_array(),
            "mins": cavity.mins.to_array(), "maxs": cavity.maxs.to_array(),
            "openings": cavity.openings.iter().map(|opening| json!({
                "side": opening.side, "center": opening.center.to_array(), "to_brush": opening.to_brush
            })).collect::<Vec<_>>()
        })).collect::<Vec<_>>(),
        "passages": result.passages.iter().map(|passage| json!({
            "faces": passage.faces.map(face_json), "center": passage.center.to_array(),
            "width": passage.width, "height": passage.height
        })).collect::<Vec<_>>()
    })
}

impl Session {
    pub fn hollow_faces(&self) -> Result<Vec<OpeningFace>, String> {
        let selection = self.selected_ids();
        if selection.is_empty() {
            return Ok(Vec::new());
        }
        let ids = hollow::source_ids(&self.document, &selection).map_err(|e| e.to_string())?;
        let mut faces = Vec::new();
        for id in ids {
            let (_, solid) =
                subobject::solid(&self.document, id).map_err(|error| error.to_string())?;
            let shape = subobject::topology(solid).map_err(|error| error.to_string())?;
            for face in &shape.faces {
                let side = solid
                    .sides
                    .iter()
                    .find(|side| side.id == face.side)
                    .unwrap();
                faces.push(OpeningFace {
                    id: FaceId {
                        solid: id,
                        side: side.id,
                    },
                    normal: map_core::Plane::from_points(side.plane.0).unwrap().normal,
                    center: shape.face_center(face),
                    material: side.material.clone(),
                });
            }
        }
        Ok(faces)
    }

    pub fn hollow_report(&self) -> Value {
        let mut report = self.hollow_state();
        match self.hollow_faces() {
            Ok(faces) => report["faces"] = json!(faces.iter().map(|face| json!({"solid":face.id.solid,"side":face.id.side,"normal":face.normal.to_array(),"center":face.center.to_array(),"material":face.material})).collect::<Vec<_>>()),
            Err(error) => report["source_error"] = json!(error),
        }
        report
    }

    pub fn hollow_stamp(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.document_generation,
            self.document.revision(),
            self.scene_serial,
            self.geometry.hollowing.serial
        )
    }

    pub fn hollow_preview(&self) -> Option<&Preview> {
        self.geometry.hollowing.preview.as_ref()
    }

    pub fn clear_hollow_preview(&mut self) {
        if self.geometry.hollowing.preview.take().is_some() {
            self.geometry.hollowing.serial += 1;
            self.scene_serial += 1;
            self.view_serial += 1;
        }
    }

    pub fn add_shared_hollow_openings(
        &self,
        ids: &[ObjectId],
        openings: &mut BTreeSet<FaceId>,
    ) -> Result<(), String> {
        openings.extend(hollow::shared_openings(&self.document, ids).map_err(|e| e.to_string())?);
        Ok(())
    }

    pub fn preview_hollow(
        &mut self,
        ids: &[ObjectId],
        mut spec: Spec,
        open_shared: bool,
        stamp: &str,
    ) -> Result<u64, String> {
        if stamp != self.hollow_stamp() {
            return Err("Map, selection or preview changed; inspect the hollow state again".into());
        }
        if open_shared {
            if spec.passages.is_some() {
                return Err("Choose either full shared faces or connecting passages.".into());
            }
            self.add_shared_hollow_openings(ids, &mut spec.open_faces)?;
        }
        let mut document = self.document.preview_snapshot();
        let result = document
            .edit("preview hollow", |tx| hollow::hollow(tx, ids, &spec))
            .map_err(|error| error.to_string())?;
        let mut cubemap_bindings =
            self.prepare_brush_cubemap_bindings(&mut document, &result.side_mapping)?;
        self.select(ids, SelectMode::Replace)?;
        cubemap_bindings.retain_after_selection(self);
        self.clear_geometry_previews_except(&[previews::Kind::Hollow]);

        self.cancel_area_selection();
        self.clear_volume_selection();

        self.clip_tool = false;
        self.geometry.paint.enabled = false;
        self.spatial.draw_block = false;
        self.geometry.hollowing.serial += 1;
        self.geometry.hollowing.preview = Some(Preview {
            document,
            result,
            cubemap_bindings,
            token: self.geometry.hollowing.serial,
            ids: ids.to_vec(),
            spec,
            generation: self.document_generation,
            revision: self.document.revision(),
        });
        self.scene_serial += 1;
        self.view_serial += 1;
        Ok(self.geometry.hollowing.serial)
    }

    fn checked_hollow(&self, token: u64) -> Result<&Preview, String> {
        let preview = self
            .hollow_preview()
            .filter(|preview| preview.token == token)
            .ok_or("Hollow preview was closed or replaced")?;
        if preview.generation != self.document_generation
            || preview.revision != self.document.revision()
        {
            return Err("Map changed; preview the hollow again".into());
        }
        Ok(preview)
    }

    pub fn commit_hollow(
        &mut self,
        actor: Actor,
        token: u64,
        select: HollowSelection,
    ) -> Result<hollow::Result, String> {
        let preview = self.checked_hollow(token)?;
        let faces = select.faces(&preview.result)?;
        let cubemap_bindings = preview
            .cubemap_bindings
            .checked_mapping(self, &preview.result.side_mapping)?;
        let game = self.game.clone();
        let (ids, spec, expected) = (
            preview.ids.clone(),
            preview.spec.clone(),
            preview.result.clone(),
        );
        let solids = expected
            .brushes
            .iter()
            .map(|id| subobject::solid(&preview.document, *id).map(|(_, solid)| solid.clone()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        self.applied_draft = Some("hollow");
        let result = self.edit(actor, "hollow brushes", |tx| {
            let result = hollow::hollow(tx, &ids, &spec)?;
            if result != expected
                || solids.iter().any(|solid| {
                    subobject::solid(tx.document(), solid.id)
                        .map_or(true, |(_, current)| current != solid)
                })
            {
                return Err(EditError::Invalid(
                    "Brush allocation changed; preview the hollow again".into(),
                ));
            }
            cubemap_bindings.apply_verified(tx, &game)?;
            Ok(result)
        })?;
        if let Some(faces) = faces {
            self.select_faces(&faces, SelectMode::Replace)?;
        } else {
            self.select(&result.objects, SelectMode::Replace)?;
        }
        Ok(result)
    }

    pub fn cancel_hollow(&mut self, token: u64) -> Result<(), String> {
        self.checked_hollow(token)?;
        self.clear_hollow_preview();
        Ok(())
    }

    pub fn look_inside_hollow(
        &mut self,
        token: u64,
        index: usize,
        opening: Option<usize>,
    ) -> Result<(), String> {
        let cavity = self
            .checked_hollow(token)?
            .result
            .cavities
            .get(index)
            .ok_or("Cavity index is outside this preview")?;
        let center = cavity.center.as_vec3();
        let target = match (opening, cavity.openings.as_slice()) {
            (Some(i), entries) => entries
                .get(i)
                .ok_or("Opening index is outside this room")?
                .center
                .as_vec3(),
            (None, [only]) => only.center.as_vec3(),
            (None, _) => center + glam::Vec3::new(1.0, 1.0, -0.2),
        };
        let mut camera = render::Camera::checked_looking_at(center, target)?;
        camera.fov_y_degrees = self.camera.fov_y_degrees;
        self.try_set_camera(camera)?;
        Ok(())
    }

    pub fn hollow_state(&self) -> Value {
        json!({
            "handle": self.hollow_handle(),
            "preview": self.hollow_preview().map(|preview| json!({
                "token": preview.token.to_string(), "generation": preview.generation,
                "revision": preview.revision, "thickness": preview.spec.thickness,
                "outward": preview.spec.outward,
                "open_faces": preview.spec.open_faces.iter().copied().map(face_json).collect::<Vec<_>>(),
                "passages": preview.spec.passages.as_ref().map(passages_json),
                "result": result_json(&preview.result),
                "cubemap_bindings": preview.cubemap_bindings.report()
            })),
            "limits": {"brushes": hollow::MAX_BRUSHES, "walls": hollow::MAX_PARTS,
                "minimum_thickness": 0.125, "maximum_thickness": 4096},
            "stamp": self.hollow_stamp()
        })
    }

    pub(super) fn hollow_handle(&self) -> Value {
        Self::edit_handle(
            "hollow",
            self.geometry
                .hollowing
                .preview
                .as_ref()
                .and_then(|preview| {
                    self.checked_hollow(preview.token)
                        .is_ok()
                        .then_some(preview.token)
                }),
        )
    }
}

impl State {
    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.preview
            .as_ref()
            .map(|preview| serde_json::json!([self.serial, preview.token]))
    }
}
