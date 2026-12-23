use glam::DVec3;
use source_formats::bsp::{Bsp, Face, Lighting, LightingKind, RgbExp32, TexInfo};

use super::Occluder;
use super::bake::{Budget, OriginContext, Plan, Share};
use super::shadows::ShadowIndex;
use crate::SkyQuality;
use crate::map::Map;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

const LIGHTMAP_SCALE: f64 = 255.0;
const GOLDEN_ANGLE: f64 = 2.399_963_229_728_653;

pub(super) struct Context<'a> {
    pub instances: &'a crate::instances::Prepared<'a>,
    pub report: &'a mut crate::Report,
    pub brush_textures: Option<&'a super::brush_alpha::Prepared>,
    pub face_sources: &'a [std::sync::Arc<[u32]>],
    pub kind: LightingKind,
    pub map: &'a Map<'a>,
    pub plans: &'a [Plan],
    pub model_scopes: &'a [super::models::Scope],
    pub faces: &'a mut [Face],
    pub infos: &'a [TexInfo],
    pub prop_shadows: &'a ShadowIndex<super::props::PropTriangle>,
    pub prop_sources: Option<&'a super::prop_vertices::SourceSnapshot>,
    pub shadows: &'a ShadowIndex<Occluder>,
    pub terrain: &'a ShadowIndex<super::terrain_shadows::TerrainTriangle>,
    pub model_shadows: &'a [Option<ShadowIndex<Occluder>>],
    pub quality: SkyQuality,
    pub measured_sources: bool,
}

pub(super) struct Stats {
    pub rays: usize,
    pub samples: usize,
    pub model_faces: usize,
    pub model_samples: usize,
}

pub(super) fn directions(count: usize) -> Vec<DVec3> {
    (0..count)
        .map(|index| {
            let fraction = (index as f64 + 0.5) / count as f64;
            let angle = index as f64 * GOLDEN_ANGLE;
            let radius = fraction.sqrt();
            DVec3::new(
                radius * angle.cos(),
                radius * angle.sin(),
                (1.0 - fraction).sqrt(),
            )
        })
        .collect()
}

pub(super) fn gather(
    normal: DVec3,
    directions: &[DVec3],
    sample: &mut impl FnMut(DVec3) -> Result<DVec3, String>,
) -> Result<DVec3, String> {
    let normal = normal
        .try_normalize()
        .ok_or("Bounce receiver needs a finite nonzero normal")?;
    let reference = if normal.z.abs() < 0.999 {
        DVec3::Z
    } else {
        DVec3::Y
    };
    let tangent = reference.cross(normal).normalize();
    let bitangent = normal.cross(tangent);
    let mut total = DVec3::ZERO;
    for direction in directions {
        total += sample(tangent * direction.x + bitangent * direction.y + normal * direction.z)?;
    }
    // Cosine-weighted directions already include the diffuse cosine and pi factors.
    Ok(total / directions.len() as f64)
}

pub(super) struct Direct {
    faces: Vec<Face>,
    colors: Vec<u8>,
    _allocation: super::bake::Allocation,
}

impl Direct {
    pub(super) fn new(
        faces: &[Face],
        colors: &[RgbExp32],
        budget: &mut Budget<'_>,
    ) -> Result<Self, String> {
        budget.consume(faces.len() + colors.len())?;
        let allocation =
            budget.reserve_bytes(std::mem::size_of_val(faces) + std::mem::size_of_val(colors))?;
        let mut bytes = Vec::with_capacity(std::mem::size_of_val(colors));
        for color in colors {
            bytes.extend_from_slice(&color.rgb);
            bytes.push(color.exponent as u8);
        }
        Ok(Self {
            faces: faces.to_vec(),
            colors: bytes,
            _allocation: allocation,
        })
    }
}

pub(super) fn bake(
    ctx: &mut Context<'_>,
    bsp: &Bsp,
    direct: Option<&Direct>,
    colors: &mut Vec<RgbExp32>,
    budget: &mut Budget<'_>,
) -> Result<(Stats, super::radiance::SurfaceIndex), String> {
    for plan in ctx
        .plans
        .iter()
        .filter(|plan| ctx.model_scopes[plan.model].reflected_source)
    {
        budget.consume(1)?;
        let info = ctx.infos[ctx.faces[plan.face].texinfo as usize];
        let material = ctx
            .map
            .materials
            .get(ctx.map.texdata[info.texdata as usize]);
        let metrics = material.texture_metrics()?;
        if ctx.measured_sources && !metrics.reflectivity_source.is_measured_or_authored() {
            return Err(format!(
                "One-bounce prop lighting needs measured VTF or authored material reflectivity for material {}; provide its selected texture and reflectivity source or use Direct only",
                material.name
            ));
        }
        if metrics
            .reflectivity
            .iter()
            .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return Err(format!(
                "One diffuse bounce needs material {} reflectivity between 0 and 1; use Direct only for this material",
                material.name
            ));
        }
    }
    let surfaces = super::radiance::build_styled(
        ctx.map,
        bsp,
        ctx.model_scopes,
        ctx.kind,
        ctx.face_sources,
        ctx.brush_textures,
        ctx.terrain,
        ctx.shadows,
        ctx.prop_sources,
        budget,
    )?;
    let _directions = budget.reserve::<DVec3>(ctx.quality.directions())?;
    budget.consume(ctx.quality.directions())?;
    let directions = directions(ctx.quality.directions());
    let cone = (1.0 - 1.0 / directions.len() as f64).acos().tan();
    let lighting = match direct {
        Some(direct) => Lighting::parse(&direct.colors).map_err(|error| error.to_string())?,
        None => bsp
            .lighting(ctx.kind)
            .map_err(|error| error.to_string())?
            .ok_or("Bounce source lighting is missing")?,
    };
    let _emitted_allocation = budget.reserve_bytes(source_formats::bsp::MAX_LIGHTING_BYTES)?;
    let mut emitted =
        Vec::with_capacity(source_formats::bsp::MAX_LIGHTING_BYTES / size_of::<RgbExp32>());
    let _face_allocation = budget.reserve::<Face>(ctx.faces.len())?;
    let current_faces;
    let direct_faces = match direct {
        Some(direct) => &direct.faces,
        None => {
            current_faces = bsp
                .lighting_faces(ctx.kind)
                .map_err(|error| error.to_string())?;
            &current_faces
        }
    };
    let _baked_allocation = budget.reserve_bytes(source_formats::bsp::MAX_LIGHTING_BYTES)?;
    let receivers = Receivers {
        instances: ctx.instances,
        map: ctx.map,
        face_sources: ctx.face_sources,
        infos: ctx.infos,
        plans: ctx.plans,
        shadows: ctx.shadows,
        terrain: ctx.terrain,
        prop_shadows: ctx.prop_shadows,
        model_shadows: ctx.model_shadows,
        surfaces: &surfaces,
        lighting,
        faces: direct_faces,
        directions: &directions,
        cone,
        workspace_vertices: super::bake::workspace_vertices(ctx.plans, budget)?,
    };
    let mut stats = Stats {
        rays: 0,
        samples: 0,
        model_faces: 0,
        model_samples: 0,
    };
    for (plan, baked) in ctx
        .plans
        .iter()
        .zip(receivers.bake_all(budget, ctx.report)?)
    {
        let start = std::mem::size_of_val(emitted.as_slice());
        if start + std::mem::size_of_val(baked.colors.as_slice())
            > source_formats::bsp::MAX_LIGHTING_BYTES
        {
            return Err("Bounced lighting exceeds Source's 16 MiB limit".into());
        }
        emitted.extend_from_slice(&baked.colors);
        ctx.faces[plan.face].styles = baked.styles;
        ctx.faces[plan.face].light_offset = start as i32 + baked.offset;
        stats.rays += baked.rays;
        stats.samples += baked.samples;
        if plan.model != 0 {
            stats.model_faces += 1;
            stats.model_samples += baked.samples;
        }
    }
    *colors = emitted;
    Ok((stats, surfaces))
}

struct Receivers<'a> {
    instances: &'a crate::instances::Prepared<'a>,
    map: &'a Map<'a>,
    face_sources: &'a [std::sync::Arc<[u32]>],
    infos: &'a [TexInfo],
    plans: &'a [Plan],
    shadows: &'a ShadowIndex<Occluder>,
    terrain: &'a ShadowIndex<super::terrain_shadows::TerrainTriangle>,
    prop_shadows: &'a ShadowIndex<super::props::PropTriangle>,
    model_shadows: &'a [Option<ShadowIndex<Occluder>>],
    surfaces: &'a super::radiance::SurfaceIndex,
    lighting: Lighting<'a>,
    faces: &'a [Face],
    directions: &'a [DVec3],
    cone: f64,
    workspace_vertices: usize,
}

struct Baked {
    colors: Vec<RgbExp32>,
    styles: [u8; 4],
    offset: i32,
    rays: usize,
    samples: usize,
}

struct Failure {
    index: usize,
    message: String,
    report: crate::Report,
}

#[derive(Default)]
struct Queue {
    next: AtomicUsize,
    spent: AtomicU64,
    stopped: AtomicBool,
    failure: Mutex<Option<Failure>>,
}

impl Queue {
    fn fail(&self, failure: Failure) {
        self.stopped.store(true, Ordering::Relaxed);
        let mut first = self.failure.lock().unwrap();
        if first
            .as_ref()
            .is_none_or(|first| failure.index < first.index)
        {
            *first = Some(failure);
        }
    }
}

struct Finished {
    baked: Vec<(usize, Baked)>,
    work: usize,
    samples: u64,
}

fn worker_count(plans: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, |count| count.get().saturating_sub(1))
        .min(plans)
        .max(1)
}

impl Receivers<'_> {
    fn bake_all(
        &self,
        budget: &mut Budget<'_>,
        report: &mut crate::Report,
    ) -> Result<Vec<Baked>, String> {
        let queue = Queue::default();
        let share = budget.share();
        let finished = std::thread::scope(|scope| {
            (0..worker_count(self.plans.len()))
                .map(|_| scope.spawn(|| self.work(&queue, &share)))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|_| Err("A lighting worker stopped unexpectedly".into()))
                })
                .collect::<Result<Vec<_>, String>>()
        })?;
        let mut baked = self.plans.iter().map(|_| None).collect::<Vec<_>>();
        let mut charged = Ok(());
        for group in finished {
            charged = charged.and(budget.absorb(group.work, group.samples));
            for (index, face) in group.baked {
                baked[index] = Some(face);
            }
        }
        if let Some(failure) = queue.failure.into_inner().unwrap() {
            report.diagnostics.extend(failure.report.diagnostics);
            return Err(failure.message);
        }
        charged?;
        baked
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "A lighting worker skipped a surface".into())
    }

    fn work(&self, queue: &Queue, share: &Share<'_>) -> Result<Finished, String> {
        let mut budget = share.budget();
        let mut workspace =
            super::surface_samples::Workspace::new(self.workspace_vertices, &mut budget)?;
        let mut baked = Vec::new();
        while !queue.stopped.load(Ordering::Relaxed) {
            let index = queue.next.fetch_add(1, Ordering::Relaxed);
            let Some(plan) = self.plans.get(index) else {
                break;
            };
            let mut report = crate::Report::default();
            let before = budget.work();
            budget.set_spent(share.work + queue.spent.load(Ordering::Relaxed));
            let result = self.bake(plan, &mut workspace, &mut budget, &mut report);
            queue
                .spent
                .fetch_add((budget.work() - before) as u64, Ordering::Relaxed);
            match result {
                Ok(face) => baked.push((index, face)),
                Err(message) => queue.fail(Failure {
                    index,
                    message,
                    report,
                }),
            }
        }
        Ok(Finished {
            baked,
            work: budget.work(),
            samples: budget.finished_samples(),
        })
    }

    fn bake(
        &self,
        plan: &Plan,
        workspace: &mut super::surface_samples::Workspace,
        budget: &mut Budget<'_>,
        report: &mut crate::Report,
    ) -> Result<Baked, String> {
        budget.consume(1)?;
        let mut rays = 0;
        let mut samples = 0;
        let face = self.faces[plan.face];
        let info = self.infos[face.texinfo as usize];
        let source = self
            .lighting
            .face(&face, &info)
            .map_err(|error| error.to_string())?
            .ok_or("Bounce receiver has no direct map")?;
        let mut channels = super::styles::Channels::restore(&source, 0, budget)?;
        let [width, height] = plan.dimensions();
        let scene = super::transport::Scene {
            shadows: self.shadows,
            terrain: self.terrain,
            props: self.prop_shadows,
            model: self.model_shadows[plan.model].as_ref(),
        };
        let origin_context = OriginContext {
            map: self.map,
            face_sources: self.face_sources,
            scene: &scene,
        };
        for t in 0..height {
            for s in 0..width {
                let (point, normal) = plan.sample(s, t, workspace, budget).map_err(|message| {
                    super::bake::channel_failure(
                        self.instances,
                        self.map,
                        self.face_sources,
                        plan,
                        None,
                        std::iter::empty(),
                        format!("Lighting sample [{s}, {t}]: {message}"),
                        report,
                    )
                })?;
                let origin = plan
                    .origin(&origin_context, [s, t], point, normal, budget)
                    .map_err(|message| {
                        super::bake::channel_failure(
                            self.instances,
                            self.map,
                            self.face_sources,
                            plan,
                            Some(point),
                            std::iter::empty(),
                            message,
                            report,
                        )
                    })?;
                let super::sample_origins::Origin::Open(origin) = origin else {
                    channels.finish_bounce_sample(
                        t * width + s,
                        &[[DVec3::ZERO; super::bump::MAPS]; 4],
                        budget,
                    )?;
                    budget.finish_sample();
                    continue;
                };
                let normals = plan.shading_normals(normal, budget)?;
                let mut colors = [[DVec3::ZERO; super::bump::MAPS]; 4];
                for (map, &normal) in normals.iter().enumerate().take(plan.map_count()) {
                    let bounce = gather(normal, self.directions, &mut |direction| {
                        rays += 1;
                        let mut total = DVec3::ZERO;
                        self.surfaces.trace(
                            origin,
                            direction,
                            self.cone,
                            &scene,
                            None,
                            budget,
                            &mut |hit, budget| {
                                if hit.sky || !hit.front {
                                    return Ok(());
                                }
                                let styles = self.surfaces.styled_colors(hit, self.cone, budget)?;
                                for &(style, color) in
                                    styles.iter().skip(1).filter(|(style, _)| *style != 255)
                                {
                                    let mut contribution = [DVec3::ZERO; super::bump::MAPS];
                                    contribution[map] =
                                        color * (LIGHTMAP_SCALE / self.directions.len() as f64);
                                    channels
                                        .add(style, None, &contribution, &mut colors, budget)
                                        .map_err(|message| {
                                            let sources = channels
                                                .sources()
                                                .filter(|(present, _)| *present != style)
                                                .chain(std::iter::once((style, None)));
                                            super::bake::channel_failure(
                                                self.instances,
                                                self.map,
                                                self.face_sources,
                                                plan,
                                                Some(point),
                                                sources,
                                                message,
                                                report,
                                            )
                                        })?;
                                }
                                total += hit.color * LIGHTMAP_SCALE;
                                Ok(())
                            },
                        )?;
                        Ok(total)
                    })?;
                    let mut contribution = [DVec3::ZERO; super::bump::MAPS];
                    contribution[map] = bounce;
                    channels.add(0, None, &contribution, &mut colors, budget)?;
                }
                let positive = channels.finish_bounce_sample(t * width + s, &colors, budget)?;
                budget.finish_sample();
                samples += usize::from(positive);
            }
        }
        let mut colors = Vec::new();
        let (styles, offset, _) = channels.emit(&mut colors)?;
        Ok(Baked {
            colors,
            styles,
            offset,
            rays,
            samples,
        })
    }
}
