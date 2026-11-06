//! 3D print check (`inspect.print_check`): before a part goes to the slicer, what will need
//! support (downward faces leaning further than the overhang angle), which walls are too thin to
//! print, whether it fits the printer and is closed, and which flat-down orientation needs the
//! least support. Read-only: nothing in the design changes. The Print Check window shows the
//! report and shades the overhangs with Draft Analysis along the build direction.

use std::collections::HashMap;

use serde_json::Value;
use solidcraft_geom::{Mesh, Vec3};

use super::CommandSpec;
use crate::params::{bad, vec3};
use crate::schema::print_check::{PrintCheckParams, PrintCheckResult, PrintOrientation};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "inspect.print_check";
const CONTRACT: TypedContract<PrintCheckParams> = TypedContract::new();
/// Most places one call measures a wall at, per body: enough to find thin walls on a part
/// without the check taking seconds on a large mesh.
const WALL_SAMPLES: usize = 600;
/// Most points listed for overhangs and for thin places.
const MAX_POINTS: usize = 24;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "3D Print Check", crate::checked!("inspect.print_check", check))
    .at("SOLID", "INSPECT")
    .icon("draft_analysis")
    .noundo()
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintCheckResult>)
    .params(
        "up?: [x,y,z] build direction (default Z); overhang_angle?: degrees from vertical, 10…80 (default 45); min_wall?: mm \
         (default 0.8); build_volume?: [x,y,z] mm (default [220,220,250]); body?: name (default: every visible body). → \
         {size_mm, fits, closed, volume_mm3, overhang_mm2, overhang_share, overhang_points, thinnest_mm, thin_points, thin_count, \
         orientations: [{up, overhang_mm2, height_mm}] least overhang first, advice: [too_big|open|thin_walls|rotate|supports|ready]}",
    )];

/// The six flat-down build directions tried.
const DIRECTIONS: [Vec3; 6] = [
    Vec3::new(0.0, 0.0, 1.0),
    Vec3::new(0.0, 0.0, -1.0),
    Vec3::new(1.0, 0.0, 0.0),
    Vec3::new(-1.0, 0.0, 0.0),
    Vec3::new(0.0, 1.0, 0.0),
    Vec3::new(0.0, -1.0, 0.0),
];

fn number(p: &Value, key: &str, default: f64, range: std::ops::RangeInclusive<f64>, what: &str) -> Result<f64> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_f64().filter(|x| x.is_finite() && range.contains(x)).ok_or_else(|| bad(CMD, format!("`{key}` must be {what}"))),
    }
}

/// The area and centroid of each triangle, with its unit normal (`None`: degenerate).
fn triangles(mesh: &Mesh) -> Vec<Option<(f64, Vec3, Vec3)>> {
    mesh.triangles
        .iter()
        .map(|t| {
            let [a, b, c] = mesh.tri(t)?;
            let n = (b - a).cross(c - a);
            let area = n.len() / 2.0;
            let n = n.normalized()?;
            (area.is_finite() && area > 0.0).then_some((area, (a + b + c) / 3.0, n))
        })
        .collect()
}

/// Overhang area for build direction `up`: downward triangles leaning past the angle (whose
/// normal's downward part is over `sin(angle)`), except those lying on the bed.
fn overhang(meshes: &[(&Mesh, Vec<Option<(f64, Vec3, Vec3)>>)], up: Vec3, sin_angle: f64, mut points: Option<&mut Vec<(f64, Vec3)>>) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (mesh, _) in meshes {
        for p in &mesh.positions {
            let h = p.dot(up);
            lo = lo.min(h);
            hi = hi.max(h);
        }
    }
    let bed = 1e-3_f64.max((hi - lo) * 1e-6);
    let mut area = 0.0;
    for (mesh, tris) in meshes {
        for (t, info) in mesh.triangles.iter().zip(tris) {
            let Some((a, c, n)) = info else { continue };
            if -n.dot(up) <= sin_angle {
                continue;
            }
            let on_bed = mesh.tri(t).is_some_and(|ps| ps.iter().all(|p| p.dot(up) - lo < bed));
            if on_bed {
                continue;
            }
            area += a;
            if let Some(points) = points.as_deref_mut() {
                points.push((*a, *c));
            }
        }
    }
    (area, if hi >= lo { hi - lo } else { 0.0 })
}

/// Every edge of the mesh is shared by exactly two triangles (positions compared to a tenth of
/// a micron, so faces meshed apart still join).
fn closed(mesh: &Mesh) -> bool {
    let key = |p: Vec3| [(p.x * 1e4).round() as i64, (p.y * 1e4).round() as i64, (p.z * 1e4).round() as i64];
    let mut edges: HashMap<([i64; 3], [i64; 3]), i32> = HashMap::new();
    for t in &mesh.triangles {
        let Some(ps) = mesh.tri(t) else { return false };
        for i in 0..3 {
            let (a, b) = (key(ps[i]), key(ps[(i + 1) % 3]));
            if a == b {
                continue;
            }
            // +1 one way round, -1 the other: a closed, consistently wound surface sums to 0.
            let (k, d) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
            *edges.entry(k).or_insert(0) += d;
        }
    }
    !edges.is_empty() && edges.values().all(|v| *v == 0)
}

/// The wall thickness under up to `WALL_SAMPLES` places spread over the mesh: the distance from
/// a triangle's centre straight in (against its normal) to the far side.
fn walls(mesh: &Mesh, tris: &[Option<(f64, Vec3, Vec3)>]) -> Vec<(f64, Vec3)> {
    let live: Vec<(f64, Vec3, Vec3)> = tris.iter().flatten().copied().collect();
    if live.is_empty() {
        return Vec::new();
    }
    let step = live.len().div_ceil(WALL_SAMPLES).max(1);
    let size = mesh.bounds().diagonal().max(1e-6);
    let mut out = Vec::new();
    for (_, c, n) in live.iter().step_by(step) {
        let lift = size * 1e-7;
        let from = *c - *n * lift;
        if let Some((t, _)) = mesh.raycast(from, -*n)
            && t.is_finite()
            && t > size * 1e-6
        {
            let t = t + lift;
            out.push((t, *c - *n * (t / 2.0)));
        }
    }
    out
}

fn check(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(o) = p.as_object()
        && let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "up" | "overhang_angle" | "min_wall" | "build_volume" | "body"))
    {
        return Err(bad(CMD, format!("unknown parameter `{k}`")));
    }
    let up = match p.get("up") {
        None | Some(Value::Null) => Vec3::Z,
        Some(v) => vec3(v).and_then(Vec3::normalized).ok_or_else(|| bad(CMD, "`up` must be a non-zero [x,y,z]"))?,
    };
    let angle = number(p, "overhang_angle", 45.0, 10.0..=80.0, "10…80 degrees")?;
    let min_wall = number(p, "min_wall", 0.8, 0.05..=20.0, "0.05…20 mm")?;
    let volume_box = match p.get("build_volume") {
        None | Some(Value::Null) => [220.0, 220.0, 250.0],
        Some(v) => {
            let b = vec3(v).filter(|b| [b.x, b.y, b.z].iter().all(|x| x.is_finite() && (1.0..=10_000.0).contains(x)));
            let b = b.ok_or_else(|| bad(CMD, "`build_volume` must be [x,y,z], 1…10000 mm each"))?;
            [b.x, b.y, b.z]
        }
    };
    let only = match p.get("body") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => return Err(bad(CMD, "`body` must be a body name")),
    };
    let st = s.world_state();
    let bodies: Vec<&solidcraft_doc::ModelBody> = match &only {
        Some(name) => vec![st.body(name).ok_or_else(|| bad(CMD, format!("no body `{name}`")))?],
        None => st.bodies.iter().filter(|b| s.body_visible(&b.name)).collect(),
    };
    if bodies.is_empty() {
        return Err(bad(CMD, "there is no visible body to check"));
    }
    let meshes: Vec<std::sync::Arc<Mesh>> = bodies.iter().map(|b| b.mesh()).collect();
    let infos: Vec<(&Mesh, Vec<Option<(f64, Vec3, Vec3)>>)> = meshes.iter().map(|m| (m.as_ref(), triangles(m))).collect();
    let sin_angle = angle.to_radians().sin();

    // Size in the build frame: across and deep on the bed, high along `up`.
    let a = up.any_perp().normalized().unwrap_or(Vec3::X);
    let b = up.cross(a);
    let span = |d: Vec3| {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for m in &meshes {
            for q in &m.positions {
                lo = lo.min(q.dot(d));
                hi = hi.max(q.dot(d));
            }
        }
        if hi >= lo { hi - lo } else { 0.0 }
    };
    let size = [span(a), span(b), span(up)];
    let fits = size[2] <= volume_box[2]
        && ((size[0] <= volume_box[0] && size[1] <= volume_box[1]) || (size[1] <= volume_box[0] && size[0] <= volume_box[1]));

    let mut over_points = Vec::new();
    let (overhang_mm2, _) = overhang(&infos, up, sin_angle, Some(&mut over_points));
    over_points.sort_by(|x, y| y.0.total_cmp(&x.0));
    let surface: f64 = infos.iter().flat_map(|(_, t)| t.iter().flatten().map(|x| x.0)).sum();
    let mut orientations: Vec<PrintOrientation> = DIRECTIONS
        .iter()
        .map(|d| {
            let (area, height) = overhang(&infos, *d, sin_angle, None);
            PrintOrientation { up: [d.x, d.y, d.z], overhang_mm2: area, height_mm: height }
        })
        .collect();
    // Least support first; a lower print breaks a tie (it prints faster and stands steadier).
    orientations.sort_by(|x, y| (x.overhang_mm2 + x.height_mm * 1e-6).total_cmp(&(y.overhang_mm2 + y.height_mm * 1e-6)));

    let mut thin: Vec<(f64, Vec3)> = Vec::new();
    let mut thinnest: Option<f64> = None;
    for (mesh, tris) in &infos {
        for (t, at) in walls(mesh, tris) {
            thinnest = Some(thinnest.map_or(t, |x| x.min(t)));
            if t < min_wall {
                thin.push((t, at));
            }
        }
    }
    thin.sort_by(|x, y| x.0.total_cmp(&y.0));
    let all_closed = meshes.iter().all(|m| closed(m));
    let volume_mm3: f64 = meshes.iter().map(|m| m.measure().volume.abs()).sum();

    let mut advice = Vec::new();
    if !fits {
        advice.push("too_big");
    }
    if !all_closed {
        advice.push("open");
    }
    if !thin.is_empty() {
        advice.push("thin_walls");
    }
    let best = orientations.first().map_or(overhang_mm2, |o| o.overhang_mm2);
    if overhang_mm2 > 1.0 && best < overhang_mm2 * 0.75 {
        advice.push("rotate");
    }
    if overhang_mm2 > 1.0 {
        advice.push("supports");
    }
    if advice.is_empty() {
        advice.push("ready");
    }
    let point = |v: Vec3| [v.x, v.y, v.z];
    let result = PrintCheckResult {
        bodies: bodies.iter().map(|b| b.name.clone()).collect(),
        up: point(up),
        overhang_angle: angle,
        min_wall,
        size_mm: size,
        build_volume: volume_box,
        fits,
        closed: all_closed,
        volume_mm3,
        overhang_mm2,
        overhang_share: if surface > 0.0 { (overhang_mm2 / surface).clamp(0.0, 1.0) } else { 0.0 },
        overhang_points: spread(&over_points, MAX_POINTS).into_iter().map(point).collect(),
        thinnest_mm: thinnest,
        thin_count: thin.len(),
        thin_points: spread(&thin, MAX_POINTS).into_iter().map(point).collect(),
        orientations,
        advice: advice.into_iter().map(str::to_string).collect(),
        param_warnings: Vec::new(),
    };
    serde_json::to_value(&result).map_err(|e| EngineError::Other(e.to_string()))
}

/// Up to `limit` of the points, in their order, skipping any closer than a tenth of the spread
/// of all of them to one already taken (so the list marks separate places).
fn spread(points: &[(f64, Vec3)], limit: usize) -> Vec<Vec3> {
    let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut hi = -lo;
    for (_, p) in points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let gap = if points.is_empty() { 0.0 } else { (hi - lo).len() / 10.0 };
    let mut out: Vec<Vec3> = Vec::new();
    for (_, p) in points {
        if out.len() >= limit {
            break;
        }
        if out.iter().all(|q| q.dist(*p) >= gap) {
            out.push(*p);
        }
    }
    out
}

#[cfg(test)]
#[path = "print_check_tests.rs"]
mod tests;
