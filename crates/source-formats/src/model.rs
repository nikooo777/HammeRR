use std::io;

use crate::mdl::ModelHeader;

mod attachments;
mod bones;
mod collision;
mod events;
mod hardware;

mod physics_rig;
mod portable;
mod reader;
mod rigid_animation;

mod vtx;
mod vvd;

pub use collision::{CollisionContents, ConvexHull};
pub use events::{AnimationResources, animation_resources};
pub use hardware::{
    HardwareCharge, HardwareLayout, HardwareLimits, HardwareSection, MAX_HARDWARE_BYTES,
    MAX_HARDWARE_SECTIONS, MAX_HARDWARE_VERTICES, MAX_HARDWARE_WORK,
};
pub use physics_rig::{MAX_PHY_BYTES, PhysicsJoint, PhysicsPart, PhysicsRig};
pub use portable::{
    MAX_PAIRED_SKIN_SLOTS, MAX_PAIRED_SOURCE_MATERIALS, MAX_PAIRED_SOURCE_SKINS,
    paired_lightmap_mdl, paired_material_name, validate_fixed_static_geometry,
    validate_portable_physics, validate_portable_static, validate_static_surface,
};
pub use rigid_animation::{
    AnimationSampler, MAX_RIGID_ANIMATION_FRAMES, PoseParameter, RigidAnimation, RigidBone,
    TransitionStep,
};
pub use vvd::{AnimationMesh, validate_vvd};

pub fn material_candidates<'a>(
    name: &'a str,
    directories: &'a [String],
) -> impl Iterator<Item = String> + 'a {
    directories.iter().map(move |directory| {
        if directory.is_empty() {
            name.to_owned()
        } else {
            format!("{directory}/{name}")
        }
    })
}

pub const MAX_VERTICES: usize = 1_000_000;
pub const MAX_INDICES: usize = 6_000_000;
const MAX_MATERIALS: usize = 4096;
const TEXTURE_BYTES: usize = 64;
const MAX_SKIN_ENTRIES: usize = 1_000_000;
const MAX_BODY_PARTS: usize = 128;
const MAX_MODELS: usize = 512;
const MAX_MESHES: usize = 4096;
const MAX_LODS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

#[derive(Debug)]
pub struct Part {
    pub material: usize,
    pub indices: Vec<u32>,
}

#[derive(Debug)]
pub struct BodyVariant {
    pub name: String,
    pub parts: std::ops::Range<usize>,
    pub bounds: Option<[[f32; 3]; 2]>,
}

#[derive(Debug)]
pub struct BodyGroup {
    pub name: String,
    pub base: u32,
    pub variants: Vec<BodyVariant>,
}

#[derive(Debug)]
pub struct Attachment {
    pub name: String,
    pub bone: usize,
    pub flags: u32,
    pub transform: glam::DAffine3,
}

impl Attachment {
    pub fn world_aligned(&self) -> bool {
        self.flags & attachments::WORLD_ALIGN != 0
    }
}

const FACING_ATTACHMENT: &str = "forward";

impl Model {
    pub fn reference_facing(&self) -> glam::DQuat {
        if self.header.is_static_prop() {
            return glam::DQuat::IDENTITY;
        }
        self.attachments
            .iter()
            .find(|attachment| attachment.name.eq_ignore_ascii_case(FACING_ATTACHMENT))
            .map(|attachment| attachment.transform.matrix3.x_axis)
            .filter(|forward| forward.truncate().length() > 0.5)
            .map_or(glam::DQuat::IDENTITY, |forward| {
                let quarter = std::f64::consts::FRAC_PI_2;
                let turns = (forward.y.atan2(forward.x) / quarter).round();
                glam::DQuat::from_rotation_z(turns * quarter)
            })
    }
}

impl BodyGroup {
    pub fn selected(&self, body: u32) -> usize {
        if self.variants.len() <= 1 {
            0
        } else {
            (body / self.base) as usize % self.variants.len()
        }
    }
}

#[derive(Debug)]
pub struct Model {
    pub header: ModelHeader,
    pub vertices: Vec<Vertex>,
    pub parts: Vec<Part>,
    pub materials: Vec<String>,
    pub material_directories: Vec<String>,
    pub skins: Vec<Vec<usize>>,
    pub bounds: [[f32; 3]; 2],
    pub body_parts: usize,
    pub reference_bones: usize,
    pub reference_root: Option<(usize, glam::DAffine3)>,
    pub body_groups: Vec<BodyGroup>,
    pub attachments: Vec<Attachment>,
    pub attachment_error: Option<String>,
}

pub type PreviewTangents = Result<Box<[[f32; 4]]>, String>;

struct Mesh {
    material: usize,
    first: usize,
    count: usize,
    lod_counts: [usize; MAX_LODS],
}

struct MeshLayout {
    meshes: Vec<Vec<Vec<Mesh>>>,
    body_groups: Vec<BodyGroup>,
}

struct Parsed {
    model: Model,
    hardware: Option<HardwareLayout>,
    tangents: Option<io::Result<Box<[[f32; 4]]>>>,
}

impl Parsed {
    fn into_preview(self) -> io::Result<(Model, PreviewTangents)> {
        let tangents = self
            .tangents
            .ok_or_else(|| invalid("VVD preview did not collect tangent data"))?
            .map_err(|error| error.to_string());
        Ok((self.model, tangents))
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl Model {
    pub fn parse(mdl: &[u8], vvd: &[u8], vtx: &[u8]) -> io::Result<Self> {
        Self::parse_inner(mdl, vvd, vtx, &mut hardware::Budget::ordinary(), None, None)
            .map(|parsed| parsed.model)
    }

    /// Tangent rows follow the same fixed-up root LOD order as the returned model's vertices.
    pub fn parse_preview(
        mdl: &[u8],
        vvd: &[u8],
        vtx: &[u8],
        physics_pose: Option<(&PhysicsRig, &[glam::DAffine3])>,
        mut load_include: impl FnMut(&str, usize) -> io::Result<Vec<u8>>,
    ) -> io::Result<(Self, PreviewTangents)> {
        Self::parse_inner(
            mdl,
            vvd,
            vtx,
            &mut hardware::Budget::ordinary(),
            Some(&mut load_include),
            physics_pose,
        )?
        .into_preview()
    }

    /// Charges cumulative parsing allocations and work before growth, with zero-charge
    /// cancellation checkpoints. The returned mappings always address fixed-up root LOD 0.
    pub fn parse_with_hardware(
        mdl: &[u8],
        vvd: &[u8],
        vtx: &[u8],
        limits: HardwareLimits,
        charge: &mut impl FnMut(HardwareCharge) -> io::Result<()>,
    ) -> io::Result<(Self, HardwareLayout)> {
        let mut budget = hardware::Budget::hardware(limits, charge)?;
        let parsed = Self::parse_inner(mdl, vvd, vtx, &mut budget, None, None)?;
        Ok((parsed.model, parsed.hardware.unwrap()))
    }

    fn parse_inner(
        mdl: &[u8],
        vvd: &[u8],
        vtx: &[u8],
        budget: &mut hardware::Budget<'_>,
        load_include: Option<&mut attachments::IncludeLoader<'_>>,
        physics_pose: Option<(&PhysicsRig, &[glam::DAffine3])>,
    ) -> io::Result<Parsed> {
        let header = ModelHeader::parse(mdl)?;
        if budget.enabled() && !header.is_static_prop() {
            return Err(invalid("model hardware layout requires a static-prop MDL"));
        }
        let reader = reader::Reader::new(mdl, 248)?;
        reader::Reader::new(vvd, 64)?;
        reader::Reader::new(vtx, 36)?;
        let attachment_count = reader.count(240, attachments::MAX_ATTACHMENTS)?;
        if attachment_count > 0 && budget.enabled() {
            let bone_count = reader.count(156, bones::MAX_BONES)?;
            budget.array::<glam::DAffine3>(bone_count * 5)?;
            budget.array::<usize>(bone_count * 2)?;
            budget.array::<Attachment>(attachment_count)?;
            budget.array::<u8>(attachment_count * reader::MAX_STRING_BYTES)?;
        }
        let preview_tangents = load_include.is_some();
        let includes = preview_tangents && reader.int(336)? != 0;
        let reference = if let Some((rig, model_poses)) = physics_pose {
            let overrides = rig.bone_overrides(header, &reader, model_poses)?;
            Some(bones::reference_with_overrides(&reader, &overrides)?)
        } else {
            (!header.is_static_prop() || attachment_count > 0 || includes)
                .then(|| bones::reference(&reader))
                .transpose()?
        };
        let poses = reference
            .as_ref()
            .map_or(&[][..], |pose| pose.poses.as_slice());
        let mut attachments = attachments::parse(&reader, poses)?;
        let mut attachment_error = None;
        if includes
            && let Some(load) = load_include
            && let Err(error) = attachments::append_included(&reader, poses, load, &mut attachments)
        {
            attachments.truncate(attachment_count);
            attachment_error = Some(format!("Included attachments unavailable: {error}"));
        }
        let (materials, material_directories) = material_names(&reader, mdl.len(), budget)?;
        let skin_refs = reader.count(220, MAX_MATERIALS)?;
        let skin_entries = skin_refs
            .checked_mul(header.skins)
            .filter(|&size| size <= MAX_SKIN_ENTRIES)
            .ok_or_else(|| invalid("MDL skin table exceeds its resource limit"))?;
        let skin_start = reader.count(228, mdl.len())?;
        reader.bytes(skin_start, skin_entries * 2)?;
        budget.array::<Vec<usize>>(header.skins)?;
        budget.array::<usize>(skin_entries)?;
        let mut skins = Vec::with_capacity(header.skins);
        for family in 0..header.skins {
            budget.checkpoint(family)?;
            let mut skin = Vec::with_capacity(skin_refs);
            for index in 0..skin_refs {
                let material =
                    usize::from(reader.short(skin_start + (family * skin_refs + index) * 2)?);
                if material >= materials.len() {
                    return Err(invalid("MDL skin references an unavailable material"));
                }
                skin.push(material);
            }
            skins.push(skin);
        }
        let skinning =
            (!header.is_static_prop()).then(|| reference.as_ref().unwrap().skinning.as_slice());
        let vertex_data = vvd::parse(vvd, header.checksum, skinning, budget, preview_tangents)?;
        let MeshLayout {
            meshes,
            mut body_groups,
        } = Self::mesh_layout(&reader, &vertex_data, skin_refs, budget.enabled(), budget)?;
        let vertices = vertex_data.vertices;
        let root_lod = if budget.enabled() {
            usize::from(reader.byte(377)?)
        } else {
            0
        };
        let geometry = vtx::parse(
            vtx,
            header.checksum,
            vertex_data.lods,
            root_lod,
            &meshes,
            budget,
        )?;
        let parts = geometry.parts;
        let index_count = parts.iter().map(|part| part.indices.len()).sum::<usize>();
        budget.charge(0, index_count * 2)?;
        for (group, ranges) in body_groups.iter_mut().zip(geometry.models) {
            for (variant, range) in group.variants.iter_mut().zip(ranges) {
                variant.parts = range.clone();
                variant.bounds = part_bounds(&vertices, &parts[range], budget)?;
            }
        }
        let mut mins = [f32::INFINITY; 3];
        let mut maxs = [f32::NEG_INFINITY; 3];
        let mut triangles = 0;
        for part in &parts {
            triangles += part.indices.len() / 3;
            for (work, &index) in part.indices.iter().enumerate() {
                budget.checkpoint(work)?;
                validate_normal(&vertices[index as usize], index)?;
                let point = vertices[index as usize].position;
                for axis in 0..3 {
                    mins[axis] = mins[axis].min(point[axis]);
                    maxs[axis] = maxs[axis].max(point[axis]);
                }
            }
        }
        if let Some(layout) = &geometry.hardware {
            for (work, &index) in layout.vertices.iter().enumerate() {
                budget.checkpoint(work)?;
                validate_normal(&vertices[index as usize], index)?;
            }
        }
        if triangles == 0 {
            return Err(invalid("MDL body variants have no displayable triangles"));
        }
        let mut result = Self {
            header,
            vertices,
            parts,
            materials,
            material_directories,
            skins,
            bounds: [mins, maxs],
            body_parts: body_groups.len(),
            reference_bones: skinning.map_or(0, <[_]>::len),
            reference_root: reference.as_ref().and_then(|pose| pose.root),
            body_groups,
            attachments,
            attachment_error,
        };
        result.bounds = result.bounds_for_body(0).unwrap_or(result.bounds);
        Ok(Parsed {
            model: result,
            hardware: geometry.hardware,
            tangents: vertex_data.tangents,
        })
    }

    fn mesh_layout(
        reader: &reader::Reader<'_>,
        vertex_data: &vvd::Vertices,
        skin_refs: usize,
        hardware_order: bool,
        budget: &mut hardware::Budget<'_>,
    ) -> io::Result<MeshLayout> {
        let bodies = reader.table(0, 232, 236, 16, MAX_BODY_PARTS)?;
        budget.array::<Vec<Vec<Mesh>>>(bodies.len)?;
        budget.array::<BodyGroup>(bodies.len)?;
        budget.array::<u8>(bodies.len * reader::MAX_STRING_BYTES)?;
        let mut meshes = Vec::with_capacity(bodies.len);
        let mut body_groups = Vec::with_capacity(bodies.len);
        let mut total_meshes = 0;
        let mut total_models = 0;
        let mut model_vertices = [0usize; MAX_LODS];
        for index in 0..bodies.len {
            budget.checkpoint(index)?;
            let base = bodies.at(index)?;
            let models = reader.table(base, 4, 12, 148, MAX_MODELS)?;
            total_models += models.len;
            if models.len == 0 || total_models > MAX_MODELS {
                return Err(invalid("MDL body variants exceed their resource limit"));
            }
            budget.array::<BodyVariant>(models.len)?;
            budget.array::<Vec<Mesh>>(models.len)?;
            budget.array::<u8>(models.len * 64)?;
            let value_base = reader.count(base + 8, i32::MAX as usize)? as u32;
            if models.len > 1 && value_base == 0 {
                return Err(invalid("MDL bodygroup base must be positive"));
            }
            let mut variants = Vec::with_capacity(models.len);
            let mut body_meshes = Vec::with_capacity(models.len);
            for variant in 0..models.len {
                let model = models.at(variant)?;
                let bytes = reader.bytes(model, 64)?;
                let name = std::str::from_utf8(
                    &bytes[..bytes
                        .iter()
                        .position(|&value| value == 0)
                        .unwrap_or(bytes.len())],
                )
                .map_err(|_| invalid("MDL body variant names must be UTF-8"))?
                .to_owned();
                let count = reader.count(model + 80, MAX_VERTICES)?;
                let byte_offset = reader.count(model + 84, MAX_VERTICES * 48)?;
                if !byte_offset.is_multiple_of(48) {
                    return Err(invalid("MDL model vertex offset is not aligned"));
                }
                let first = byte_offset / 48;
                if first + count > vertex_data.vertices.len() {
                    return Err(invalid("MDL model vertices exceed fixed-up VVD data"));
                }
                if budget.enabled() && first != model_vertices[0] {
                    return Err(invalid(
                        "MDL model vertex offset differs from root-LOD-0 mesh order",
                    ));
                }
                if hardware_order && (reader.int(model + 64)? != 0 || reader.int(model + 100)? != 0)
                {
                    return Err(invalid(
                        "model hardware layout does not support specialized model types or eyes",
                    ));
                }
                let parts = reader.table(model, 72, 76, 116, MAX_MESHES)?;
                total_meshes += parts.len;
                if total_meshes > MAX_MESHES {
                    return Err(invalid("MDL mesh count exceeds its resource limit"));
                }
                budget.array::<Mesh>(parts.len)?;
                let mut model_meshes = Vec::with_capacity(parts.len);
                let mut mesh_vertices = [0usize; MAX_LODS];
                for part in 0..parts.len {
                    let mesh = parts.at(part)?;
                    let material = reader.count(mesh, MAX_MATERIALS)?;
                    if material >= skin_refs {
                        return Err(invalid("MDL mesh material is outside the skin table"));
                    }
                    let offset = reader.count(mesh + 12, count)?;
                    let size = reader.count(mesh + 8, count)?;
                    if offset + size > count {
                        return Err(invalid("MDL mesh vertex range exceeds its model"));
                    }
                    let mut lod_counts = [0usize; MAX_LODS];
                    if hardware_order {
                        if reader.count(mesh + 32, MAX_MESHES)? != total_meshes - parts.len + part {
                            return Err(invalid(
                                "MDL mesh IDs differ from native hardware mesh order",
                            ));
                        }
                        if reader.int(mesh + 16)? != 0 || reader.int(mesh + 24)? != 0 {
                            return Err(invalid(
                                "model hardware layout does not support flexes or specialized materials",
                            ));
                        }
                    }
                    if budget.enabled() {
                        if offset != mesh_vertices[0] {
                            return Err(invalid(
                                "MDL mesh vertex offset differs from root-LOD-0 mesh order",
                            ));
                        }
                        let mut previous = size;
                        for (lod, count) in lod_counts[..vertex_data.lods].iter_mut().enumerate() {
                            let value = reader.count(mesh + 52 + lod * 4, size)?;
                            if value > previous || (lod == 0 && value != size) {
                                return Err(invalid(
                                    "MDL mesh LOD vertex counts do not match its root vertices",
                                ));
                            }
                            *count = value;
                            mesh_vertices[lod] = mesh_vertices[lod]
                                .checked_add(value)
                                .ok_or_else(|| invalid("MDL mesh LOD vertex count overflow"))?;
                            previous = value;
                        }
                    }
                    model_meshes.push(Mesh {
                        material,
                        first: first + offset,
                        count: size,
                        lod_counts,
                    });
                }
                if budget.enabled() {
                    if mesh_vertices[0] != count {
                        return Err(invalid("MDL root mesh vertices do not cover their model"));
                    }
                    for (total, value) in model_vertices.iter_mut().zip(mesh_vertices) {
                        *total = total
                            .checked_add(value)
                            .ok_or_else(|| invalid("MDL model LOD vertex count overflow"))?;
                    }
                }
                body_meshes.push(model_meshes);
                variants.push(BodyVariant {
                    name,
                    parts: 0..0,
                    bounds: None,
                });
            }
            meshes.push(body_meshes);
            body_groups.push(BodyGroup {
                name: reader.string(reader.relative(base, 0)?)?,
                base: value_base,
                variants,
            });
        }
        if budget.enabled() && model_vertices != vertex_data.counts {
            return Err(invalid("MDL mesh LOD vertex totals do not match VVD"));
        }
        Ok(MeshLayout {
            meshes,
            body_groups,
        })
    }

    pub fn static_mesh_points(
        mdl: &[u8],
        vvd: &[u8],
        control: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<(ModelHeader, Vec<Box<[glam::DVec3]>>)> {
        let header = ModelHeader::parse(mdl)?;
        if !header.is_static_prop() {
            return Err(invalid("Static mesh points require a $staticprop MDL"));
        }
        let reader = reader::Reader::new(mdl, 248)?;
        let skin_refs = reader.count(220, MAX_MATERIALS)?;
        let mut check = |_: HardwareCharge| control();
        let mut budget = hardware::Budget::hardware(HardwareLimits::default(), &mut check)?;
        let data = vvd::parse(vvd, header.checksum, None, &mut budget, false)?;
        let layout = Self::mesh_layout(&reader, &data, skin_refs, false, &mut budget)?;
        let mut result = Vec::new();
        for mesh in layout.meshes.into_iter().flatten().flatten() {
            if mesh.count == 0 {
                continue;
            }
            budget.array::<glam::DVec3>(mesh.count)?;
            let mut points = Vec::with_capacity(mesh.count);
            for (index, vertex) in data.vertices[mesh.first..mesh.first + mesh.count]
                .iter()
                .enumerate()
            {
                budget.checkpoint(index)?;
                points.push(glam::DVec3::from_array(vertex.position.map(f64::from)));
            }
            result.push(points.into_boxed_slice());
        }
        if result.is_empty() {
            return Err(invalid("Static model has no mesh vertices"));
        }
        Ok((header, result))
    }

    pub fn parts_for_body(&self, body: u32) -> impl Iterator<Item = &Part> {
        self.indexed_parts_for_body(body).map(|(_, part)| part)
    }

    pub fn indexed_parts_for_body(&self, body: u32) -> impl Iterator<Item = (usize, &Part)> {
        self.parts
            .iter()
            .enumerate()
            .take(if self.body_groups.is_empty() {
                self.parts.len()
            } else {
                0
            })
            .chain(self.body_groups.iter().flat_map(move |group| {
                let range = group.variants[group.selected(body)].parts.clone();
                self.parts[range.clone()]
                    .iter()
                    .enumerate()
                    .map(move |(offset, part)| (range.start + offset, part))
            }))
            .filter(|(_, part)| !part.indices.is_empty())
    }

    pub fn bounds_for_body(&self, body: u32) -> Option<[[f32; 3]; 2]> {
        if self.body_groups.is_empty() {
            return Some(self.bounds);
        }
        self.body_groups
            .iter()
            .filter_map(|group| group.variants[group.selected(body)].bounds)
            .reduce(|a, b| {
                [
                    std::array::from_fn(|axis| a[0][axis].min(b[0][axis])),
                    std::array::from_fn(|axis| a[1][axis].max(b[1][axis])),
                ]
            })
    }

    pub fn set_bodygroup(&self, body: u32, group: usize, variant: usize) -> io::Result<u32> {
        let group = self
            .body_groups
            .get(group)
            .ok_or_else(|| invalid("Bodygroup index is out of range"))?;
        if variant >= group.variants.len() {
            return Err(invalid("Bodygroup variant is out of range"));
        }
        let value = i64::from(body) - (group.selected(body) as i64) * i64::from(group.base)
            + (variant as i64) * i64::from(group.base);
        u32::try_from(value)
            .ok()
            .filter(|&value| value <= i32::MAX as u32)
            .ok_or_else(|| invalid("Bodygroup value must fit a nonnegative native integer"))
    }

    pub fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.vertices.capacity() * std::mem::size_of::<Vertex>()
            + self.parts.capacity() * std::mem::size_of::<Part>()
            + self.attachment_error.as_ref().map_or(0, String::capacity)
            + self.attachments.capacity() * std::mem::size_of::<Attachment>()
            + self
                .attachments
                .iter()
                .map(|attachment| attachment.name.capacity())
                .sum::<usize>()
            + self.body_groups.capacity() * std::mem::size_of::<BodyGroup>()
            + self
                .body_groups
                .iter()
                .map(|group| {
                    group.name.capacity()
                        + group.variants.capacity() * std::mem::size_of::<BodyVariant>()
                        + group
                            .variants
                            .iter()
                            .map(|variant| variant.name.capacity())
                            .sum::<usize>()
                })
                .sum::<usize>()
            + self
                .parts
                .iter()
                .map(|part| part.indices.capacity() * std::mem::size_of::<u32>())
                .sum::<usize>()
            + (self.materials.capacity() + self.material_directories.capacity())
                * std::mem::size_of::<String>()
            + self
                .materials
                .iter()
                .chain(&self.material_directories)
                .map(String::capacity)
                .sum::<usize>()
            + self.skins.capacity() * std::mem::size_of::<Vec<usize>>()
            + self
                .skins
                .iter()
                .map(|skin| skin.capacity() * std::mem::size_of::<usize>())
                .sum::<usize>()
    }
}

fn part_bounds(
    vertices: &[Vertex],
    parts: &[Part],
    budget: &mut hardware::Budget<'_>,
) -> io::Result<Option<[[f32; 3]; 2]>> {
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    let mut present = false;
    for part in parts {
        for (work, &index) in part.indices.iter().enumerate() {
            budget.checkpoint(work)?;
            present = true;
            let point = vertices[index as usize].position;
            for axis in 0..3 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
    }
    Ok(present.then_some([low, high]))
}

fn material_names(
    reader: &reader::Reader<'_>,
    mdl_bytes: usize,
    budget: &mut hardware::Budget<'_>,
) -> io::Result<(Vec<String>, Vec<String>)> {
    let textures = reader.table(0, 204, 208, TEXTURE_BYTES, MAX_MATERIALS)?;
    budget.array::<String>(textures.len)?;
    budget.array::<u8>(textures.len * reader::MAX_STRING_BYTES * 3)?;
    let mut materials = Vec::with_capacity(textures.len);
    for index in 0..textures.len {
        budget.checkpoint(index)?;
        let base = textures.at(index)?;
        let path = reader.string(reader.relative(base, 0)?)?;
        let path = crate::gamefs::asset_relative(&path)?;
        if path.is_empty() {
            return Err(invalid("MDL texture name cannot be empty"));
        }
        materials.push(path);
    }
    let directories = reader.table(0, 212, 216, 4, MAX_MATERIALS)?;
    budget.array::<String>(directories.len)?;
    budget.array::<u8>(directories.len * reader::MAX_STRING_BYTES * 3)?;
    let mut material_directories = Vec::with_capacity(directories.len);
    for index in 0..directories.len {
        material_directories.push(crate::gamefs::asset_relative(
            &reader.string(reader.count(directories.at(index)?, mdl_bytes)?)?,
        )?);
    }
    if material_directories
        .iter()
        .any(|dir| dir == "materials" || dir.starts_with("materials/"))
        || (material_directories.iter().any(String::is_empty)
            && materials.iter().any(|path| path.starts_with("materials/")))
    {
        return Err(invalid("MDL material paths must be relative to materials/"));
    }
    Ok((materials, material_directories))
}

pub fn model_metadata(mdl: &[u8]) -> io::Result<Option<&str>> {
    reader::Reader::new(mdl, 320)?.metadata(256 * 1024)
}

pub struct MaterialResources {
    pub header: ModelHeader,
    pub names: Vec<String>,
    pub directories: Vec<String>,
}

pub fn material_resources(mdl: &[u8]) -> io::Result<MaterialResources> {
    let header = ModelHeader::parse(mdl)?;
    let reader = reader::Reader::new(mdl, 408)?;
    for offset in [336, 352] {
        if reader.int(offset)? != 0 {
            return Err(invalid(
                "Portable sharing cannot resolve included models or external animation blocks",
            ));
        }
    }
    let animation = reader.count(348, mdl.len())?;
    if animation != 0 && !reader.string(animation)?.is_empty() {
        return Err(invalid(
            "Portable sharing cannot resolve an external animation name",
        ));
    }
    let (names, directories) =
        material_names(&reader, mdl.len(), &mut hardware::Budget::ordinary())?;
    Ok(MaterialResources {
        header,
        names,
        directories,
    })
}

pub fn validate_vtx_material_dependencies(data: &[u8], checksum: i32) -> io::Result<()> {
    vtx::validate_material_dependencies(data, checksum)
}

pub fn capture_material_resources(mdl: &[u8]) -> io::Result<MaterialResources> {
    let resources = material_resources(mdl)?;
    let reader = reader::Reader::new(mdl, 408)?;
    let sequences = reader.sequences(events::MAX_LOCAL_SEQUENCES)?;
    for index in 0..sequences.len {
        if reader.int(sequences.at(index)? + 24)? != 0 {
            return Err(invalid(
                "Reflection capture cannot collect resources from local animation events",
            ));
        }
    }
    Ok(resources)
}

pub fn surface_property_name(mdl: &[u8]) -> io::Result<Option<String>> {
    let reader = reader::Reader::new(mdl, 408)?;
    let offset = reader.count(308, mdl.len())?;
    if offset == 0 {
        Ok(None)
    } else {
        reader.string(offset).map(Some)
    }
}

fn validate_normal(vertex: &Vertex, index: u32) -> io::Result<()> {
    let squared = vertex.normal.iter().map(|value| value * value).sum::<f32>();
    if !squared.is_finite() || squared < 1e-12 {
        return Err(invalid(&format!(
            "Referenced model vertex {index} needs a finite nonzero normal"
        )));
    }
    Ok(())
}
