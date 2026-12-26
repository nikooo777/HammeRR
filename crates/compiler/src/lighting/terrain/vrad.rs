use std::f32::consts::FRAC_1_SQRT_2;

use glam::{DVec3, Mat3, Vec3};
use source_formats::bsp::native_terrain::basis::normalize_terrain_receiver;
use source_formats::bsp::{TexInfo, surf};

use super::super::bump::MAPS;
use super::{Pass, Sample, Target};

const GRID_INSET: f32 = 1.000_001;
const TRIANGLE_EDGE: f32 = 1.001;
const AXIS_ALIGNMENT: f32 = 0.999;
const RECEIVER_WORK: usize = 48;
const BUMP_BASIS: [Vec3; 3] = [
    Vec3::new(0.816_496_6, 0.0, 0.577_350_26),
    Vec3::new(-0.408_248_22, FRAC_1_SQRT_2, 0.577_350_26),
    Vec3::new(-0.408_248_22, -FRAC_1_SQRT_2, 0.577_350_26),
];

pub(super) struct Grid<'a> {
    pub size: usize,
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f64; 3]],
}

pub(super) struct Receiver {
    surface: Vec3,
    visibility_point: Vec3,
    target: Vec3,
    normal: Vec3,
    uv: [f32; 2],
}

fn normalized(v: Vec3) -> Option<Vec3> {
    normalize_terrain_receiver(v.to_array()).map(Vec3::from_array)
}

impl Receiver {
    pub(super) fn sample(&self) -> Sample {
        let point = self.surface.as_dvec3();
        Sample {
            point,
            normal: self.normal.as_dvec3(),
            native: Some(Target {
                uv: self.uv.map(f64::from),
                bias: self.target.as_dvec3() - point,
                visibility_point: self.visibility_point.as_dvec3(),
            }),
        }
    }
}

impl Grid<'_> {
    pub(super) fn receiver(
        &self,
        index: [usize; 2],
        dimensions: [usize; 2],
        face_push: Option<Vec3>,
        consume: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<Receiver, String> {
        consume(RECEIVER_WORK)?;
        let grid = std::array::from_fn(|axis| {
            let step = 1.0 / (dimensions[axis] - usize::from(face_push.is_none())) as f32;
            let offset = if face_push.is_some() { step * 0.5 } else { 0.0 };
            (index[axis] as f32 * step + offset) * (self.size as f32 - GRID_INSET)
        });
        let [x, y] = grid.map(|coord| coord as usize);
        if x + 1 >= self.size || y + 1 >= self.size {
            return Err("VRAD terrain receiver lies outside the displacement grid".into());
        }
        let [u, v] = grid.map(f32::fract);
        let base = y * self.size + x;
        let quad = [base, base + 1, base + self.size, base + self.size + 1];
        let [a, b, c, d] = quad.map(|i| Vec3::from_array(self.positions[i]));
        let odd = base % 2 == 1;
        let (origin, du, dv, s, t) = if odd {
            if u + v >= TRIANGLE_EDGE {
                (d, c - d, b - d, 1.0 - u, 1.0 - v)
            } else {
                (a, b - a, c - a, u, v)
            }
        } else if u < v {
            (c, d - c, a - c, u, 1.0 - v)
        } else {
            (b, a - b, d - b, 1.0 - u, v)
        };
        let surface = origin + du * s + dv * t;
        let cross = if odd { du.cross(dv) } else { dv.cross(du) };
        let push = normalized(cross).ok_or("VRAD terrain receiver has a collapsed triangle")?;
        let visibility_point = surface + push;
        let mut target = visibility_point;
        if let Some(face) = face_push {
            target += face;
        }
        if !surface.is_finite() || !target.is_finite() || surface == target {
            return Err("VRAD terrain receiver has an invalid illumination offset".into());
        }
        let [a, b, c, d] = quad.map(|i| DVec3::from_array(self.normals[i]).as_vec3());
        let blend = |a: Vec3, b: Vec3, fraction: f32| {
            normalized(a * (1.0 - fraction) + b * fraction)
                .ok_or("VRAD terrain receiver has a degenerate interpolated normal")
        };
        let normal = blend(blend(a, b, u)?, blend(c, d, u)?, v)?;
        Ok(Receiver {
            surface,
            visibility_point,
            target,
            normal,
            uv: grid.map(|coord| coord / (self.size - 1) as f32),
        })
    }
}

pub(super) struct Basis {
    face: Vec3,
    texture: [Vec3; 2],
    unit_texture: [Vec3; 2],
    lightmap: Option<[Vec3; 2]>,
}

impl Basis {
    pub(super) fn new(info: &TexInfo, face: Vec3) -> Result<Option<Self>, String> {
        if info.flags & surf::BUMPLIGHT == 0 {
            return Ok(None);
        }
        let axis = |[x, y, z, _]: [f32; 4]| Vec3::new(x, y, z);
        let texture = info.texture_vecs.map(axis);
        let unit = |vector: Vec3| {
            normalized(vector)
                .ok_or("VRAD terrain bump mapping needs finite nonzero texture and lightmap axes")
        };
        let unit_texture = [unit(texture[0])?, unit(texture[1])?];
        let [u, v] = info.lightmap_vecs.map(axis);
        let lightmap = [unit(u)?, unit(v)?];
        let convert = (0..2).any(|i| unit_texture[i].dot(lightmap[i]).abs() < AXIS_ALIGNMENT);
        Ok(Some(Self {
            face,
            texture,
            unit_texture,
            lightmap: convert.then_some(lightmap),
        }))
    }

    pub(super) fn normals(&self, normal: DVec3, pass: Pass) -> Result<[DVec3; MAPS], String> {
        let n = normal.as_vec3();
        let (s, t, flat, smooth) = match pass {
            Pass::Direct => (self.texture[0], self.texture[1], self.face, n),
            Pass::Bounce => {
                let [s, t] = self.unit_texture;
                if let Some([u, v]) = self.lightmap {
                    let light = Mat3::from_cols(u, v, n);
                    let converted = light * n;
                    (light * s, light * t, converted, converted)
                } else {
                    (s, t, n, n)
                }
            }
        };
        let orientation = flat.dot(s.cross(t));
        if !orientation.is_finite() {
            return Err("VRAD terrain bump mapping has a singular receiver projection".into());
        }
        let mut y = normalized(smooth.cross(s))
            .ok_or("VRAD terrain bump mapping has a degenerate bitangent")?;
        let x = normalized(y.cross(smooth))
            .ok_or("VRAD terrain bump mapping has a degenerate tangent")?;
        if orientation < 0.0 {
            y = -y;
        }
        let basis = Mat3::from_cols(x, y, smooth);
        let [a, b, c] = BUMP_BASIS.map(|local| (basis * local).as_dvec3());
        Ok([normal, a, b, c])
    }
}
