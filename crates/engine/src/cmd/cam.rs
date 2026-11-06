//! 2.5D machining (`cam.toolpath`): tool paths for a router, mill or laser from a flat face of
//! the model, as G-code. `pocket` clears the region above a picked floor face, level by level,
//! in zigzag passes and a finishing pass round its walls; `profile` cuts round the outside of a
//! picked face's outline, level by level, down through the part; `engrave` follows the face's
//! outline at a depth. Read-only on the design: the paths are returned for a preview and,
//! with `path`, written as a G-code file.

use std::collections::HashMap;

use serde_json::{Value, json};
use solidcraft_geom::{Mesh, Vec2, Vec3};

use super::CommandSpec;
use crate::params::{bad, vec3};
use crate::{EngineError, Result, Session};

const CMD: &str = "cam.toolpath";
/// Most points one call writes, so a tiny stepover on a big face cannot run away.
const MAX_POINTS: usize = 400_000;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "2.5D Tool Path", toolpath).at("SOLID", "INSPECT").icon("export").noundo().params(
    "face: [x,y,z] on a flat face that faces up (pocket: its floor; profile and engrave: the outline to follow); operation?: \
     pocket|profile|engrave (default pocket); tool_diameter?: mm (default 6); stepdown?: mm per level (default half the tool); \
     stepover?: share of the tool, 0.05…0.95 (default 0.45); depth?: mm (profile: default through the body; engrave: default \
     0.5); feed?: mm/min (default 800); plunge?: mm/min (default a third of feed); spindle?: rpm (default 12000); safe_z?: mm \
     above the top (default 5); path?: .nc, .gcode, .ngc or .tap file. → {operation, levels, length_mm, minutes, bounds, \
     paths: [{cut: bool, points: [[x,y,z]]}], gcode? (when no path)}",
)];

fn number(p: &Value, key: &str, default: f64, range: std::ops::RangeInclusive<f64>, what: &str) -> Result<f64> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_f64().filter(|x| x.is_finite() && range.contains(x)).ok_or_else(|| bad(CMD, format!("`{key}` must be {what}"))),
    }
}

/// The face of a visible body under `at`: the mesh and the face's index.
fn face_at(s: &Session, at: Vec3) -> Result<(std::sync::Arc<Mesh>, u32)> {
    let st = s.world_state();
    let mut best: Option<(f64, std::sync::Arc<Mesh>, u32)> = None;
    for b in st.bodies.iter().filter(|b| s.body_visible(&b.name)) {
        let mesh = b.mesh();
        let tol = (mesh.bounds().diagonal() * 1e-4).max(1e-4);
        for (i, t) in mesh.triangles.iter().enumerate() {
            let Some([a, b2, c]) = mesh.tri(t) else { continue };
            let Some(n) = (b2 - a).cross(c - a).normalized() else { continue };
            let d = (at - a).dot(n).abs();
            if d > tol || best.as_ref().is_some_and(|x| x.0 <= d) {
                continue;
            }
            // Inside the triangle (to the tolerance).
            let inside = [(a, b2), (b2, c), (c, a)].iter().all(|(p, q)| (*q - *p).cross(at - *p).dot(n) >= -tol * (*q - *p).len());
            if inside {
                let f = mesh.tri_face.get(i).copied().unwrap_or(0);
                best = Some((d, mesh.clone(), f));
            }
        }
    }
    best.map(|(_, m, f)| (m, f)).ok_or_else(|| bad(CMD, "no visible face under `face`"))
}

/// The closed outlines of face `f`, in XY (each a loop of points), and the face's height.
fn outlines(mesh: &Mesh, f: u32) -> Result<(Vec<Vec<Vec2>>, f64)> {
    let key = |p: Vec3| [(p.x * 1e4).round() as i64, (p.y * 1e4).round() as i64, (p.z * 1e4).round() as i64];
    // Directed edges (counter-clockwise seen from above): an inner edge runs both ways, a
    // boundary edge one way only.
    let mut directed: HashMap<([i64; 3], [i64; 3]), (Vec3, Vec3)> = HashMap::new();
    let mut z = (0.0, 0.0);
    for (t, face) in mesh.triangles.iter().zip(&mesh.tri_face) {
        if *face != f {
            continue;
        }
        let Some(ps) = mesh.tri(t) else { continue };
        let Some(n) = (ps[1] - ps[0]).cross(ps[2] - ps[0]).normalized() else { continue };
        if n.z < 0.999 {
            return Err(bad(CMD, "pick a flat face that faces straight up (+Z)"));
        }
        for i in 0..3 {
            let (a, b) = (ps[i], ps[(i + 1) % 3]);
            z = (z.0 + a.z, z.1 + 1.0);
            if key(a) != key(b) {
                directed.insert((key(a), key(b)), (a, b));
            }
        }
    }
    if z.1 == 0.0 {
        return Err(bad(CMD, "the face has no area"));
    }
    // Chain the boundary edges (each from its start to its end) into loops.
    let mut next: HashMap<[i64; 3], Vec3> = HashMap::new();
    for ((ka, kb), (_, b)) in &directed {
        if !directed.contains_key(&(*kb, *ka)) {
            next.insert(*ka, *b);
        }
    }
    let mut loops = Vec::new();
    while let Some((&start, _)) = next.iter().next() {
        let mut cur = start;
        let mut pts = Vec::new();
        while let Some(b) = next.remove(&cur) {
            pts.push(Vec2::new(b.x, b.y));
            cur = key(b);
            if cur == start || pts.len() > 1_000_000 {
                break;
            }
        }
        if pts.len() >= 3 {
            loops.push(pts);
        }
    }
    if loops.is_empty() {
        return Err(bad(CMD, "the face's outline could not be followed"));
    }
    Ok((loops, z.0 / z.1))
}

fn inside(loops: &[Vec<Vec2>], p: Vec2) -> bool {
    let mut odd = false;
    for l in loops {
        for i in 0..l.len() {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                odd = !odd;
            }
        }
    }
    odd
}

fn distance(loops: &[Vec<Vec2>], p: Vec2) -> f64 {
    let mut d = f64::INFINITY;
    for l in loops {
        for i in 0..l.len() {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            let ab = b - a;
            let t = if ab.len2() > 0.0 { ((p - a).dot(ab) / ab.len2()).clamp(0.0, 1.0) } else { 0.0 };
            d = d.min(p.dist(a + ab * t));
        }
    }
    d
}

fn signed_area(l: &[Vec2]) -> f64 {
    (0..l.len()).map(|i| l[i].cross(l[(i + 1) % l.len()])).sum::<f64>() / 2.0
}

/// `l` moved `by` to its left (positive) or right, corner by corner, keeping only the points
/// at least `keep` from the outline when `keep` is given.
fn offset(l: &[Vec2], by: f64) -> Vec<Vec2> {
    let n = l.len();
    (0..n)
        .filter_map(|i| {
            let (p, c, q) = (l[(i + n - 1) % n], l[i], l[(i + 1) % n]);
            let d1 = (c - p).normalized()?;
            let d2 = (q - c).normalized()?;
            let (n1, n2) = (d1.perp(), d2.perp());
            let bis = (n1 + n2).normalized().unwrap_or(n1);
            let cos = bis.dot(n1).max(0.25);
            Some(c + bis * (by / cos))
        })
        .collect()
}

struct Path {
    cut: bool,
    points: Vec<Vec3>,
}

fn toolpath(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(o) = p.as_object()
        && let Some(k) = o.keys().find(|k| {
            !matches!(
                k.as_str(),
                "face" | "operation" | "tool_diameter" | "stepdown" | "stepover" | "depth" | "feed" | "plunge" | "spindle" | "safe_z" | "path"
            )
        })
    {
        return Err(bad(CMD, format!("unknown parameter `{k}`")));
    }
    let at = p.get("face").and_then(vec3).filter(|v| v.is_finite()).ok_or_else(|| bad(CMD, "`face` must be [x,y,z] on a face"))?;
    let op = match p.get("operation") {
        None | Some(Value::Null) => "pocket",
        Some(Value::String(o)) if matches!(o.as_str(), "pocket" | "profile" | "engrave") => o.as_str(),
        _ => return Err(bad(CMD, "`operation` must be pocket, profile or engrave")),
    };
    let tool = number(p, "tool_diameter", 6.0, 0.05..=100.0, "0.05…100 mm")?;
    let r = tool / 2.0;
    let stepdown = number(p, "stepdown", tool / 2.0, 0.01..=100.0, "0.01…100 mm")?;
    let stepover = number(p, "stepover", 0.45, 0.05..=0.95, "0.05…0.95 of the tool")? * tool;
    let feed = number(p, "feed", 800.0, 1.0..=100_000.0, "1…100000 mm/min")?;
    let plunge = number(p, "plunge", feed / 3.0, 1.0..=100_000.0, "1…100000 mm/min")?;
    let spindle = number(p, "spindle", 12_000.0, 0.0..=100_000.0, "0…100000 rpm")?;
    let safe = number(p, "safe_z", 5.0, 0.1..=500.0, "0.1…500 mm")?;
    let path = match p.get("path") {
        None | Some(Value::Null) => None,
        Some(Value::String(v)) if !v.trim().is_empty() && v.len() < 4096 => {
            let ext = v.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            if !matches!(ext.as_str(), "nc" | "gcode" | "ngc" | "tap") {
                return Err(bad(CMD, "the path must end in .nc, .gcode, .ngc or .tap"));
            }
            solidcraft_io::vfs::check(v).map_err(|e| EngineError::Other(e.to_string()))?;
            Some(v.clone())
        }
        Some(_) => return Err(bad(CMD, "invalid path")),
    };
    let (mesh, face) = face_at(s, at)?;
    let (loops, face_z) = outlines(&mesh, face)?;
    let bounds = mesh.bounds();
    let top = bounds.max.z;
    let clear = top + safe;
    // The levels, top down, ending exactly at `bottom`.
    let levels = |from: f64, bottom: f64| -> Vec<f64> {
        let mut v = Vec::new();
        let mut z = from;
        while z - stepdown > bottom + 1e-9 && v.len() < 10_000 {
            z -= stepdown;
            v.push(z);
        }
        v.push(bottom);
        v
    };
    let mut paths: Vec<Vec<Vec2>> = Vec::new();
    let depths: Vec<f64>;
    match op {
        "pocket" => {
            if top - face_z < 1e-6 {
                return Err(bad(CMD, "the face is the top of the part: there is nothing above it to clear (pick a pocket's floor)"));
            }
            let (lo, hi) = loops
                .iter()
                .flatten()
                .fold((Vec2::new(f64::INFINITY, f64::INFINITY), Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY)), |(lo, hi), q| {
                    (Vec2::new(lo.x.min(q.x), lo.y.min(q.y)), Vec2::new(hi.x.max(q.x), hi.y.max(q.y)))
                });
            let fits = |q: Vec2| inside(&loops, q) && distance(&loops, q) >= r - 1e-9;
            let step = (tool * 0.05).max((hi.x - lo.x) / 4000.0);
            let mut rows = Vec::new();
            let mut y = lo.y + r;
            let mut flip = false;
            while y <= hi.y - r + 1e-9 && rows.len() < 100_000 {
                let mut x = lo.x + r;
                let mut run: Vec<Vec2> = Vec::new();
                let mut row = Vec::new();
                while x <= hi.x - r + 1e-9 {
                    let q = Vec2::new(x, y);
                    if fits(q) {
                        if run.len() < 2 {
                            run.push(q);
                        } else if let Some(last) = run.last_mut() {
                            *last = q;
                        }
                    } else if !run.is_empty() {
                        row.push(std::mem::take(&mut run));
                    }
                    x += step;
                }
                if !run.is_empty() {
                    row.push(run);
                }
                if flip {
                    row.reverse();
                    for seg in &mut row {
                        seg.reverse();
                    }
                }
                flip = !flip;
                rows.extend(row);
                y += stepover;
            }
            // The finishing pass: each outline a tool radius in (holes outward).
            for l in &loops {
                let toward_inside = if signed_area(l) > 0.0 { r } else { -r };
                let mut ring: Vec<Vec2> = offset(l, toward_inside).into_iter().filter(|q| distance(&loops, *q) >= r * 0.98).collect();
                if ring.len() >= 3 {
                    if let Some(first) = ring.first().copied() {
                        ring.push(first);
                    }
                    rows.push(ring);
                }
            }
            if rows.is_empty() {
                return Err(bad(CMD, "the tool is too wide for this pocket: pick a smaller tool"));
            }
            paths = rows;
            depths = levels(top, face_z);
        }
        _ => {
            // The outer outline: the loop enclosing the largest area.
            let outer = loops.iter().max_by(|a, b| signed_area(a).abs().total_cmp(&signed_area(b).abs())).cloned().unwrap_or_default();
            let mut ring = if op == "profile" {
                let outward = if signed_area(&outer) > 0.0 { -r } else { r };
                offset(&outer, outward)
            } else {
                outer
            };
            if let Some(first) = ring.first().copied() {
                ring.push(first);
            }
            paths.push(ring);
            depths = if op == "profile" {
                let depth = number(p, "depth", top - bounds.min.z, 0.01..=10_000.0, "0.01…10000 mm")?;
                levels(top, top - depth)
            } else {
                let depth = number(p, "depth", 0.5, 0.01..=100.0, "0.01…100 mm")?;
                levels(face_z, face_z - depth)
            };
        }
    }
    // Moves: for each level, each path: rapid over its start, plunge, cut along, retract.
    let mut moves: Vec<Path> = Vec::new();
    let mut gcode = String::new();
    gcode += &format!("(Nuclear 2.5D {op}: tool {tool} mm, {} levels)\n(units mm, absolute)\nG21 G90 G17\n", depths.len());
    if spindle > 0.0 {
        gcode += &format!("M3 S{spindle:.0}\n");
    }
    gcode += &format!("G0 Z{clear:.3}\n");
    let (mut length, mut minutes, mut count) = (0.0, 0.0, 0usize);
    let mut at = Vec3::new(0.0, 0.0, clear);
    for z in &depths {
        for path in &paths {
            let Some(start) = path.first() else { continue };
            let up = Vec3::new(start.x, start.y, clear);
            moves.push(Path { cut: false, points: vec![at, up, Vec3::new(start.x, start.y, *z)] });
            gcode += &format!("G0 X{:.3} Y{:.3}\nG1 Z{z:.3} F{plunge:.0}\n", start.x, start.y);
            minutes += (clear - z) / plunge;
            let mut pts = vec![Vec3::new(start.x, start.y, *z)];
            gcode += &format!("F{feed:.0}\n");
            for q in path.iter().skip(1) {
                let v = Vec3::new(q.x, q.y, *z);
                if let Some(last) = pts.last() {
                    length += last.dist(v);
                    minutes += last.dist(v) / feed;
                }
                gcode += &format!("G1 X{:.3} Y{:.3}\n", q.x, q.y);
                pts.push(v);
            }
            count += pts.len();
            if count > MAX_POINTS {
                return Err(bad(CMD, "the tool path is too long: use a larger stepover or stepdown"));
            }
            let end = pts.last().copied().unwrap_or(up);
            moves.push(Path { cut: true, points: pts });
            gcode += &format!("G0 Z{clear:.3}\n");
            at = Vec3::new(end.x, end.y, clear);
        }
    }
    gcode += "M5\nM30\n";
    let mut result = json!({
        "operation": op,
        "levels": depths.len(),
        "length_mm": length,
        "minutes": minutes,
        "bounds": [[bounds.min.x, bounds.min.y, bounds.min.z], [bounds.max.x, bounds.max.y, bounds.max.z]],
        "paths": moves.iter().map(|m| json!({"cut": m.cut, "points": m.points.iter().map(|q| [q.x, q.y, q.z]).collect::<Vec<_>>()})).collect::<Vec<_>>(),
    });
    match path {
        Some(path) => {
            solidcraft_io::write_atomic(std::path::Path::new(&path), gcode.as_bytes(), false).map_err(|e| EngineError::Other(e.to_string()))?;
            result["path"] = json!(path);
        }
        None => result["gcode"] = json!(gcode),
    }
    Ok(result)
}

#[cfg(test)]
#[path = "cam_tests.rs"]
mod tests;
