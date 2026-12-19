use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, c_void};
use std::io;
use std::path::Path;

use glam::DVec3;
use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};
use source_formats::bsp::{
    CollisionHeader, MAX_COLLISION_BYTES, MAX_PHYSICS_KEY_BYTES, PhysicsCollision, PhysicsModel,
    PhysicsSolid,
};

use super::failure::{Failure, Stage};
use super::{Body, Request, Shape};

#[path = "native_geometry.rs"]
mod geometry;
#[path = "native_mass.rs"]
mod mass;
#[path = "native_polyhedron.rs"]
mod polyhedron;
#[path = "native_soup.rs"]
mod soup;

const GUARD_BYTES: usize = 64;
const GEOMETRY_EPSILON: f64 = 0.02;
const NATIVE_VERTEX_MERGE: f32 = 0.01;
const MIN_PLANE_FACE_WIDTH: f64 = 0.005 / 0.0254;
const MAX_TRIANGLES: i32 = 512;
const MAX_GEOMETRY_WORK: usize = 50_000_000;
type Pointer = *mut c_void;
type Factory = unsafe extern "C" fn(*const c_char, *mut i32) -> Pointer;
type FromPlanes = unsafe extern "C" fn(Pointer, *const f32, i32, f32) -> Pointer;
type SetGameData = unsafe extern "C" fn(Pointer, Pointer, u32);
type Release = unsafe extern "C" fn(Pointer, Pointer);
type Convert = unsafe extern "C" fn(Pointer, *const Pointer, i32) -> Pointer;
type Size = unsafe extern "C" fn(Pointer, Pointer) -> i32;
type Write = unsafe extern "C" fn(Pointer, *mut u8, Pointer, bool) -> i32;
type Unserialize = unsafe extern "C" fn(Pointer, *mut u8, i32, i32) -> Pointer;
type Measure = unsafe extern "C" fn(Pointer, Pointer) -> f32;
type CreateQuery = unsafe extern "C" fn(Pointer, Pointer) -> Pointer;
type Count = unsafe extern "C" fn(Pointer) -> i32;
type TriangleCount = unsafe extern "C" fn(Pointer, i32) -> i32;
type GameData = unsafe extern "C" fn(Pointer, i32) -> u32;
type Vertices = unsafe extern "C" fn(Pointer, i32, i32, *mut Vector);
type Material = unsafe extern "C" fn(Pointer, i32, i32) -> i32;
type SetMaterial = unsafe extern "C" fn(Pointer, i32, i32, i32);
type CreateSoup = unsafe extern "C" fn(Pointer) -> Pointer;
type SoupTriangle =
    unsafe extern "C" fn(Pointer, Pointer, *const Vector, *const Vector, *const Vector, i32);
type ConvertSoup = unsafe extern "C" fn(Pointer, Pointer, bool) -> Pointer;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vector([f32; 3]);

#[derive(Clone, Copy)]
struct Bindings {
    base: usize,
    build: super::LibraryBuild,
}

struct Api {
    pointer: Pointer,
    bindings: Bindings,
    from_planes: FromPlanes,
    from_polyhedron: polyhedron::Constructor,
    set_game_data: SetGameData,
    convex_free: Release,
    convert: Convert,
    soup_create: CreateSoup,
    soup_destroy: Release,
    soup_triangle: SoupTriangle,
    soup_convert: ConvertSoup,
    destroy: Release,
    size: Size,
    write: Write,
    unserialize: Unserialize,
    volume: Measure,
    query: CreateQuery,
    destroy_query: Release,
    _physics: Library,
    _tier0: Library,
}

unsafe fn member<T: Copy>(
    pointer: Pointer,
    bindings: Bindings,
    slot: usize,
    offsets: [usize; 2],
) -> Result<T, String> {
    if size_of::<T>() != size_of::<usize>() || pointer.is_null() {
        return Err("Invalid native physics method binding".into());
    }
    // The verified library owns this instance and its System V vtable.
    let address = unsafe { (*(pointer as *const *const usize)).add(slot).read() };
    let offset = match bindings.build {
        super::LibraryBuild::Css25338318 => offsets[0],
        super::LibraryBuild::Css27426680 => offsets[1],
    };
    if address != bindings.base + offset {
        return Err(format!("Unverified physics method at slot {slot}"));
    }
    Ok(unsafe { std::mem::transmute_copy(&address) })
}

impl Api {
    fn load(directory: &Path) -> Result<Self, String> {
        let path = directory
            .join("vphysics.so")
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let (identity, build) = super::checked_library(&path, &crate::Control::default())?;
        let tier0 =
            unsafe { Library::open(Some(directory.join("libtier0.so")), RTLD_NOW | RTLD_GLOBAL) }
                .map_err(|error| error.to_string())?;
        identity
            .verify_metadata()
            .map_err(|error| error.to_string())?;
        let physics =
            unsafe { Library::open(Some(&path), RTLD_NOW) }.map_err(|error| error.to_string())?;
        identity
            .verify_metadata()
            .map_err(|error| error.to_string())?;
        let factory = unsafe { physics.get::<Factory>(b"CreateInterface\0") }
            .map_err(|error| error.to_string())?;
        let mut status = -1;
        let pointer = unsafe { factory(c"VPhysicsCollision007".as_ptr(), &mut status) };
        if pointer.is_null() || status != 0 {
            return Err("The installed VPhysicsCollision007 interface is unavailable".into());
        }
        let path = path.to_str().ok_or("Physics library path is not UTF-8")?;
        let maps = std::fs::read_to_string("/proc/self/maps").map_err(|error| error.to_string())?;
        let base = maps
            .lines()
            .find_map(|line| {
                if !line.ends_with(path) || line.split_whitespace().nth(2) != Some("00000000") {
                    return None;
                }
                usize::from_str_radix(line.split('-').next()?, 16).ok()
            })
            .ok_or("Cannot verify native physics library mapping")?;
        let bindings = Bindings { base, build };
        Ok(Self {
            pointer,
            bindings,
            from_planes: unsafe { member(pointer, bindings, 3, [0x20d00, 0x248c0])? },
            from_polyhedron: unsafe { member(pointer, bindings, 9, [0x20e00, 0x249b0])? },
            set_game_data: unsafe { member(pointer, bindings, 6, [0x20aa0, 0x24640])? },
            convex_free: unsafe { member(pointer, bindings, 7, [0x20c90, 0x24850])? },
            convert: unsafe { member(pointer, bindings, 15, [0x20980, 0x244e0])? },
            soup_create: unsafe { member(pointer, bindings, 11, [0x23230, 0x272b0])? },
            soup_destroy: unsafe { member(pointer, bindings, 12, [0x22590, 0x26540])? },
            soup_triangle: unsafe { member(pointer, bindings, 13, [0x21830, 0x24ed0])? },
            soup_convert: unsafe { member(pointer, bindings, 14, [0x23c40, 0x27be0])? },
            destroy: unsafe { member(pointer, bindings, 17, [0x227b0, 0x26850])? },
            size: unsafe { member(pointer, bindings, 18, [0x21ce0, 0x25dd0])? },
            write: unsafe { member(pointer, bindings, 19, [0x20a90, 0x24630])? },
            unserialize: unsafe { member(pointer, bindings, 20, [0x23a00, 0x27790])? },
            volume: unsafe { member(pointer, bindings, 21, [0x23f90, 0x27f50])? },
            query: unsafe { member(pointer, bindings, 43, [0x24180, 0x287b0])? },
            destroy_query: unsafe { member(pointer, bindings, 44, [0x22860, 0x267e0])? },
            _physics: physics,
            _tier0: tier0,
        })
    }

    fn convex(&self, shape: &Shape) -> Result<Convex<'_>, Failure> {
        let explicit = requires_explicit_topology(shape);
        let convex = if explicit {
            let (pointer, status) =
                polyhedron::construct(self.from_polyhedron, self.pointer, shape).map_err(
                    |message| Failure::shape(Stage::ConvexConstruction, shape.brush, message),
                )?;
            let convex = Convex { api: self, pointer };
            polyhedron::check_status(status).map_err(|message| {
                Failure::shape(Stage::ConvexConstruction, shape.brush, message)
            })?;
            convex
        } else {
            let pointer = unsafe {
                (self.from_planes)(
                    self.pointer,
                    shape.planes.as_ptr().cast(),
                    shape.planes.len() as i32,
                    NATIVE_VERTEX_MERGE,
                )
            };
            Convex { api: self, pointer }
        };
        if convex.pointer.is_null() {
            return Err(Failure::shape(
                Stage::ConvexConstruction,
                shape.brush,
                if explicit {
                    "Native physics rejected the explicit compact-facet hull"
                } else {
                    "Native physics rejected the plane-cooked convex hull"
                },
            ));
        }
        unsafe {
            (self.set_game_data)(self.pointer, convex.pointer, shape.brush);
        }
        Ok(convex)
    }

    fn body(&self, body: &Body) -> Result<Collide<'_>, Failure> {
        if let Some(mesh) = &body.mesh {
            return self
                .soup(mesh)
                .map_err(|message| Failure::new(Stage::CompoundConstruction, message));
        }
        let mut convexes = body
            .shapes
            .iter()
            .map(|shape| self.convex(shape))
            .collect::<Result<Vec<_>, _>>()?;
        let pointers = convexes
            .iter()
            .map(|convex| convex.pointer)
            .collect::<Vec<_>>();
        // Conversion takes ownership of the convex inputs.
        for convex in &mut convexes {
            convex.pointer = std::ptr::null_mut();
        }
        let pointer =
            unsafe { (self.convert)(self.pointer, pointers.as_ptr(), pointers.len() as i32) };
        if pointer.is_null() {
            return Err(Failure::new(
                Stage::CompoundConstruction,
                "Native physics could not build the compound body",
            ));
        }
        Ok(Collide { api: self, pointer })
    }
}

fn requires_explicit_topology(shape: &Shape) -> bool {
    shape.faces.iter().any(|face| {
        let first = point(Vector(shape.corners[usize::from(face[0])]));
        let mut area = DVec3::ZERO;
        for pair in face[1..].windows(2) {
            let a = point(Vector(shape.corners[usize::from(pair[0])])) - first;
            let b = point(Vector(shape.corners[usize::from(pair[1])])) - first;
            area += a.cross(b);
        }
        let perimeter = face
            .iter()
            .zip(face.iter().cycle().skip(1))
            .map(|(&a, &b)| {
                point(Vector(shape.corners[usize::from(a)]))
                    .distance(point(Vector(shape.corners[usize::from(b)])))
            })
            .sum::<f64>();
        area.length() < MIN_PLANE_FACE_WIDTH * perimeter
    })
}

struct Convex<'a> {
    api: &'a Api,
    pointer: Pointer,
}

impl Drop for Convex<'_> {
    fn drop(&mut self) {
        if !self.pointer.is_null() {
            unsafe {
                (self.api.convex_free)(self.api.pointer, self.pointer);
            }
        }
    }
}

struct Collide<'a> {
    api: &'a Api,
    pointer: Pointer,
}

impl Drop for Collide<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.api.destroy)(self.api.pointer, self.pointer);
        }
    }
}

struct Query<'a> {
    body: &'a Collide<'a>,
    pointer: Pointer,
}

struct QueryMethods {
    count: Count,
    triangles: TriangleCount,
    data: GameData,
    vertices: Vertices,
    get_material: Material,
    set_material: SetMaterial,
}

impl Drop for Query<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.body.api.destroy_query)(self.body.api.pointer, self.pointer);
        }
    }
}

fn point(vector: Vector) -> DVec3 {
    DVec3::from_array(vector.0.map(f64::from))
}

impl Collide<'_> {
    fn open_query(&self) -> Result<(Query<'_>, QueryMethods), String> {
        let pointer = unsafe { (self.api.query)(self.api.pointer, self.pointer) };
        if pointer.is_null() {
            return Err("Native physics query could not be created".into());
        }
        let query = Query {
            body: self,
            pointer,
        };
        let bindings = self.api.bindings;
        let methods = QueryMethods {
            count: unsafe { member(pointer, bindings, 2, [0x20b00, 0x246c0])? },
            triangles: unsafe { member(pointer, bindings, 3, [0x20b10, 0x246d0])? },
            data: unsafe { member(pointer, bindings, 4, [0x20b30, 0x246f0])? },
            vertices: unsafe { member(pointer, bindings, 5, [0x20b50, 0x24710])? },
            get_material: unsafe { member(pointer, bindings, 7, [0x20bf0, 0x247b0])? },
            set_material: unsafe { member(pointer, bindings, 8, [0x20c20, 0x247e0])? },
        };
        Ok((query, methods))
    }

    fn verify(
        &self,
        body: &Body,
        material: i32,
        assign: bool,
        work: &mut usize,
    ) -> Result<f32, Failure> {
        if let Some(mesh) = &body.mesh {
            return self
                .verify_soup(mesh, material, work)
                .map_err(Failure::from);
        }
        let volume = unsafe { (self.api.volume)(self.api.pointer, self.pointer) };
        if !volume.is_finite() || volume <= 0.0 {
            return Err("Native physics body has invalid volume".into());
        }
        let (query, methods) = self.open_query()?;
        let pointer = query.pointer;
        if unsafe { (methods.count)(pointer) } != body.shapes.len() as i32 {
            return Err("Native physics changed the number of convex hulls".into());
        }
        let shapes: BTreeMap<_, _> = body
            .shapes
            .iter()
            .map(|shape| (shape.brush, shape))
            .collect();
        let mut seen = BTreeSet::new();
        for index in 0..body.shapes.len() as i32 {
            let brush = unsafe { (methods.data)(pointer, index) };
            let shape = shapes
                .get(&brush)
                .filter(|_| seen.insert(brush))
                .ok_or("Native physics changed convex brush references")?;
            let triangle_count = unsafe { (methods.triangles)(pointer, index) };
            if !(4..=MAX_TRIANGLES).contains(&triangle_count) {
                return Err(Failure::shape(
                    Stage::GeometryVerification,
                    brush,
                    "Native physics has an invalid convex triangle count",
                ));
            }
            let triangle_work =
                shape.planes.len() * 7 + shape.corners.len() * geometry::DISTANCE_WORK;
            *work = (triangle_count as usize)
                .checked_mul(triangle_work)
                .and_then(|additional| work.checked_add(additional))
                .filter(|&total| total <= MAX_GEOMETRY_WORK)
                .ok_or_else(|| {
                    Failure::shape(
                        Stage::GeometryVerification,
                        brush,
                        "Physics hull verification exceeded its work limit",
                    )
                })?;
            let mut nearest = vec![f64::INFINITY; shape.corners.len()];
            let center = shape
                .corners
                .iter()
                .map(|p| DVec3::from_array(p.map(f64::from)))
                .sum::<DVec3>()
                / shape.corners.len() as f64;
            for triangle in 0..triangle_count {
                let mut corners = [Vector::default(); 3];
                unsafe {
                    (methods.vertices)(pointer, index, triangle, corners.as_mut_ptr());
                }
                let corners = corners.map(point);
                for corner in corners {
                    if !corner.is_finite()
                        || shape.planes.iter().any(|plane| {
                            let normal = DVec3::from_array([
                                plane[0] as f64,
                                plane[1] as f64,
                                plane[2] as f64,
                            ]);
                            normal.dot(corner)
                                > plane[3] as f64 + GEOMETRY_EPSILON * normal.length()
                        })
                    {
                        return Err(Failure::shape(
                            Stage::GeometryVerification,
                            brush,
                            "Native physics expanded the convex beyond its checked hull",
                        ));
                    }
                }
                let surface = geometry::Triangle::new(corners).map_err(|message| {
                    Failure::shape(Stage::GeometryVerification, brush, message)
                })?;
                let mut normal = surface.normal();
                if normal.dot(center - corners[0]) > 0.0 {
                    normal = -normal;
                }
                for (corner, nearest) in shape.corners.iter().zip(&mut nearest) {
                    let distance = surface
                        .distance_squared(DVec3::from_array(corner.map(f64::from)))
                        .map_err(|message| {
                            Failure::shape(Stage::GeometryVerification, brush, message)
                        })?;
                    *nearest = nearest.min(distance);
                }
                let material =
                    triangle_material(shape, corners, normal, material).map_err(|message| {
                        Failure::shape(Stage::GeometryVerification, brush, message)
                    })?;
                if assign {
                    unsafe {
                        (methods.set_material)(pointer, index, triangle, material);
                    }
                }
                if unsafe { (methods.get_material)(pointer, index, triangle) } != material {
                    return Err(Failure::shape(
                        Stage::GeometryVerification,
                        brush,
                        "Native physics did not retain the authored surface mapping",
                    ));
                }
            }
            if nearest
                .iter()
                .any(|&distance| distance > GEOMETRY_EPSILON * GEOMETRY_EPSILON)
            {
                return Err(Failure::shape(
                    Stage::GeometryVerification,
                    brush,
                    "Native physics cropped the convex beyond the geometry tolerance",
                ));
            }
        }
        drop(query);
        Ok(volume)
    }

    fn serialize(&self) -> Result<Vec<u8>, String> {
        let size = unsafe { (self.api.size)(self.api.pointer, self.pointer) };
        if size < 28 || size as usize > MAX_COLLISION_BYTES {
            return Err("Native physics serialization exceeds supported bounds".into());
        }
        let size = size as usize;
        let mut guarded = vec![0xa5; size + 2 * GUARD_BYTES];
        let written = unsafe {
            (self.api.write)(
                self.api.pointer,
                guarded.as_mut_ptr().add(GUARD_BYTES),
                self.pointer,
                false,
            )
        };
        if written != size as i32
            || guarded[..GUARD_BYTES]
                .iter()
                .chain(&guarded[GUARD_BYTES + size..])
                .any(|&byte| byte != 0xa5)
        {
            return Err("Native physics overwrote its serialization bounds".into());
        }
        let data = guarded[GUARD_BYTES..GUARD_BYTES + size].to_vec();
        if !matches!(
            PhysicsSolid::parse(&data)
                .map_err(|error| error.to_string())?
                .header(),
            CollisionHeader::Convex { .. }
        ) {
            return Err("Native physics produced an unexpected VPHY body type".into());
        }
        Ok(data)
    }
}

fn triangle_material(
    shape: &crate::physics::Shape,
    corners: [DVec3; 3],
    normal: DVec3,
    fallback: i32,
) -> Result<i32, String> {
    if shape.materials.is_empty() {
        return Ok(fallback);
    }
    if shape
        .materials
        .iter()
        .all(|&index| index == shape.materials[0])
    {
        return Ok(i32::from(shape.materials[0]));
    }
    let mut best = None;
    for (plane, &material) in shape.planes.iter().zip(&shape.materials) {
        let axis = DVec3::new(plane[0] as f64, plane[1] as f64, plane[2] as f64);
        let alignment = axis.normalize().dot(normal);
        if alignment < 0.99
            || corners.iter().any(|&point| {
                (axis.dot(point) - plane[3] as f64).abs() > GEOMETRY_EPSILON * axis.length()
            })
        {
            continue;
        }
        if best.is_none_or(|(score, _)| alignment > score) {
            best = Some((alignment, material));
        }
    }
    best.map(|(_, material)| i32::from(material))
        .ok_or_else(|| {
            format!(
                "Native physics triangle cannot be matched to brush {} surface properties",
                shape.brush
            )
        })
}

pub(super) fn limits() -> io::Result<()> {
    let memory = libc::rlimit {
        rlim_cur: 24 * 1024 * 1024 * 1024,
        rlim_max: 24 * 1024 * 1024 * 1024,
    };
    let core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { libc::setrlimit(libc::RLIMIT_AS, &memory) } != 0
        || unsafe { libc::setrlimit(libc::RLIMIT_CORE, &core) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn write(request: &Request, directory: &Path, output: &Path) -> Result<(), Failure> {
    limits().map_err(|error| Failure::new(Stage::Library, error.to_string()))?;
    let api = Api::load(directory).map_err(|message| Failure::new(Stage::Library, message))?;
    let mut mass_api = None;
    let mut records = Vec::new();
    let mut work = 0;
    let mut bytes = 16;
    for model in &request.models {
        let mut solids = Vec::new();
        let mut keys = String::new();
        for (index, body) in model.bodies.iter().enumerate() {
            let collide = api
                .body(body)
                .map_err(|failure| failure.context(model.index, index))?;
            let material = if model.index == 0 && body.surface.is_none() {
                1
            } else {
                if mass_api.is_none() {
                    mass_api = Some(mass::MassApi::load(&api, &request.surface_data).map_err(
                        |message| Failure::new(Stage::Keys, message).context(model.index, index),
                    )?);
                }
                0
            };
            let volume = collide
                .verify(body, material, true, &mut work)
                .map_err(|failure| {
                    failure
                        .stage(Stage::GeometryVerification)
                        .context(model.index, index)
                })?;
            let mut solid = collide.serialize().map_err(|message| {
                Failure::new(Stage::Serialization, message).context(model.index, index)
            })?;
            let pointer = unsafe {
                (api.unserialize)(
                    api.pointer,
                    solid.as_mut_ptr(),
                    solid.len() as i32,
                    index as i32,
                )
            };
            if pointer.is_null() {
                return Err(Failure::new(
                    Stage::RoundTripVerification,
                    "Native physics could not reload its checked generated body",
                )
                .context(model.index, index));
            }
            let loaded = Collide { api: &api, pointer };
            loaded
                .verify(body, material, false, &mut work)
                .map_err(|failure| {
                    failure
                        .stage(Stage::RoundTripVerification)
                        .context(model.index, index)
                })?;
            drop(loaded);
            bytes += 4 + solid.len();
            if bytes > source_formats::bsp::MAX_PHYSICS_BYTES {
                return Err(Failure::new(
                    Stage::Output,
                    "Native physics data exceeds its 64 MiB limit",
                ));
            }
            append_body_keys(
                &mut keys,
                index,
                body,
                model.index,
                volume,
                mass_api.as_ref(),
            )
            .map_err(|message| Failure::new(Stage::Keys, message).context(model.index, index))?;
            solids.push(solid);
        }
        if model.index == 0 {
            append_material_keys(&mut keys, &request.materials)
                .map_err(|message| Failure::new(Stage::Keys, message))?;
        }
        keys.push('\0');
        bytes += 16 + keys.len();
        records.push((model.index, solids, keys));
    }
    let models = records
        .iter()
        .map(|(index, solids, keys)| {
            Ok(PhysicsModel {
                index: *index,
                solids: solids
                    .iter()
                    .map(|data| PhysicsSolid::parse(data).map_err(|error| error.to_string()))
                    .collect::<Result<Vec<_>, _>>()?,
                key_data: keys.as_bytes(),
            })
        })
        .collect::<Result<Vec<_>, String>>()
        .map_err(|message| Failure::new(Stage::Output, message))?;
    let data = PhysicsCollision { models }
        .to_bytes(request.model_count)
        .map_err(|error| Failure::new(Stage::Output, error.to_string()))?;
    std::fs::write(output, data).map_err(|error| Failure::new(Stage::Output, error.to_string()))
}

fn append_body_keys(
    keys: &mut String,
    index: usize,
    body: &Body,
    model: usize,
    volume: f32,
    mass_api: Option<&mass::MassApi>,
) -> Result<(), String> {
    if let Some(surface) = body.surface {
        append_keys(keys, &fluid_keys(index, body, surface)?)
    } else if model == 0 {
        append_keys(
            keys,
            &format!(
                "staticsolid {{\n\"index\" \"{index}\"\n\"contents\" \"{}\"\n}}\n",
                body.contents
            ),
        )
    } else {
        let property = body
            .surface_property
            .as_deref()
            .ok_or("Brush-model mass is missing its dominant surface property")?;
        let area = body
            .mass_area
            .ok_or("Brush-model mass is missing its emitted area")?;
        let mass = mass_api
            .ok_or("Brush-model mass surface database is unavailable")?
            .mass(property, volume, area)?;
        append_keys(
            keys,
            &format!(
                "solid {{\n\"index\" \"{index}\"\n\"mass\" \"{mass}\"\n\"surfaceprop\" \"{property}\"\n\"volume\" \"{volume}\"\n}}\n"
            ),
        )
    }
}

fn append_material_keys(keys: &mut String, materials: &[String]) -> Result<(), String> {
    append_keys(keys, "materialtable {\n")?;
    for (index, name) in materials.iter().enumerate() {
        append_keys(keys, &format!("\"{name}\" \"{}\"\n", index + 1))?;
    }
    append_keys(keys, "}\n")
}

fn fluid_keys(index: usize, body: &Body, surface: f32) -> Result<String, String> {
    let property = super::world_keys::fluid_property(body.contents)?;
    let damping = body
        .damping
        .unwrap_or(super::damping::DEFAULT_WATER_DAMPING);
    let damping = if damping == 0.0 { 0.0 } else { damping };
    let [nx, ny, nz] = super::world_keys::FLUID_NORMAL;
    let [x, y, z] = super::current::native(body.current_hu);
    Ok(format!(
        "fluid {{\n\"index\" \"{index}\"\n\"surfaceprop\" \"{property}\"\n\"damping\" \"{damping}\"\n\"contents\" \"{}\"\n\"surfaceplane\" \"{nx} {ny} {nz} {surface}\"\n\"currentvelocity\" \"{x} {y} {z}\"\n}}\n",
        body.contents
    ))
}

fn append_keys(keys: &mut String, text: &str) -> Result<(), String> {
    if keys
        .len()
        .checked_add(text.len())
        .and_then(|bytes| bytes.checked_add(1))
        .is_none_or(|bytes| bytes > MAX_PHYSICS_KEY_BYTES)
    {
        return Err("Native physics keys exceed their 65,535-byte model limit".into());
    }
    keys.push_str(text);
    Ok(())
}
