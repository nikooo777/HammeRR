use std::{borrow::Cow, sync::Arc};

use glam::{DAffine3, DMat3, DVec3};
use source_formats::model::Vertex;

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
        vertex_bones: &[u8],
        bones: &[DAffine3],
    ) -> Result<Vec<Option<(DVec3, DVec3)>>, String> {
        self.validate_preview_bones(vertex_bones, bones)?;
        let mut bounds = vec![None::<(DVec3, DVec3)>; bones.len()];
        for (vertex, &bone) in self.asset.model.vertices.iter().zip(vertex_bones) {
            let bone = usize::from(bone);
            let point = bones[bone].transform_point3(DVec3::from(vertex.position.map(f64::from)));
            let point = self.origin + self.rotation * point;
            let (low, high) = bounds[bone].get_or_insert((point, point));
            *low = low.min(point);
            *high = high.max(point);
        }
        Ok(bounds)
    }

    pub fn with_rigid_preview_pose(
        &self,
        vertex_bones: &[u8],
        bones: Box<[DAffine3]>,
    ) -> Result<Self, String> {
        self.validate_preview_bones(vertex_bones, &bones)?;
        let model = &self.asset.model;
        let vertices: Box<[Vertex]> = model
            .vertices
            .iter()
            .zip(vertex_bones)
            .map(|(vertex, &bone)| {
                let delta = bones[usize::from(bone)];
                let position = delta.transform_point3(DVec3::from(vertex.position.map(f64::from)));
                let normal = delta.transform_vector3(DVec3::from(vertex.normal.map(f64::from)));
                Vertex {
                    position: position.as_vec3().to_array(),
                    normal: normal.as_vec3().to_array(),
                    uv: vertex.uv,
                }
            })
            .collect::<Box<_>>();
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
        let tangents = self
            .asset
            .tangents
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|tangents| {
                if tangents.len() != vertices.len() {
                    return Err("Animated model needs complete stored tangents".into());
                }
                Ok(tangents
                    .iter()
                    .zip(vertex_bones)
                    .map(|(&[x, y, z, handedness], &bone)| {
                        let tangent = bones[usize::from(bone)]
                            .transform_vector3(DVec3::new(f64::from(x), f64::from(y), f64::from(z)))
                            .as_vec3();
                        [tangent.x, tangent.y, tangent.z, handedness]
                    })
                    .collect())
            });
        let mut posed = self.clone();
        posed.preview_pose = Some(Arc::new(PreviewPose {
            bones,
            vertices,
            tangents,
            bounds: [low.as_vec3().to_array(), high.as_vec3().to_array()],
        }));
        Ok(posed)
    }

    fn validate_preview_bones(
        &self,
        vertex_bones: &[u8],
        bones: &[DAffine3],
    ) -> Result<(), String> {
        if self.scale != 1.0 || vertex_bones.len() != self.asset.model.vertices.len() {
            return Err("Animated model needs matching vertex weights and modelscale 1".into());
        }
        if vertex_bones
            .iter()
            .any(|&bone| usize::from(bone) >= bones.len())
            || bones.iter().any(|bone| {
                let basis = bone.matrix3;
                !bone.is_finite()
                    || !(basis.transpose() * basis).abs_diff_eq(DMat3::IDENTITY, 0.001)
                    || (basis.determinant() - 1.0).abs() > 0.001
            })
        {
            return Err(
                "Animated model needs finite rigid transforms for all assigned bones".into(),
            );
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
