use map_core::displacement::{
    MAX_GRID_VERTICES, native,
    neighbors::{self, SurfaceGrid},
    smoothing,
};
use source_formats::bsp::{
    NativeDisplacementProfile, NativeDisplacementRounding, native_alpha_byte,
};

use super::*;

pub(crate) fn paint_byte(index: usize, alpha: f32) -> Result<u8, String> {
    let profile = NativeDisplacementProfile::CssLinux64Build25338318 {
        rounding: NativeDisplacementRounding::NearestEven,
    };
    native_alpha_byte(alpha, profile)
        .map_err(|error| format!("Cannot display terrain blend at vertex {index} ({error})"))
}

pub(super) fn paint_bytes(mesh: &DisplacementMesh) -> Result<[u8; MAX_GRID_VERTICES], String> {
    if mesh.alphas.len() != mesh.positions.len() || mesh.alphas.len() > MAX_GRID_VERTICES {
        return Err("Terrain blend needs one value per grid point".into());
    }
    let mut paint = [0; MAX_GRID_VERTICES];
    for (index, &alpha) in mesh.alphas.iter().enumerate() {
        paint[index] = paint_byte(index, alpha as f32)?;
    }
    Ok(paint)
}

#[derive(Default)]
pub(super) struct Prepared<'a> {
    pub meshes: HashMap<FaceId, Displacement<'a>>,
    pub issues: Vec<TerrainIssue>,
    pub geometries: HashMap<u32, Result<BrushGeometry, String>>,
    pub unshaded: HashMap<FaceId, DisplacementMesh>,
}

impl<'a> Prepared<'a> {
    fn issue(&mut self, face: FaceId, message: String) {
        self.issues.push(TerrainIssue { face, message });
    }

    pub(super) fn apply_overrides(
        &mut self,
        vmf: &Vmf,
        overrides: &'a BTreeMap<FaceId, TerrainNormalOverride>,
    ) -> Result<(), String> {
        if overrides.len() > source_formats::bsp::MAX_DISPLACEMENTS {
            return Err("Terrain overrides exceed the native face limit".into());
        }
        let mut vertices = 0usize;
        let mut triangles = 0usize;
        for replacement in overrides.values() {
            vertices = vertices
                .checked_add(replacement.positions.len())
                .ok_or("Terrain override vertex count overflow")?;
            triangles = triangles
                .checked_add(replacement.triangles.len())
                .ok_or("Terrain override triangle count overflow")?;
            if vertices > crate::references::MAX_VERTICES
                || triangles > 2 * crate::references::MAX_VERTICES
            {
                return Err("Terrain overrides exceed their vertex or triangle limit".into());
            }
        }
        if overrides.is_empty() {
            return Ok(());
        }
        vmf.validate_ids()
            .map_err(|error| format!("Terrain overrides require unique source IDs: {error}"))?;
        let eligible = native::visible_terrain_sources(vmf)
            .filter(|(_, sewn)| *sewn)
            .flat_map(|(solid, _)| {
                solid
                    .sides
                    .iter()
                    .filter(|side| side.displacement.is_some())
                    .map(move |side| FaceId {
                        solid: solid.id,
                        side: side.id,
                    })
            })
            .collect::<BTreeSet<_>>();
        for (face, replacement) in overrides {
            let invalid = |reason: &str| {
                format!(
                    "solid:{} side:{}: terrain override {reason}",
                    face.solid, face.side
                )
            };
            if !eligible.contains(face) {
                return Err(invalid(
                    "requires source-visible world or func_detail terrain",
                ));
            }
            let prepared = self
                .meshes
                .get(face)
                .ok_or_else(|| invalid("has no complete prepared shaded surface"))?;
            if prepared.normals.len() != prepared.mesh.positions.len() {
                return Err(invalid("does not match the prepared vertex count"));
            }
            replacement.validate(&prepared.mesh).map_err(invalid)?;
        }
        for (face, replacement) in overrides {
            let prepared = self
                .meshes
                .get_mut(face)
                .ok_or("Validated terrain override lost its prepared surface")?;
            if let Some(joined) = &replacement.joined {
                prepared.mesh.positions.clone_from(&joined.positions);
                prepared.joined_triangles = Some(&joined.triangles);
            }
            prepared.normals.clone_from(&replacement.normals);
        }
        Ok(())
    }
}

fn valid_normal(normal: Vec3) -> bool {
    let squared = normal.length_squared();
    normal.is_finite() && squared.is_finite() && squared >= 1e-12
}

pub(super) fn prepare(vmf: &Vmf) -> Prepared<'_> {
    let mut prepared = Prepared::default();
    let mut surfaces = map_core::displacement::surface::prepare(vmf);
    let mut world = Vec::new();
    for (solid, sewn) in native::visible_terrain_sources(vmf) {
        let brush = BrushGeometry::from_solid(solid).map_err(|error| error.to_string());
        for (index, side) in solid.sides.iter().enumerate() {
            let Some(info) = &side.displacement else {
                continue;
            };
            let id = FaceId {
                solid: solid.id,
                side: side.id,
            };
            let mesh = match (surfaces.issues.get(&id), surfaces.meshes.remove(&id)) {
                (None, Some(mesh)) => mesh,
                (error, _) => {
                    prepared.issue(
                        id,
                        error
                            .cloned()
                            .unwrap_or_else(|| "Terrain has no prepared native surface".into()),
                    );
                    if let Ok(brush) = &brush
                        && let Ok(face) = native::effective_face(brush, index)
                        && let Ok(mesh) = DisplacementMesh::build(face, info)
                    {
                        prepared.unshaded.insert(id, mesh);
                    }
                    continue;
                }
            };
            let angle = match smoothing::angle(info) {
                Ok(angle) => angle,
                Err(error) => {
                    prepared.issue(id, error);
                    prepared.unshaded.insert(id, mesh);
                    continue;
                }
            };
            if sewn {
                world.push((id, mesh, angle));
            } else {
                let normals = source_formats::bsp::DisplacementInfo {
                    power: info.power as i32,
                    ..Default::default()
                }
                .vertex_normals(
                    &mesh
                        .positions
                        .iter()
                        .map(|point| point.to_array())
                        .collect::<Vec<_>>(),
                );
                match normals {
                    Ok(normals) => {
                        prepared.meshes.insert(id, Displacement::new(mesh, normals));
                    }
                    Err(error) => {
                        prepared.issue(id, error.to_string());
                        prepared.unshaded.insert(id, mesh);
                    }
                }
            }
        }
        prepared.geometries.insert(solid.id, brush);
    }
    let grids = world
        .iter()
        .map(|(_, mesh, _)| SurfaceGrid {
            power: (mesh.size - 1).ilog2(),
            corners: [
                0,
                (mesh.size - 1) * mesh.size,
                mesh.size * mesh.size - 1,
                mesh.size - 1,
            ]
            .map(|index| native::stored_vertex(mesh.base_positions[index])),
            positions: &mesh.positions,
        })
        .collect::<Vec<_>>();
    let angles = world.iter().map(|(_, _, angle)| *angle).collect::<Vec<_>>();
    let faces = world.iter().map(|(face, _, _)| *face).collect::<Vec<_>>();
    let normals = surfaces
        .neighborhood
        .links_for(&faces, &mut |_| Ok(()))
        .and_then(|links| {
            neighbors::vertex_normals_with_corners(
                &grids,
                &links.pairs,
                &links.corners,
                &angles,
                &mut |_| Ok(()),
            )
        });
    match normals {
        Ok(normals) => {
            for ((id, mesh, _), normals) in world.into_iter().zip(normals) {
                prepared.meshes.insert(id, Displacement::new(mesh, normals));
            }
        }
        Err(error) => {
            for (face, mesh, _) in world {
                prepared.issue(face, error.clone());
                prepared.unshaded.insert(face, mesh);
            }
        }
    }
    prepared
}

pub(crate) fn receiver_error(
    mesh: &DisplacementMesh,
    normals: &[[f64; 3]],
    triangles: &[[usize; 3]],
) -> Option<&'static str> {
    if mesh.positions.iter().any(|point| {
        !point.is_finite() || point.abs().max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT
    }) {
        return Some("Terrain authored-light receivers must fit finite Source compile coordinates");
    }
    if normals.len() != mesh.positions.len() {
        return Some("Terrain authored lighting needs complete prepared normals");
    }
    let normals = normals
        .iter()
        .map(|normal| Vec3::from_array(normal.map(|v| v as f32)))
        .collect::<Vec<_>>();
    if normals.iter().any(|normal| !valid_normal(*normal)) {
        return Some("Terrain authored lighting needs finite nonzero packed normals");
    }
    for &triangle in triangles {
        if let Some(reason) = crate::lighting::triangle_error(
            triangle.map(|index| mesh.positions[index].as_vec3()),
            triangle.map(|index| normals[index]),
        ) {
            return Some(reason);
        }
    }
    None
}
