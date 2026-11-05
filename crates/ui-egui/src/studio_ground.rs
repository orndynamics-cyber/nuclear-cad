//! Nuclear Graphite Studio's presentation ground: a soft shadow under the model shaped by its real
//! footprint, and (optionally) a faint lit floor around it.
//!
//! Both are drawn only into the viewport's shadow layer: alpha-blended, behind every opaque
//! surface, never picked, never measured and never exported (they are not in the design or its
//! history). The ground lies just under the lowest visible body, along the camera's up axis, so
//! it never cuts through the model, assemblies on both sides of the origin included. It is built
//! with the model's scene, from committed geometry only: orbiting and manipulator previews do not
//! move it.
//!
//! The shadow is a contact shadow plus a broader soft occlusion: the bodies are rasterised from
//! above into a height map (how high above the ground each cell's lowest surface is), the cells
//! near the ground and the whole footprint are blurred with two radii, and the sum fades to
//! nothing well inside the map's border. There is no shadow map texture to show blocks or acne.

use crate::SolveApp;
use crate::gpu::GpuScene;
use crate::theme::StudioLook;
use solidcraft_engine::geom::Vec3;

/// More triangles than this are sampled with a stride (an import of millions of triangles still
/// builds its shadow in a few milliseconds; the blur hides the gaps).
const TRIANGLE_BUDGET: usize = 400_000;

/// The darkest the shadow gets (alpha), kept off black so the ground stays readable.
const MAX_SHADOW: f32 = 0.62;

/// A height map of the model seen from above.
pub(crate) struct Footprint {
    /// Lower corner of the map in the camera's Z-up frame, and its cell size.
    pub origin: [f64; 2],
    pub cell: f64,
    pub size: [usize; 2],
    /// Height above the ground of each cell's lowest surface; `f32::INFINITY` where none.
    pub heights: Vec<f32>,
    /// Ground height in the frame and the model's height above it.
    pub ground: f64,
    pub height: f64,
}

/// The footprint of `points` and `triangles` (Z-up frame coordinates), `cells` across its longer
/// side plus a margin for the blur. `None` with nothing to draw.
pub(crate) fn footprint(points: &[[f64; 3]], triangles: &[[u32; 3]], cells: usize) -> Option<Footprint> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in points.iter().filter(|p| p.iter().all(|x| x.is_finite())) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if !(lo[0] <= hi[0] && lo[1] <= hi[1] && lo[2] <= hi[2]) {
        return None;
    }
    let (sx, sy, sz) = (hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
    let span = sx.max(sy).max(sz * 0.25);
    if !(span > 1e-9 && span.is_finite()) {
        return None;
    }
    // Room around the footprint for the soft shadow to fade out in.
    let margin = span * 0.45 + sz * 0.2;
    let cells = cells.clamp(8, 256);
    let cell = (span + 2.0 * margin) / cells as f64;
    let size = [(((sx + 2.0 * margin) / cell).ceil() as usize).clamp(2, 512), (((sy + 2.0 * margin) / cell).ceil() as usize).clamp(2, 512)];
    let origin = [lo[0] - margin, lo[1] - margin];
    let mut heights = vec![f32::INFINITY; size[0] * size[1]];
    let ground = lo[2];
    let to_cell = |x: f64, y: f64| ((x - origin[0]) / cell, (y - origin[1]) / cell);
    let mut put = |i: usize, j: usize, h: f64| {
        if let Some(slot) = heights.get_mut(j * size[0] + i) {
            *slot = slot.min(h.max(0.0) as f32);
        }
    };
    // Every vertex marks its cell: walls seen edge-on from above still leave a footprint.
    for p in points.iter().filter(|p| p.iter().all(|x| x.is_finite())) {
        let (u, v) = to_cell(p[0], p[1]);
        if u >= 0.0 && v >= 0.0 && (u as usize) < size[0] && (v as usize) < size[1] {
            put(u as usize, v as usize, p[2] - ground);
        }
    }
    let stride = triangles.len().div_ceil(TRIANGLE_BUDGET).max(1);
    for t in triangles.iter().step_by(stride) {
        let (Some(a), Some(b), Some(c)) = (points.get(t[0] as usize), points.get(t[1] as usize), points.get(t[2] as usize)) else { continue };
        if !a.iter().chain(b).chain(c).all(|x| x.is_finite()) {
            continue;
        }
        let (au, av) = to_cell(a[0], a[1]);
        let (bu, bv) = to_cell(b[0], b[1]);
        let (cu, cv) = to_cell(c[0], c[1]);
        let area = (bu - au) * (cv - av) - (bv - av) * (cu - au);
        if area.abs() < 1e-12 {
            continue;
        }
        let i0 = au.min(bu).min(cu).floor().max(0.0) as usize;
        let j0 = av.min(bv).min(cv).floor().max(0.0) as usize;
        let i1 = (au.max(bu).max(cu).ceil().max(0.0) as usize).min(size[0] - 1);
        let j1 = (av.max(bv).max(cv).ceil().max(0.0) as usize).min(size[1] - 1);
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (pu, pv) = (i as f64 + 0.5, j as f64 + 0.5);
                let w0 = ((bu - pu) * (cv - pv) - (bv - pv) * (cu - pu)) / area;
                let w1 = ((cu - pu) * (av - pv) - (cv - pv) * (au - pu)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 >= -1e-6 && w1 >= -1e-6 && w2 >= -1e-6 {
                    put(i, j, w0 * a[2] + w1 * b[2] + w2 * c[2] - ground);
                }
            }
        }
    }
    Some(Footprint { origin, cell, size, heights, ground, height: sz })
}

/// A box blur of radius `r` cells along each axis, twice (close to a Gaussian). Outside the map
/// counts as empty, so values fade toward the border.
fn blur(values: &mut [f32], size: [usize; 2], r: usize) {
    if r == 0 {
        return;
    }
    let [w, h] = size;
    let norm = 1.0 / (2 * r + 1) as f32;
    let mut line_in: Vec<f32> = Vec::new();
    for _ in 0..2 {
        // Rows, then columns: each line copied out, summed with a running window, written back.
        for (along, across, step_along, step_across) in [(w, h, 1, w), (h, w, w, 1)] {
            for line in 0..across {
                let at = |k: usize| line * step_across + k * step_along;
                line_in.clear();
                line_in.extend((0..along).map(|k| values.get(at(k)).copied().unwrap_or(0.0)));
                let mut sum: f32 = line_in.iter().take(r).sum();
                for k in 0..along {
                    if let Some(v) = line_in.get(k + r) {
                        sum += v;
                    }
                    if k > r
                        && let Some(v) = line_in.get(k - r - 1)
                    {
                        sum -= v;
                    }
                    if let Some(slot) = values.get_mut(at(k)) {
                        *slot = (sum * norm).max(0.0);
                    }
                }
            }
        }
    }
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The shadow's alpha in each cell of `f` (0..[`MAX_SHADOW`]).
pub(crate) fn shadow_alpha(f: &Footprint) -> Vec<f32> {
    let height = f.height.max(f.cell * 4.0) as f32;
    let contact_reach = height * 0.08;
    let mut contact: Vec<f32> = f.heights.iter().map(|h| if h.is_finite() { 1.0 - smooth(0.0, contact_reach, *h) } else { 0.0 }).collect();
    let mut soft: Vec<f32> = f.heights.iter().map(|h| if h.is_finite() { 1.0 - 0.75 * smooth(0.0, height, *h) } else { 0.0 }).collect();
    let span = (f.size[0].max(f.size[1])) as f32;
    blur(&mut contact, f.size, ((span * 0.03).round() as usize).max(2));
    blur(&mut soft, f.size, ((span * 0.07).round() as usize).max(2));
    let [w, h] = f.size;
    let mut out = Vec::with_capacity(contact.len());
    for j in 0..h {
        for i in 0..w {
            let k = j * w + i;
            // Nothing reaches the map's border, so it never shows an edge.
            let border = (i.min(w - 1 - i).min(j).min(h - 1 - j)) as f32 / (span * 0.08).max(1.0);
            let a = 0.6 * contact.get(k).copied().unwrap_or(0.0) + 0.7 * soft.get(k).copied().unwrap_or(0.0);
            out.push((a * smooth(0.0, 1.0, border)).clamp(0.0, 1.0) * MAX_SHADOW);
        }
    }
    out
}

/// Draw the studio ground for the visible bodies into `sc`'s shadow layer.
pub(crate) fn build(sc: &mut GpuScene, app: &SolveApp, st: &solidcraft_engine::doc::ModelState, look: StudioLook, shadow: bool) {
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    for b in st.bodies.iter().filter(|b| app.session.body_visible(&b.name)) {
        let (mesh, place) = b.mesh_in_place();
        let Ok(first) = u32::try_from(points.len()) else { break };
        if points.len() + mesh.positions.len() > u32::MAX as usize / 2 {
            break;
        }
        points.extend(mesh.positions.iter().map(|p| {
            let q = app.cam.to_frame(solidcraft_engine::doc::apply_point(&place, *p));
            [q.x, q.y, q.z]
        }));
        triangles.extend(mesh.triangles.iter().map(|t| t.map(|k| k.saturating_add(first))));
    }
    let Some(f) = footprint(&points, &triangles, look.quality.shadow_cells()) else { return };
    // Just under the lowest surface: drawn below the model, never through it.
    let lift = 1e-3 * (1.0 + f.height + f.cell * f.size[0] as f64);
    let to_world = |x: f64, y: f64, dz: f64| app.cam.from_frame(Vec3::new(x, y, f.ground - lift * dz)).to_f32();
    if look.ground {
        floor(sc, &f, &to_world);
    }
    if shadow {
        let alpha = shadow_alpha(&f);
        let [w, h] = f.size;
        let byte = |a: f32| (a * 255.0).round().clamp(0.0, 255.0) as u8;
        let at = |i: usize, j: usize| alpha.get(j * w + i).copied().unwrap_or(0.0);
        let corner = |i: usize, j: usize| to_world(f.origin[0] + (i as f64 + 0.5) * f.cell, f.origin[1] + (j as f64 + 0.5) * f.cell, 1.0);
        for j in 0..h.saturating_sub(1) {
            for i in 0..w.saturating_sub(1) {
                let a = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)].map(byte);
                if a.iter().all(|x| *x == 0) {
                    continue;
                }
                let c = a.map(|x| sc.color([0, 0, 0, x]));
                let p = [corner(i, j), corner(i + 1, j), corner(i + 1, j + 1), corner(i, j + 1)];
                for k in [0, 1, 2, 0, 2, 3] {
                    sc.shadow_tri(p[k], c[k]);
                }
            }
        }
    }
}

/// A faint lit floor: the studio's lower light pooled around the footprint and fading out
/// smoothly, so the backdrop and the ground meet without a horizon line.
fn floor(sc: &mut GpuScene, f: &Footprint, to_world: &dyn Fn(f64, f64, f64) -> [f32; 3]) {
    const SEGMENTS: usize = 64;
    let centre = [f.origin[0] + f.cell * f.size[0] as f64 * 0.5, f.origin[1] + f.cell * f.size[1] as f64 * 0.5];
    let radius = [f.cell * f.size[0] as f64 * 0.9 + f.height * 0.4, f.cell * f.size[1] as f64 * 0.9 + f.height * 0.4];
    let lit = crate::theme::STUDIO_LOWER.lerp_to_gamma(egui::Color32::WHITE, 0.06);
    // Rings from the middle out: alpha falls off smoothly to nothing.
    let rings: [(f64, f32); 6] = [(0.0, 0.18), (0.25, 0.165), (0.5, 0.12), (0.7, 0.065), (0.86, 0.02), (1.0, 0.0)];
    let colour = |a: f32| sc_colour(lit, a);
    let at = |r: f64, k: usize| {
        let t = k as f64 / SEGMENTS as f64 * std::f64::consts::TAU;
        to_world(centre[0] + radius[0] * r * t.cos(), centre[1] + radius[1] * r * t.sin(), 2.0)
    };
    for w in rings.windows(2) {
        let ((r0, a0), (r1, a1)) = (w[0], w[1]);
        let (c0, c1) = (sc.color(colour(a0)), sc.color(colour(a1)));
        for k in 0..SEGMENTS {
            let (p00, p01, p10, p11) = (at(r0, k), at(r0, k + 1), at(r1, k), at(r1, k + 1));
            sc.shadow_tri(p00, c0);
            sc.shadow_tri(p10, c1);
            sc.shadow_tri(p11, c1);
            if r0 > 0.0 {
                sc.shadow_tri(p00, c0);
                sc.shadow_tri(p11, c1);
                sc.shadow_tri(p01, c0);
            }
        }
    }
}

/// A straight-alpha palette colour.
fn sc_colour(c: egui::Color32, alpha: f32) -> [u8; 4] {
    [c.r(), c.g(), c.b(), (alpha * 255.0).round().clamp(0.0, 255.0) as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(lo: [f64; 3], hi: [f64; 3]) -> (Vec<[f64; 3]>, Vec<[u32; 3]>) {
        let mut p = Vec::new();
        for k in 0..8 {
            p.push([if k & 1 == 0 { lo[0] } else { hi[0] }, if k & 2 == 0 { lo[1] } else { hi[1] }, if k & 4 == 0 { lo[2] } else { hi[2] }]);
        }
        // Bottom and top faces are enough from above.
        let t = vec![[0, 1, 3], [0, 3, 2], [4, 5, 7], [4, 7, 6]];
        (p, t)
    }

    #[test]
    fn the_shadow_is_darkest_under_the_model_and_gone_at_the_border() {
        let (p, t) = cube([-10.0, -10.0, 5.0], [10.0, 10.0, 25.0]);
        let f = footprint(&p, &t, 64).unwrap();
        assert!((f.ground - 5.0).abs() < 1e-9, "the ground is at the lowest point, not the origin");
        let a = shadow_alpha(&f);
        let [w, h] = f.size;
        let mid = a[(h / 2) * w + w / 2];
        assert!(mid > 0.3 && mid <= MAX_SHADOW + 1e-6, "under the model: {mid}");
        for i in 0..w {
            assert!(a[i] < 1e-3 && a[(h - 1) * w + i] < 1e-3, "the border stays clear");
        }
        // Softly fading outward: no step bigger than a small fraction from one cell to the next.
        for i in 1..w {
            let (x, y) = (a[(h / 2) * w + i - 1], a[(h / 2) * w + i]);
            assert!((x - y).abs() < 0.12, "a soft falloff, not a hard edge: {x} → {y}");
        }
    }

    #[test]
    fn a_floating_part_casts_a_fainter_contact_shadow() {
        let (p, t) = cube([-10.0, -10.0, 0.0], [10.0, 10.0, 2.0]);
        let (mut q, mut u) = cube([30.0, -10.0, 18.0], [50.0, 10.0, 20.0]);
        let first = p.len() as u32;
        u.iter_mut().for_each(|t| *t = t.map(|k| k + first));
        let mut points = p.clone();
        points.append(&mut q);
        let mut tris = t.clone();
        tris.append(&mut u);
        let f = footprint(&points, &tris, 96).unwrap();
        let a = shadow_alpha(&f);
        let cell = |x: f64, y: f64| (((y - f.origin[1]) / f.cell) as usize) * f.size[0] + ((x - f.origin[0]) / f.cell) as usize;
        assert!(a[cell(0.0, 0.0)] > a[cell(40.0, 0.0)] + 0.1, "a part on the ground is grounded harder than one held above it");
    }

    #[test]
    fn hostile_points_draw_nothing_and_never_panic() {
        assert!(footprint(&[], &[], 64).is_none());
        assert!(footprint(&[[f64::NAN; 3]], &[[0, 0, 0]], 64).is_none());
        assert!(footprint(&[[1.0, 1.0, 1.0]], &[[0, 5, 9]], 64).is_none(), "a single point has no size");
        let f = footprint(&[[0.0, 0.0, 0.0], [1e300, 1.0, 1.0]], &[[0, 1, 7]], 64);
        if let Some(f) = f {
            let _ = shadow_alpha(&f);
        }
    }
}
