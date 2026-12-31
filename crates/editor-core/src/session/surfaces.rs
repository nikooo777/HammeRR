use super::*;
use map_core::{
    displacement::subdivide,
    surface::{PaintMode, SurfaceSample},
};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy)]
pub enum GroupProjection {
    Face(Option<FaceId>),
    View,
}

pub struct ChainPaint {
    pub changed: usize,
    pub links: Vec<map_core::texture_chain::Link>,
    pub source_in_targets: bool,
}

pub struct TerrainSew {
    pub changed: usize,
    pub pairs: usize,
    pub corner_joins: usize,
    pub vertices: usize,
    pub interpolated_vertices: usize,
}

pub struct TerrainTriangles {
    pub face: FaceId,
    pub triangles: Vec<map_core::displacement::triangles::Triangle>,
}

pub struct TerrainSubdivision {
    pub changed: usize,
    pub shared_edges: usize,
    pub vertices: usize,
    pub work: subdivide::Work,
}

impl TerrainSubdivision {
    pub fn summary(&self) -> String {
        format!(
            "Preview: {} surfaces rounded across {} shared edges; {} samples. Work: {}/{} final quads, {}/{} sample slots. Apply to replace their sculpted positions.",
            self.changed,
            self.shared_edges,
            self.vertices,
            self.work.final_quads,
            subdivide::MAX_FINAL_QUADS,
            self.work.sample_slots,
            subdivide::MAX_SAMPLE_SLOTS,
        )
    }

    pub fn work_json(&self) -> Value {
        json!({
            "sources": self.work.sources.iter().map(|source| json!({
                "solid": source.face.solid,
                "side": source.face.side,
                "cage_cells": source.cage_cells,
                "sample_size": source.sample_size,
                "sample_slots": source.sample_slots,
            })).collect::<Vec<_>>(),
            "stages": self.work.stages.iter().map(|stage| json!({
                "level": stage.level,
                "quads": stage.quads,
                "vertex_bound": stage.vertex_bound,
                "topology_work_bound": stage.topology_work_bound,
            })).collect::<Vec<_>>(),
            "refinement_levels": subdivide::REFINEMENT_LEVELS,
            "seed_quads": self.work.seed_quads,
            "final_quads": self.work.final_quads,
            "sample_slots": self.work.sample_slots,
            "peak_vertices_bound": self.work.peak_vertices_bound,
            "topology_work_bound": self.work.topology_work_bound,
            "limits": {
                "faces": subdivide::MAX_FACES,
                "final_quads": subdivide::MAX_FINAL_QUADS,
                "sample_slots": subdivide::MAX_SAMPLE_SLOTS,
                "vertices": subdivide::MAX_VERTICES,
                "topology_work": subdivide::MAX_TOPOLOGY_WORK,
            },
        })
    }
}

impl TerrainSew {
    pub fn summary(&self) -> String {
        format!(
            "Preview: {} joined borders, {} corner joins across {} surfaces. {} fine border points resampled. Apply to keep this edit.",
            self.pairs, self.corner_joins, self.changed, self.interpolated_vertices
        )
    }
}

impl Session {
    pub fn face_terrain_context_error(&self) -> Option<String> {
        self.geometry
            .face_preview
            .as_ref()
            .and_then(|preview| preview.terrain_context.as_ref())
            .and_then(|context| context.current(self).err())
    }

    pub fn face_terrain_context_state(&self) -> Option<Value> {
        let preview = self.geometry.face_preview.as_ref()?;
        let context = preview.terrain_context.as_ref()?;
        let error = self.face_terrain_context_error();
        let mut state = context.report();
        state["state"] = json!(if error.is_some() { "stale" } else { "ready" });
        state["guard_error"] = json!(error);
        state["token"] = json!(preview.token.to_string());
        Some(state)
    }

    pub fn preflight_face_terrain_context(&mut self) {
        let error = self.face_terrain_context_error();
        if let Some(preview) = &mut self.geometry.face_preview
            && preview.render_error != error
        {
            preview.render_error = error;
            self.scene_serial += 1;
            self.view_serial += 1;
        }
    }

    pub fn verify_face_terrain_context_render(&self) -> Result<(), String> {
        match self.face_terrain_context_error() {
            Some(error) => Err(format!(
                "Terrain subdivision preview unavailable: {error}. Preview again or cancel."
            )),
            None => Ok(()),
        }
    }

    pub(super) fn append_face_terrain_context_diagnostic(&self, mesh: &mut render::SceneMesh) {
        if let Some(preview) = &self.geometry.face_preview
            && let Some(error) = &preview.render_error
            && let Some((face, _)) = preview.edits.first()
        {
            mesh.issues.prepend(render::scene::SceneIssue::Surface {
                face: *face,
                message: format!("Terrain subdivision preview unavailable: {error}. Applied map shown; preview again or cancel."),
            });
        }
    }

    pub fn terrain_triangles(
        &self,
        faces: &[FaceId],
        preview: bool,
    ) -> Result<Vec<TerrainTriangles>, String> {
        let document = if preview {
            self.render_document()
        } else {
            &self.document
        };
        self.terrain_grids(faces, preview)?
            .into_iter()
            .map(|grid| {
                let side = map_core::surface::side(document, grid.face)
                    .ok_or("Terrain face is missing")?;
                let triangles = map_core::displacement::triangles::inspect(
                    side.displacement.as_ref().unwrap(),
                    &grid.mesh,
                )
                .map_err(|error| error.to_string())?;
                Ok(TerrainTriangles {
                    face: grid.face,
                    triangles,
                })
            })
            .collect()
    }

    pub fn preview_terrain_triangle_tags(
        &mut self,
        actor: Actor,
        targets: &[(FaceId, Vec<usize>)],
        settings: map_core::displacement::triangles::Settings,
    ) -> Result<usize, String> {
        let faces = targets.iter().map(|(face, _)| *face).collect::<Vec<_>>();
        self.terrain_grids(&faces, false)?;
        if targets.len()
            != faces
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        {
            return Err("Use one triangle selection per terrain face".into());
        }
        self.preview_or_apply_faces(
            actor,
            targets
                .iter()
                .map(|(face, triangles)| {
                    (
                        *face,
                        SurfaceEdit {
                            terrain: Some(map_core::displacement::Operation::TriangleTags {
                                triangles: triangles.clone(),
                                settings,
                            }),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            true,
        )
    }

    pub fn terrain_grids(
        &self,
        faces: &[FaceId],
        preview: bool,
    ) -> Result<Vec<map_core::displacement::edit::TerrainGrid>, String> {
        if preview {
            self.verify_face_terrain_context_render()?;
        }
        let document = if preview {
            self.render_document()
        } else {
            &self.document
        };
        map_core::displacement::edit::inspect(document, faces).map_err(|error| error.to_string())
    }

    pub(super) fn terrain_surface_grids(
        &self,
        faces: &[FaceId],
        preview: bool,
    ) -> Result<Vec<map_core::displacement::edit::TerrainGrid>, String> {
        let mut grids = self.terrain_grids(faces, preview)?;
        let document = if preview {
            self.render_document()
        } else {
            &self.document
        };
        let surfaces = map_core::displacement::surface::prepare(document.vmf());
        for grid in &mut grids {
            if let Some(error) = surfaces.issues.get(&grid.face) {
                return Err(error.clone());
            }
            if let Some(mesh) = surfaces.get(&grid.face) {
                grid.mesh = mesh.clone();
            }
        }
        Ok(grids)
    }

    pub(super) fn terrain_surface_triangles(
        &self,
        faces: &[FaceId],
        preview: bool,
    ) -> Result<Vec<TerrainTriangles>, String> {
        let mut rows = self.terrain_triangles(faces, preview)?;
        let grids = self.terrain_surface_grids(faces, preview)?;
        for (row, grid) in rows.iter_mut().zip(grids) {
            for triangle in &mut row.triangles {
                triangle.positions = triangle.indices.map(|index| grid.mesh.positions[index]);
                triangle.centroid = triangle.positions.into_iter().sum::<DVec3>() / 3.0;
            }
        }
        Ok(rows)
    }

    pub fn preview_terrain_sew(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        blend: bool,
    ) -> Result<TerrainSew, String> {
        let plan = map_core::displacement::sew::plan(&self.document, faces, blend)
            .map_err(|error| error.to_string())?;
        let edits = plan
            .edits
            .into_iter()
            .map(|(face, info)| {
                (
                    face,
                    SurfaceEdit {
                        terrain: Some(map_core::displacement::Operation::Sewn(Box::new(info))),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let changed = self.preview_or_apply_faces(actor, edits, true)?;
        Ok(TerrainSew {
            changed,
            pairs: plan.pairs,
            corner_joins: plan.corner_joins,
            vertices: plan.vertices,
            interpolated_vertices: plan.interpolated_vertices,
        })
    }

    pub fn preview_terrain_subdivision(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
    ) -> Result<TerrainSubdivision, String> {
        let required = self.document.vmf().entities.iter().any(|entity| {
            !entity.hidden
                && entity
                    .classname()
                    .is_some_and(|class| class.eq_ignore_ascii_case("func_instance"))
        });
        let terrain_context = clipping::context::Context::prepare_required(self, required)?;
        let plan = match &terrain_context {
            Some(context) => subdivide::plan_with_context(&self.document, faces, context.vmf()),
            None => subdivide::plan(&self.document, faces),
        }
        .map_err(|error| error.to_string())?;
        let edits = plan
            .edits
            .into_iter()
            .map(|(face, info)| {
                (
                    face,
                    SurfaceEdit {
                        terrain: Some(map_core::displacement::Operation::Subdivided(Box::new(
                            info,
                        ))),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let changed =
            self.preview_or_apply_faces_with_context(actor, edits, true, terrain_context)?;
        Ok(TerrainSubdivision {
            changed,
            shared_edges: plan.shared_edges,
            vertices: plan.vertices,
            work: plan.work,
        })
    }

    pub fn preview_terrain_resolution(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        power: u32,
    ) -> Result<usize, String> {
        self.preview_terrain_edit(
            actor,
            faces,
            map_core::displacement::Operation::Resolution(power),
        )
    }

    pub fn preview_terrain_edit(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        operation: map_core::displacement::Operation,
    ) -> Result<usize, String> {
        self.terrain_grids(faces, false)?;
        self.edit_faces(
            actor,
            faces,
            SurfaceEdit {
                terrain: Some(operation),
                ..Default::default()
            },
            false,
            true,
        )
    }

    pub fn terrain_creation_faces(
        &self,
        faces: &[FaceId],
    ) -> Result<Vec<map_core::displacement::edit::CreationFace>, String> {
        map_core::displacement::edit::creation_faces(&self.document, faces)
            .map_err(|error| error.to_string())
    }

    pub fn terrain_creation_error(&self) -> Option<String> {
        map_core::displacement::edit::validate(&self.document, &self.selected_faces())
            .err()
            .map(|error| error.to_string())
    }

    pub fn terrain_removal_error(&self) -> Option<String> {
        map_core::displacement::edit::validate_removal(&self.document, &self.selected_faces())
            .err()
            .map(|error| error.to_string())
    }

    pub fn remove_terrain(&mut self, actor: Actor, faces: &[FaceId]) -> Result<usize, String> {
        self.edit(actor, "remove terrain", |tx| {
            map_core::displacement::edit::remove(tx, faces)
        })
    }

    pub fn create_terrain(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        power: u32,
        start_corner: u32,
    ) -> Result<usize, String> {
        self.edit(actor, "create terrain", |tx| {
            map_core::displacement::edit::create(tx, faces, power, start_corner)
        })
    }

    pub fn select_connected_faces(&mut self) -> Result<usize, String> {
        self.committed_selection_ready("selecting connected faces")?;
        let seed = self
            .single_selected_face()
            .ok_or("Select one flat brush face first.")?;
        let working = self
            .display_visibility_filtered()
            .then(|| self.working_evaluation(&self.document));
        let faces = map_core::surface_group::connected_faces(&self.document, seed, |id, side| {
            working.as_ref().is_none_or(|set| set.solids.contains(&id))
                && (self.view.tool_textures
                    || !self.materials.all_tools(&self.game, std::iter::once(side)))
        })
        .map_err(|error| error.to_string())?;
        self.select_faces(&faces, SelectMode::Add)?;
        self.connected_face_seed = Some(seed);
        Ok(faces.len())
    }

    pub fn face_group_reference_index(&self, faces: &[FaceId]) -> usize {
        if let Some(seed) = self.connected_face_seed
            && faces.iter().eq(&self.face_selection)
            && let Some(index) = faces.iter().position(|face| *face == seed)
        {
            return index;
        }
        0
    }

    pub fn project_face_group(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        projection: GroupProjection,
        material: Option<&str>,
        repeats: DVec2,
        preview: bool,
    ) -> Result<usize, String> {
        let faces: Vec<_> = faces
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if faces.is_empty() {
            return Err("Select at least one face".into());
        }
        let material = match material {
            Some(material) => material_search::material_name(material)?,
            None => {
                let mut names = BTreeSet::new();
                for face in &faces {
                    let side =
                        surface::side(&self.document, *face).ok_or("Target face does not exist")?;
                    names.insert(material_search::material_name(&side.material)?);
                }
                if names.len() != 1 {
                    return Err(
                        "Choose one shared material for faces with different materials".into(),
                    );
                }
                names.pop_first().unwrap()
            }
        };
        let texture = self.material_preview(&material)?;
        if texture.missing {
            return Err(format!(
                "Cannot fit {material}: texture dimensions unavailable"
            ));
        }
        let basis = match projection {
            GroupProjection::Face(reference) => map_core::surface_group::Basis::Face(
                reference.unwrap_or_else(|| faces[self.face_group_reference_index(&faces)]),
            ),
            GroupProjection::View => map_core::surface_group::Basis::View {
                right: self.camera().right().as_dvec3(),
                up: self.camera().up().as_dvec3(),
            },
        };
        let mut edits = map_core::surface_group::project(
            &self.document,
            &faces,
            basis,
            [texture.width, texture.height],
            repeats,
        )
        .map_err(|error| error.to_string())?;
        for (_, edit) in &mut edits {
            edit.material = Some(material.clone());
        }
        self.preview_or_apply_faces(actor, edits, preview)
    }

    pub fn surface_view_options(
        &self,
        mode: Option<render::SurfaceView>,
        group: Option<u32>,
    ) -> Result<render::ViewOptions, String> {
        let mut view = self.view();
        if let Some(mode) = mode {
            view.surface = mode;
        }
        if let Some(group) = group {
            if !(1..=32).contains(&group) {
                return Err("Choose a smoothing group from 1 to 32".into());
            }
            view.smoothing_group = group;
        }
        Ok(view)
    }

    pub fn set_surface_view(
        &mut self,
        mode: render::SurfaceView,
        group: u32,
    ) -> Result<(), String> {
        let view = self.surface_view_options(Some(mode), Some(group))?;
        self.set_view(view)?;
        Ok(())
    }

    pub fn sample_face_texture(&mut self, face: FaceId) -> Result<(), String> {
        let sample = surface::sample(&self.document, face).map_err(|error| error.to_string())?;
        if self
            .paint_stroke()
            .is_some_and(|stroke| stroke.texture.is_some())
        {
            self.clear_paint_stroke();
        }
        self.cancel_face_preview();
        self.surface_sample = Some(sample);
        self.view_serial += 1;
        Ok(())
    }

    pub fn surface_sample(&self) -> Option<&SurfaceSample> {
        self.surface_sample.as_ref()
    }

    pub fn propagate_face_texture(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        preview: bool,
    ) -> Result<ChainPaint, String> {
        let sample = self
            .surface_sample
            .as_ref()
            .ok_or("Sample a source face texture first")?;
        let chain = map_core::texture_chain::wrap(&self.document, faces, sample)
            .map_err(|error| error.to_string())?;
        let changed = self.preview_or_apply_faces(actor, chain.edits, preview)?;
        Ok(ChainPaint {
            changed,
            links: chain.links,
            source_in_targets: chain.source_in_targets,
        })
    }

    pub fn paint_face_texture(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        mode: PaintMode,
        preview: bool,
    ) -> Result<usize, String> {
        if faces.is_empty() {
            return Err("select at least one target face".into());
        }
        let sample = self
            .surface_sample
            .as_ref()
            .ok_or("sample a face texture first")?;
        let mut edits = Vec::new();
        for face in faces.iter().copied().collect::<BTreeSet<_>>() {
            let edit = surface::paint_edit(&self.document, face, sample, mode)
                .map_err(|error| error.to_string())?;
            edits.push((face, edit));
        }
        self.preview_or_apply_faces(actor, edits, preview)
    }
}
