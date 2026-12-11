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

use super::{SHELL_MATERIAL, TerrainSideAliases};

pub(super) struct Cut<'a> {
    pub solid: &'a Solid,
    face: FaceId,
    plane: Plane,
    source_power: u32,
    layout: Layout,
}

pub(super) struct Pieces {
    pub solids: Vec<u32>,
    pub aliases: TerrainSideAliases,
}

struct Layout {
    power_two: usize,
    power_three: usize,
}

impl Layout {
    fn matches(&self, cut: &clip::TerrainCut) -> bool {
        cut.faces.len() == self.power_two + self.power_three
            && cut.face_powers.len() == cut.faces.len()
            && cut.face_powers.iter().filter(|&&power| power == 2).count() == self.power_two
            && cut.face_powers.iter().filter(|&&power| power == 3).count() == self.power_three
            && cut.vertices == self.power_two * 25 + self.power_three * 81
            && cut.triangles == self.power_two * 32 + self.power_three * 128
    }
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
        if faces.next().is_some() || !(3..=4).contains(&info.power) {
            return Err(unsupported(
                "a cut requires one power-3 or power-4 displacement per brush",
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
            || coordinate <= mins[axis]
            || coordinate >= maxs[axis]
        {
            return Err(unsupported(
                "a cut needs exactly one lateral region boundary crossing the cage and grid",
            ));
        }
        let quarter_width = (base_max[axis] - base_min[axis]) * 0.25;
        let (edge, step) = if sign < 0.0 {
            (base_max[axis], -quarter_width)
        } else {
            (base_min[axis], quarter_width)
        };
        let (power_two, power_three) = match info.power {
            3 if coordinate == edge + 2.0 * step => (2, 0),
            4 if coordinate == edge + 2.0 * step => (0, 2),
            4 if coordinate == edge + step => (4, 0),
            4 if coordinate == edge + 3.0 * step => (4, 2),
            _ => {
                return Err(unsupported(
                    "the crossing boundary must follow the exact grid midpoint or a power-4 quarter line",
                ));
            }
        };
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
            source_power: info.power,
            layout: Layout {
                power_two,
                power_three,
            },
        })
    }

    pub(super) fn diagnostic(&self) -> String {
        if self.source_power == 3 {
            return "Compile region retains two exact power-2 pieces of this power-3 displacement"
                .into();
        }
        let pieces = match (self.layout.power_two, self.layout.power_three) {
            (0, count) => format!("{count} power-3 pieces"),
            (count, 0) => format!("{count} power-2 pieces"),
            (two, three) => format!("{two} power-2 pieces and {three} power-3 pieces"),
        };
        format!("Compile region retains {pieces} of this power-4 displacement")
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
    ) -> Result<Pieces, String> {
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
                "Compile region terrain cut did not produce its exact grid pieces (solid:{})",
                self.solid.id
            )
        };
        let [terrain] = <[_; 1]>::try_from(result.terrain).map_err(|_| unexpected())?;
        let [cut] = <[_; 1]>::try_from(result.cuts).map_err(|_| unexpected())?;
        let [original, pieces @ ..] = terrain.faces.as_slice() else {
            return Err(unexpected());
        };
        if terrain.source != self.face
            || terrain.source_power != self.source_power
            || *original != self.face
            || cut.source != original.solid
            || !cut
                .solids
                .iter()
                .copied()
                .eq(terrain.faces.iter().map(|face| face.solid))
            || result
                .side_mapping
                .get(&self.face.side)
                .is_none_or(|sides| {
                    !sides
                        .iter()
                        .copied()
                        .eq(terrain.faces.iter().map(|face| face.side))
                })
            || pieces
                .iter()
                .any(|piece| piece.side == original.side || piece.solid == original.solid)
            || !self.layout.matches(&terrain)
            || terrain.verified_neighbors != 0
        {
            return Err(unexpected());
        }
        for &face in &terrain.faces {
            control.checkpoint()?;
            validate_piece(document.vmf(), face, bounds, control)?;
        }
        Ok(Pieces {
            solids: cut.solids,
            aliases: TerrainSideAliases {
                original_side: original.side,
                piece_sides: pieces.iter().map(|piece| piece.side).collect(),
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
