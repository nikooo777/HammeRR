use glam::{DVec2, DVec3};
use map_core::{
    primitive::Axis,
    query::{self, Ray, SurfaceHit},
    surface::FaceId,
};
use render::Camera;

use super::{Pointer, Session};

const CORNER_MARK: f64 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawingPlane {
    pub axis: Axis,
    pub position: f64,
    pub outward: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlaySpot {
    pub face: FaceId,
    pub point: DVec3,
}

fn rounded(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0 + 0.0
}

fn dominant_axis(normal: DVec3) -> (Axis, f64) {
    let size = normal.abs();
    let (axis, component) = if size.z >= size.x && size.z >= size.y {
        (Axis::Z, normal.z)
    } else if size.y >= size.x {
        (Axis::Y, normal.y)
    } else {
        (Axis::X, normal.x)
    };
    (axis, component.signum())
}

impl Session {
    pub fn set_polygon_outline(&mut self, corners: Vec<DVec3>) {
        self.set_marks(corners, true);
    }

    pub fn set_marked_points(&mut self, points: Vec<DVec3>) {
        self.set_marks(points, false);
    }

    fn set_marks(&mut self, points: Vec<DVec3>, closed: bool) {
        if self.polygon_outline != points || self.polygon_outline_closed != closed {
            self.polygon_outline = points;
            self.polygon_outline_closed = closed;
            self.scene_serial += 1;
            self.view_serial += 1;
        }
    }

    pub fn polygon_drawing_plane(
        &mut self,
        camera: Camera,
        pointer: Pointer,
    ) -> Result<DrawingPlane, String> {
        self.plane_under(camera, pointer, |session, ray| {
            session.surface_behind_triggers(&[], ray, true)
        })
    }

    pub fn measuring_plane(
        &mut self,
        camera: Camera,
        pointer: Pointer,
    ) -> Result<DrawingPlane, String> {
        self.plane_under(camera, pointer, Self::visible_surface)
    }

    fn plane_under(
        &mut self,
        camera: Camera,
        pointer: Pointer,
        surface: impl FnOnce(&mut Self, Ray) -> Result<SurfaceHit, String>,
    ) -> Result<DrawingPlane, String> {
        let elevation = self.spatial.elevation;
        if let Some((_, _, normal)) = camera.projection.axes() {
            return Ok(DrawingPlane {
                axis: [Axis::X, Axis::Y, Axis::Z][normal],
                position: elevation,
                outward: 1.0,
            });
        }
        let ray = self.pointer_ray(camera, pointer)?;
        let Ok(surface) = surface(self, ray) else {
            return Ok(DrawingPlane {
                axis: Axis::Z,
                position: elevation,
                outward: 1.0,
            });
        };
        let (axis, outward) = dominant_axis(surface.normal);
        Ok(DrawingPlane {
            axis,
            position: rounded(surface.hit.point[axis.indices()[2]]),
            outward,
        })
    }

    pub fn polygon_corner_at(
        &self,
        camera: Camera,
        pointer: Pointer,
        axis: Axis,
        position: f64,
    ) -> Result<DVec2, String> {
        let ray = self.pointer_ray(camera, pointer)?;
        let [u, v, w] = axis.indices();
        let distance = (position - ray.origin[w]) / ray.direction[w];
        if !distance.is_finite() || distance <= 0.0 {
            return Err("The drawing plane is not visible there. Click closer to the first corner, or use a view that faces it.".into());
        }
        let point = self
            .spatial
            .snap_point(ray.origin + ray.direction * distance);
        Ok(DVec2::new(point[u], point[v]))
    }

    pub fn overlay_spot(
        &mut self,
        camera: Camera,
        pointer: Pointer,
    ) -> Result<OverlaySpot, String> {
        let ray = self.pointer_ray(camera, pointer)?;
        let surface = self
            .surface_behind_triggers(&[], ray, true)
            .map_err(|_| "Click a brush or terrain surface.")?;
        let (Some(solid), Some(side)) = (surface.hit.solid, surface.hit.side) else {
            return Err("Overlays go on brushes and terrain, not on models.".into());
        };
        let (axis, _) = dominant_axis(surface.normal);
        let normal_index = axis.indices()[2];
        let mut point = surface.hit.point;
        if surface.normal[normal_index].abs() > 1.0 - 1e-6 {
            point = self.spatial.snap_point(point);
            point[normal_index] = surface.hit.point[normal_index];
        }
        Ok(OverlaySpot {
            face: FaceId { solid, side },
            point,
        })
    }

    fn pointer_ray(&self, camera: Camera, pointer: Pointer) -> Result<query::Ray, String> {
        pointer.validate()?;
        let ndc = pointer.ndc();
        let (origin, direction) = camera.ray(
            ndc.x as f32,
            ndc.y as f32,
            pointer.size.0 as f32 / pointer.size.1 as f32,
        );
        Ok(query::Ray {
            origin: origin.as_dvec3(),
            direction: direction.as_dvec3(),
        })
    }

    pub(super) fn append_polygon_outline(&self, mesh: &mut render::SceneMesh) {
        let corners = &self.polygon_outline;
        let marks = corners.iter().flat_map(|corner| {
            DVec3::AXES.map(|axis| [*corner - axis * CORNER_MARK, *corner + axis * CORNER_MARK])
        });
        let edges = corners.windows(2).map(|pair| [pair[0], pair[1]]);
        let closing = (self.polygon_outline_closed && corners.len() > 2)
            .then(|| [corners[corners.len() - 1], corners[0]]);
        for point in marks.chain(edges).chain(closing).flatten() {
            mesh.lines.push(render::scene::LineVertex {
                position: point.as_vec3().to_array(),
                color: [255, 190, 65, 255],
            });
        }
    }
}
