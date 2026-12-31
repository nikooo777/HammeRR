use glam::{DVec3, Vec3};
use source_formats::{
    bsp,
    vmf::{DispInfo, Solid, Vmf},
};

use super::{ALLOWED_VERTEX_MASK_WORDS, DisplacementMesh, MAX_GRID_VERTICES};
use crate::{BrushGeometry, brush::Face, checks::SOURCE_COORDINATE_LIMIT};

const VERTEX_PRECISION: f64 = 10_000.0;
pub const GEOMETRY_EPSILON: f64 = 0.02;

pub fn validate_allowed_vertex_cache(info: &DispInfo) -> Result<(), String> {
    if info
        .allowed_verts
        .as_ref()
        .is_some_and(|cache| cache.len() != ALLOWED_VERTEX_MASK_WORDS)
    {
        return Err(format!(
            "Terrain allowed-vertex cache must contain {ALLOWED_VERTEX_MASK_WORDS} words"
        ));
    }
    Ok(())
}

pub fn reset_allowed_vertex_cache(info: &mut DispInfo) -> Result<(), String> {
    validate_allowed_vertex_cache(info)?;
    if let Some(cache) = &mut info.allowed_verts {
        cache.fill(-1);
    }
    Ok(())
}

pub fn display_paint_byte(index: usize, alpha: f32) -> Result<u8, String> {
    let profile = bsp::NativeDisplacementProfile::CssLinux64Build25338318 {
        rounding: bsp::NativeDisplacementRounding::NearestEven,
    };
    bsp::native_alpha_byte(alpha, profile)
        .map_err(|error| format!("Cannot display terrain blend at vertex {index} ({error})"))
}

pub fn display_paint_bytes(mesh: &DisplacementMesh) -> Result<[u8; MAX_GRID_VERTICES], String> {
    if mesh.alphas.len() != mesh.positions.len() || mesh.alphas.len() > MAX_GRID_VERTICES {
        return Err("Terrain blend needs one value per grid point".into());
    }
    let mut paint = [0; MAX_GRID_VERTICES];
    for (index, &alpha) in mesh.alphas.iter().enumerate() {
        paint[index] = display_paint_byte(index, alpha as f32)?;
    }
    Ok(paint)
}

pub fn secondary_alpha_class(values: [f32; 3]) -> Result<bool, String> {
    if values.iter().any(|value| !value.is_finite()) {
        return Err("Terrain collision alpha must remain finite".into());
    }
    let [rounding, classes @ ..] = bsp::NativeDisplacementRounding::ALL;
    let expected = bsp::native_alpha_secondary(
        values,
        bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding },
    )
    .map_err(|error| error.to_string())?;
    for rounding in classes {
        let actual = bsp::native_alpha_secondary(
            values,
            bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding },
        )
        .map_err(|error| error.to_string())?;
        if actual != expected {
            return Err(
                "Terrain collision-material alpha classification differs across native rounding profiles"
                    .into(),
            );
        }
    }
    Ok(expected)
}

pub fn visible_terrain_sources(vmf: &Vmf) -> impl Iterator<Item = (&Solid, bool)> {
    vmf.world
        .solids
        .iter()
        .filter(|solid| !solid.hidden)
        .map(|solid| (solid, true))
        .chain(
            vmf.entities
                .iter()
                .filter(|entity| !entity.hidden)
                .flat_map(|entity| {
                    let detail = crate::brush::is_detail(entity);
                    entity
                        .solids
                        .iter()
                        .filter(|solid| !solid.hidden)
                        .map(move |solid| (solid, detail))
                }),
        )
        .filter(|(solid, _)| solid.sides.iter().any(|side| side.displacement.is_some()))
}

pub fn terrain_source_is_visible(vmf: &Vmf, id: u32) -> bool {
    visible_terrain_sources(vmf).any(|(solid, _)| solid.id == id)
}

pub fn effective_face(geometry: &BrushGeometry, side: usize) -> Result<&Face, &'static str> {
    geometry
        .faces
        .iter()
        .find(|face| face.side == side)
        .ok_or("Displacement has no effective base face")
}

pub fn vertex_key(point: DVec3) -> [i64; 3] {
    (point * VERTEX_PRECISION).round().as_i64vec3().to_array()
}

pub fn vertex_position(key: [i64; 3]) -> [f32; 3] {
    key.map(|value| (value as f64 / VERTEX_PRECISION) as f32)
}

pub fn stored_vertex(point: DVec3) -> DVec3 {
    DVec3::from_array(vertex_position(vertex_key(point)).map(f64::from))
}

pub fn stored_base_bounds(face: &Face) -> Result<[Vec3; 2], String> {
    if face.vertices.is_empty() || face.vertices.iter().any(|point| !point.is_finite()) {
        return Err("Native terrain BASE bounds require finite face vertices".into());
    }
    let points = face
        .vertices
        .iter()
        .map(|&point| stored_vertex(point).as_vec3())
        .collect::<Vec<_>>();
    Ok(super::neighbors::native_bounds(&points))
}

pub fn stored_base_corners(mesh: &DisplacementMesh) -> [DVec3; 4] {
    let last = mesh.size - 1;
    [0, last * mesh.size, mesh.size * mesh.size - 1, last]
        .map(|index| stored_vertex(mesh.base_positions[index]))
}

pub fn stored_mesh(face: &Face, disp: &DispInfo) -> Result<DisplacementMesh, String> {
    let mut mesh = DisplacementMesh::build(face, disp).map_err(|error| error.to_string())?;
    let base = face
        .vertices
        .as_slice()
        .try_into()
        .map_err(|_| "Native terrain needs a quad base face")?;
    let info = bsp::DisplacementInfo {
        start: stored_vertex(mesh.base_positions[0]).as_vec3().to_array(),
        power: disp.power as i32,
        ..Default::default()
    };
    mesh.positions = positions(base, info, vertices(&mesh))?
        .into_iter()
        .map(|point| DVec3::from_array(point.map(f64::from)))
        .collect();
    Ok(mesh)
}

pub(crate) fn validate_start(face: &Face, disp: &DispInfo) -> Result<(), String> {
    if !disp.start_position.is_finite() {
        return Err("Displacement start position must be finite".into());
    }
    let distance = face
        .vertices
        .iter()
        .map(|point| point.distance(disp.start_position))
        .fold(f64::INFINITY, f64::min);
    if distance > GEOMETRY_EPSILON {
        return Err(format!(
            "Displacement start position is {distance} units from the nearest base corner. Compilation requires a distance of at most {GEOMETRY_EPSILON} units."
        ));
    }
    Ok(())
}

pub fn checked_mesh(
    face: &Face,
    disp: &DispInfo,
) -> Result<([DVec3; 4], DisplacementMesh), String> {
    if disp.flags.unwrap_or(0) & !14 != 0 {
        return Err("Bumped/unknown displacement flags are not supported yet".into());
    }
    let base: [DVec3; 4] = face
        .vertices
        .as_slice()
        .try_into()
        .map_err(|_| "Displacements need a convex quad base face")?;
    validate_start(face, disp)?;
    let mesh = DisplacementMesh::build(face, disp).map_err(|error| error.to_string())?;
    if mesh
        .positions
        .iter()
        .any(|point| !point.is_finite() || point.abs().max_element() > SOURCE_COORDINATE_LIMIT)
    {
        return Err("Displacement positions must fit Source compile bounds".into());
    }
    if mesh.triangles().any(|[a, b, c]| {
        (mesh.positions[b] - mesh.positions[a])
            .cross(mesh.positions[c] - mesh.positions[a])
            .length_squared()
            < 1e-12
    }) {
        return Err("Displacement contains collapsed triangles".into());
    }
    Ok((base, mesh))
}

pub fn validate_material(draws: bool, material_contents: i32, surface: i32) -> Result<(), String> {
    if !draws
        || material_contents & !bsp::contents::DETAIL != bsp::contents::SOLID
        || surface & (bsp::surf::SKY | bsp::surf::SKY2D | bsp::surf::WARP) != 0
    {
        return Err("Displacements currently require a visible ordinary solid material".into());
    }
    Ok(())
}

pub(super) fn offset_vertex(direction: [f32; 3], alpha: f32) -> bsp::DisplacementVertex {
    bsp::DisplacementVertex {
        direction,
        distance: 1.0,
        alpha,
    }
}

pub fn vertices(mesh: &DisplacementMesh) -> Vec<bsp::DisplacementVertex> {
    mesh.positions
        .iter()
        .zip(&mesh.base_positions)
        .zip(&mesh.alphas)
        .map(|((&point, &base), &alpha)| {
            let offset = point - base;
            if offset
                .to_array()
                .iter()
                .filter(|value| **value != 0.0)
                .count()
                > 1
            {
                return offset_vertex(offset.as_vec3().to_array(), alpha as f32);
            }
            let distance = offset.length();
            bsp::DisplacementVertex {
                direction: if distance == 0.0 {
                    [0.0; 3]
                } else {
                    (offset / distance).as_vec3().to_array()
                },
                distance: distance as f32,
                alpha: alpha as f32,
            }
        })
        .collect()
}

pub fn positions(
    base: [DVec3; 4],
    info: bsp::DisplacementInfo,
    vertices: Vec<bsp::DisplacementVertex>,
) -> Result<Vec<[f32; 3]>, String> {
    let data = bsp::Displacements {
        infos: vec![info],
        vertices,
        triangles: Vec::new(),
    };
    data.positions(
        0,
        base.map(|point| stored_vertex(point).as_vec3().to_array()),
    )
    .map_err(|error| error.to_string())
}
