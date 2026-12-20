use std::{borrow::Cow, sync::Arc};

use glam::{DAffine3, DVec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use source_formats::model::{AnimationMesh, Vertex};

use super::Instance;

pub(super) struct PreviewPose {
    pub(super) bones: Box<[DAffine3]>,
    vertices: Box<[Vertex]>,
    tangents: Result<Box<[[f32; 4]]>, Cow<'static, str>>,
    bounds: [[f32; 3]; 2],
}

impl Instance {
    pub fn rigid_preview_bone_bounds(
        &self,
        mesh: &AnimationMesh,
        bones: &[DAffine3],
    ) -> Result<Vec<Option<(DVec3, DVec3)>>, String> {
        self.validate_preview_mesh(mesh)?;
        mesh.bone_bounds(
            bones,
            DAffine3::from_rotation_translation(self.rotation, self.origin),
        )
        .map_err(|error| error.to_string())
    }

    pub fn with_rigid_preview_pose(
        &self,
        mesh: &AnimationMesh,
        bones: Box<[DAffine3]>,
    ) -> Result<Self, String> {
        self.validate_preview_mesh(mesh)?;
        let model = &self.asset.model;
        let (vertices, tangents) = mesh
            .deform(&bones, &model.vertices)
            .map_err(|error| error.to_string())?;
        if vertices
            .iter()
            .any(|vertex| self.point(vertex.position).abs().max_element() > SOURCE_COORDINATE_LIMIT)
        {
            return Err("Posed model vertex exceeds Source map coordinates".into());
        }
        let mut low = DVec3::splat(f64::INFINITY);
        let mut high = DVec3::splat(f64::NEG_INFINITY);
        for part in model.parts_for_body(self.body) {
            for &index in &part.indices {
                let point = DVec3::from(vertices[index as usize].position.map(f64::from));
                low = low.min(point);
                high = high.max(point);
            }
        }
        if !low.is_finite() || !high.is_finite() {
            return Err("Animated model needs a finite posed mesh".into());
        }
        let mut posed = self.clone();
        posed.preview_pose = Some(Arc::new(PreviewPose {
            bones,
            vertices,
            tangents: tangents.map_err(Cow::Owned),
            bounds: [low.as_vec3().to_array(), high.as_vec3().to_array()],
        }));
        posed.checked_bounds()
    }

    fn validate_preview_mesh(&self, mesh: &AnimationMesh) -> Result<(), String> {
        if self.scale != 1.0 || mesh.vertex_count() != self.asset.model.vertices.len() {
            return Err("Animated model needs matching vertex weights and modelscale 1".into());
        }
        Ok(())
    }

    pub(crate) fn vertices(&self) -> &[Vertex] {
        self.preview_pose
            .as_ref()
            .map_or(self.asset.model.vertices.as_slice(), |pose| &pose.vertices)
    }

    pub(crate) fn tangents(&self) -> Result<&[[f32; 4]], String> {
        self.preview_pose
            .as_ref()
            .map_or(&self.asset.tangents, |pose| &pose.tangents)
            .as_deref()
            .map_err(ToString::to_string)
    }

    pub(super) fn local_mesh_bounds(&self) -> Option<[[f32; 3]; 2]> {
        if let Some(pose) = &self.preview_pose {
            Some(pose.bounds)
        } else {
            self.asset.model.bounds_for_body(self.body)
        }
    }
}
