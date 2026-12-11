use glam::DVec3;
use map_core::{
    BrushGeometry, Document, ObjectId, Plane,
    clip::{self, Keep},
    compile_region::Bounds,
    displacement::native,
    surface::FaceId,
};
use source_formats::{
    bsp,
    keyvalues::Node,
    vmf::{Solid, Vmf},
};

use crate::Control;

use super::{SHELL_MATERIAL, TerrainSideAlias};

pub(super) struct Cut<'a> {
    pub solid: &'a Solid,
    face: FaceId,
    plane: Plane,
}

pub(super) struct Piece {
    pub solid: u32,
    pub alias: TerrainSideAlias,
}

impl<'a> Cut<'a> {
    pub(super) fn prepare(
        vmf: &Vmf,
        solid: &'a Solid,
        geometry: &BrushGeometry,
        [mins, maxs]: [DVec3; 2],
        bounds: Bounds,
        has_expanded_instances: bool,
        control: &Control,
    ) -> Result<Self, String> {
        let unsupported = |reason: &str| {
            format!(
                "Terrain crosses a compile-region boundary (solid:{}): {reason}. Include the complete base and displaced grid or disable the region",
                solid.id
            )
        };
        control.checkpoint()?;
        if has_expanded_instances || native::visible_terrain_sources(vmf).take(2).count() != 1 {
            return Err(unsupported(
                "a cut requires one visible root-world displacement and no expanded instances",
            ));
        }

        let mut faces = geometry.faces.iter().filter_map(|face| {
            let side = &solid.sides[face.side];
            side.displacement.as_ref().map(|info| (face, side.id, info))
        });
        let Some((face, side, info)) = faces.next() else {
            return Err(unsupported("a cut requires one displacement per brush"));
        };
        if faces.next().is_some() || info.power != 3 {
            return Err(unsupported(
                "a cut requires one power-3 displacement per brush",
            ));
        }
        let (base, mesh) = native::checked_mesh(face, info)?;
        let base_min = base.into_iter().reduce(DVec3::min).unwrap();
        let base_max = base.into_iter().reduce(DVec3::max).unwrap();
        if base_min.z != base_max.z
            || base_min.x >= base_max.x
            || base_min.y >= base_max.y
            || base.iter().any(|point| {
                (point.x != base_min.x && point.x != base_max.x)
                    || (point.y != base_min.y && point.y != base_max.y)
                    || point
                        .to_array()
                        .into_iter()
                        .any(|value| value.fract() != 0.0)
            })
            || mesh
                .positions
                .iter()
                .zip(&mesh.base_positions)
                .any(|(point, base)| point.x != base.x || point.y != base.y)
        {
            return Err(unsupported(
                "a cut requires a horizontal, axis-aligned base rectangle with integral corners and vertical offsets",
            ));
        }

        let planes = (0..3).flat_map(|axis| {
            [
                (
                    axis,
                    -1.0,
                    bounds.mins[axis],
                    mins[axis] < bounds.mins[axis],
                ),
                (axis, 1.0, bounds.maxs[axis], maxs[axis] > bounds.maxs[axis]),
            ]
        });
        let mut crossed = planes.filter(|plane| plane.3);
        let Some((axis, sign, coordinate, _)) = crossed.next() else {
            return Err(unsupported("a cut requires one crossing side boundary"));
        };
        if crossed.next().is_some()
            || axis == 2
            || coordinate != (base_min[axis] + base_max[axis]) * 0.5
            || coordinate <= mins[axis]
            || coordinate >= maxs[axis]
        {
            return Err(unsupported(
                "one lateral region boundary must cross the exact grid midpoint",
            ));
        }
        let mut normal = DVec3::ZERO;
        normal[axis] = sign;
        Ok(Self {
            solid,
            face: FaceId {
                solid: solid.id,
                side,
            },
            plane: Plane {
                normal,
                dist: sign * coordinate,
            },
        })
    }

    pub(super) fn check_side_bindings(
        &self,
        vmf: &Vmf,
        retained: impl Fn(u32) -> bool,
        control: &Control,
    ) -> Result<(), String> {
        let sides = self
            .solid
            .sides
            .iter()
            .map(|side| side.id)
            .collect::<std::collections::BTreeSet<_>>();
        let touches = |list: &str| {
            list.split_whitespace()
                .filter_map(|id| id.parse::<u32>().ok())
                .any(|id| sides.contains(&id))
        };
        for entity in &vmf.entities {
            control.checkpoint()?;
            let classname = entity.classname().unwrap_or("");
            let bound = if classname.eq_ignore_ascii_case("info_overlay_transition") {
                ["sides", "sides2"]
                    .into_iter()
                    .any(|key| entity.properties.get_all(key).any(touches))
                    || nested_children(&entity.extra, "overlaytransition")
                        .flat_map(|nodes| nested_children(nodes, "overlaydata"))
                        .flatten()
                        .filter(|node| node.key.eq_ignore_ascii_case("sides"))
                        .filter_map(Node::as_str)
                        .any(touches)
            } else if classname.eq_ignore_ascii_case("info_overlay")
                || (classname.eq_ignore_ascii_case("env_cubemap") && retained(entity.id))
            {
                entity.properties.get_all("sides").any(touches)
            } else {
                false
            };
            if bound {
                return Err(format!(
                    "Compile region terrain cut cannot remap {classname} side bindings (entity:{}, solid:{})",
                    entity.id, self.solid.id
                ));
            }
        }
        Ok(())
    }

    pub(super) fn apply(
        &self,
        document: &mut Document,
        bounds: Bounds,
        control: &Control,
    ) -> Result<Piece, String> {
        control.checkpoint()?;
        let result = document
            .edit("compile region terrain", |tx| {
                clip::clip(
                    tx,
                    &[ObjectId::Solid(self.solid.id)],
                    self.plane,
                    Keep::Back,
                    Some(SHELL_MATERIAL),
                )
            })
            .map_err(|error| {
                format!(
                    "Compile region terrain cut (solid:{}): {error}",
                    self.solid.id
                )
            })?;
        control.checkpoint()?;
        let unexpected = || {
            format!(
                "Compile region terrain cut needs two exact power-2 pieces (solid:{})",
                self.solid.id
            )
        };
        let [terrain] = result.terrain.as_slice() else {
            return Err(unexpected());
        };
        let [cut] = result.cuts.as_slice() else {
            return Err(unexpected());
        };
        let [original, piece] = terrain.faces.as_slice() else {
            return Err(unexpected());
        };
        if terrain.source != self.face
            || *original != self.face
            || cut.solids != [original.solid, piece.solid]
            || piece.side == original.side
            || piece.solid == original.solid
            || terrain.face_powers != [2, 2]
            || terrain.vertices != 50
            || terrain.triangles != 64
            || terrain.verified_neighbors != 0
        {
            return Err(unexpected());
        }
        validate_piece(document.vmf(), *original, bounds, control)?;
        validate_piece(document.vmf(), *piece, bounds, control)?;
        Ok(Piece {
            solid: piece.solid,
            alias: TerrainSideAlias {
                original_side: original.side,
                piece_side: piece.side,
            },
        })
    }
}

fn nested_children<'a>(nodes: &'a [Node], key: &'a str) -> impl Iterator<Item = &'a [Node]> {
    nodes
        .iter()
        .filter(move |node| node.key.eq_ignore_ascii_case(key))
        .filter_map(Node::children)
}

fn validate_piece(vmf: &Vmf, id: FaceId, bounds: Bounds, control: &Control) -> Result<(), String> {
    let missing = || {
        format!(
            "Compile region terrain cut lost a retained displacement (solid:{}, side:{})",
            id.solid, id.side
        )
    };
    let outside = || {
        format!(
            "Compile region terrain cut leaves a retained cage or grid outside the region (solid:{})",
            id.solid
        )
    };
    let solid = vmf
        .world
        .solids
        .iter()
        .find(|solid| solid.id == id.solid && !solid.hidden)
        .ok_or_else(missing)?;
    let geometry = BrushGeometry::from_solid(solid).map_err(|error| error.to_string())?;
    let (face, info) = geometry
        .faces
        .iter()
        .find_map(|face| {
            let side = &solid.sides[face.side];
            if side.id != id.side {
                return None;
            }
            side.displacement.as_ref().map(|info| (face, info))
        })
        .ok_or_else(missing)?;
    let (base, mesh) = native::checked_mesh(face, info)?;
    if [geometry.mins, geometry.maxs]
        .into_iter()
        .any(|point| !bounds.contains(point) || !bounds.contains(native::stored_vertex(point)))
        || mesh.positions.iter().any(|&point| !bounds.contains(point))
    {
        return Err(outside());
    }

    let data = bsp::Displacements {
        infos: vec![bsp::DisplacementInfo {
            start: native::stored_vertex(mesh.base_positions[0])
                .as_vec3()
                .to_array(),
            power: info.power as i32,
            ..Default::default()
        }],
        vertices: native::vertices(&mesh),
        triangles: Vec::new(),
    };
    let base = base.map(|point| native::stored_vertex(point).as_vec3().to_array());
    let beyond = |point: [f32; 3]| !bounds.contains(DVec3::from_array(point.map(f64::from)));
    if data
        .positions(0, base)
        .map_err(|error| error.to_string())?
        .into_iter()
        .any(beyond)
    {
        return Err(outside());
    }
    for rounding in bsp::NativeDisplacementRounding::ALL {
        control.checkpoint()?;
        let profile = bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding };
        if data
            .native_positions(0, base, profile)
            .map_err(|error| error.to_string())?
            .into_iter()
            .any(beyond)
        {
            return Err(outside());
        }
    }
    Ok(())
}
