//! Simple static stress check (`inspect.stress`): how a part bends and where it is most
//! stressed under one load, before it is made. Linear elastic, small displacements: the visible
//! bodies are filled with equal cubes (eight-node hexahedra), the picked faces are held fixed,
//! a force is spread over the picked load faces, and the stiffness equations are solved by
//! preconditioned conjugate gradients without assembling the matrix. An estimate for
//! comparing designs and finding weak spots, not a certified analysis: cubes round off
//! curved faces and sharp inside corners read high. Read-only: the design does not change.

use serde_json::{Value, json};
use solidcraft_geom::{Mesh, Vec3};

use super::CommandSpec;
use crate::params::{bad, vec3};
use crate::{Result, Session};

const CMD: &str = "inspect.stress";
/// Most cubes one study may have (and so the most memory and time it takes).
const MAX_CELLS: usize = 120_000;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Stress Study", study).at("SOLID", "INSPECT").icon("inspect").noundo().params(
    "fixed: [[x,y,z]] points on the faces held still; load: [[x,y,z]] points on the faces the force acts on; force: [fx,fy,fz] \
     newtons, the total spread over the load faces; material?: steel|stainless|aluminum|titanium|brass|abs|pla|petg|nylon|wood \
     (default: from the body's material, else aluminum) or {e_mpa, poisson, yield_mpa}; resolution?: cubes along the longest \
     side, 6…80 (default 30). → {max_von_mises_mpa, at, max_displacement_mm, safety_factor, material, cell_mm, cells: \
     [[x,y,z,von_mises_mpa]], fixed_nodes, load_nodes, iterations, converged}",
)];

/// Generic textbook values: Young's modulus (MPa), Poisson's ratio, yield strength (MPa).
const MATERIALS: [(&str, f64, f64, f64); 10] = [
    ("steel", 200_000.0, 0.29, 250.0),
    ("stainless", 193_000.0, 0.29, 215.0),
    ("aluminum", 69_000.0, 0.33, 276.0),
    ("titanium", 114_000.0, 0.34, 880.0),
    ("brass", 100_000.0, 0.34, 200.0),
    ("abs", 2_100.0, 0.35, 40.0),
    ("pla", 3_500.0, 0.36, 50.0),
    ("petg", 2_100.0, 0.38, 50.0),
    ("nylon", 2_700.0, 0.39, 45.0),
    ("wood", 9_000.0, 0.30, 40.0),
];

#[derive(Clone, Debug)]
struct Material {
    name: String,
    e: f64,
    nu: f64,
    yield_mpa: f64,
}

fn material_named(name: &str) -> Option<Material> {
    let n = name.to_lowercase();
    let alias = [
        ("alumin", "aluminum"),
        ("stainless", "stainless"),
        ("inox", "stainless"),
        ("steel", "steel"),
        ("aço", "steel"),
        ("aco", "steel"),
        ("titan", "titanium"),
        ("brass", "brass"),
        ("latão", "brass"),
        ("abs", "abs"),
        ("pla", "pla"),
        ("petg", "petg"),
        ("nylon", "nylon"),
        ("wood", "wood"),
        ("madeira", "wood"),
    ];
    let key = alias.iter().find(|(k, _)| n.contains(k)).map(|(_, v)| *v)?;
    MATERIALS.iter().find(|m| m.0 == key).map(|m| Material { name: m.0.to_string(), e: m.1, nu: m.2, yield_mpa: m.3 })
}

fn points(p: &Value, key: &str) -> Result<Vec<Vec3>> {
    let list = p.get(key).and_then(Value::as_array).ok_or_else(|| bad(CMD, format!("`{key}` must be a list of [x,y,z] points on faces")))?;
    if list.is_empty() || list.len() > 64 {
        return Err(bad(CMD, format!("`{key}` must name 1…64 face points")));
    }
    list.iter().map(|v| vec3(v).filter(|q| q.is_finite()).ok_or_else(|| bad(CMD, format!("`{key}` must be a list of [x,y,z] points")))).collect()
}

/// The closest point to `p` on triangle `abc` (Ericson, Real-Time Collision Detection, 5.1.5).
fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// The triangles of the faces under `picks` (on any of `meshes`).
fn face_triangles(meshes: &[std::sync::Arc<Mesh>], picks: &[Vec3], what: &str) -> Result<Vec<[Vec3; 3]>> {
    let mut out = Vec::new();
    for pick in picks {
        let mut found: Option<(f64, usize, u32)> = None;
        for (mi, m) in meshes.iter().enumerate() {
            let tol = (m.bounds().diagonal() * 1e-4).max(1e-4);
            for (i, t) in m.triangles.iter().enumerate() {
                let Some([a, b, c]) = m.tri(t) else { continue };
                let d = closest_on_triangle(*pick, a, b, c).dist(*pick);
                if d <= tol && found.is_none_or(|f| d < f.0) {
                    found = Some((d, mi, m.tri_face.get(i).copied().unwrap_or(0)));
                }
            }
        }
        let (_, mi, face) = found.ok_or_else(|| bad(CMD, format!("no face under the {what} point {:?}", [pick.x, pick.y, pick.z])))?;
        let m = &meshes[mi];
        for (t, f) in m.triangles.iter().zip(&m.tri_face) {
            if *f == face
                && let Some(tri) = m.tri(t)
            {
                out.push(tri);
            }
        }
    }
    Ok(out)
}

/// Natural coordinates of the hexahedron's corners.
const CORNERS: [[f64; 3]; 8] = [
    [-1.0, -1.0, -1.0],
    [1.0, -1.0, -1.0],
    [1.0, 1.0, -1.0],
    [-1.0, 1.0, -1.0],
    [-1.0, -1.0, 1.0],
    [1.0, -1.0, 1.0],
    [1.0, 1.0, 1.0],
    [-1.0, 1.0, 1.0],
];

/// The shape functions' derivatives in x, y, z at natural point `xi` of a cube of side `h`.
fn gradients(xi: [f64; 3], h: f64) -> [[f64; 3]; 8] {
    let mut g = [[0.0; 3]; 8];
    for (n, c) in CORNERS.iter().enumerate() {
        let f = |i: usize| 1.0 + c[i] * xi[i];
        g[n] = [c[0] * f(1) * f(2) / 8.0 * 2.0 / h, c[1] * f(0) * f(2) / 8.0 * 2.0 / h, c[2] * f(0) * f(1) / 8.0 * 2.0 / h];
    }
    g
}

/// Strain-displacement matrix (6 × 24) from the gradients.
fn strain_matrix(g: &[[f64; 3]; 8]) -> [[f64; 24]; 6] {
    let mut b = [[0.0; 24]; 6];
    for (n, d) in g.iter().enumerate() {
        let c = 3 * n;
        b[0][c] = d[0];
        b[1][c + 1] = d[1];
        b[2][c + 2] = d[2];
        b[3][c] = d[1];
        b[3][c + 1] = d[0];
        b[4][c + 1] = d[2];
        b[4][c + 2] = d[1];
        b[5][c] = d[2];
        b[5][c + 2] = d[0];
    }
    b
}

fn elasticity(e: f64, nu: f64) -> [[f64; 6]; 6] {
    let k = e / ((1.0 + nu) * (1.0 - 2.0 * nu));
    let mut d = [[0.0; 6]; 6];
    for (i, row) in d.iter_mut().take(3).enumerate() {
        for (j, v) in row.iter_mut().take(3).enumerate() {
            *v = k * if i == j { 1.0 - nu } else { nu };
        }
    }
    for (i, row) in d.iter_mut().enumerate().skip(3) {
        row[i] = k * (1.0 - 2.0 * nu) / 2.0;
    }
    d
}

/// The element stiffness matrix of a cube of side `h` (2 × 2 × 2 Gauss points).
fn element_stiffness(h: f64, d: &[[f64; 6]; 6]) -> Vec<f64> {
    let mut k = vec![0.0; 24 * 24];
    let g = 1.0 / 3f64.sqrt();
    let w = (h / 2.0).powi(3);
    for gp in CORNERS {
        let b = strain_matrix(&gradients([gp[0] * g, gp[1] * g, gp[2] * g], h));
        let mut db = [[0.0; 24]; 6];
        for i in 0..6 {
            for j in 0..24 {
                db[i][j] = (0..6).map(|m| d[i][m] * b[m][j]).sum();
            }
        }
        for i in 0..24 {
            for j in 0..24 {
                k[i * 24 + j] += w * (0..6).map(|m| b[m][i] * db[m][j]).sum::<f64>();
            }
        }
    }
    k
}

fn study(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(o) = p.as_object()
        && let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "fixed" | "load" | "force" | "material" | "resolution"))
    {
        return Err(bad(CMD, format!("unknown parameter `{k}`")));
    }
    let fixed = points(p, "fixed")?;
    let load = points(p, "load")?;
    let force = p
        .get("force")
        .and_then(vec3)
        .filter(|f| f.is_finite() && f.len() > 0.0 && f.len() < 1e9)
        .ok_or_else(|| bad(CMD, "`force` must be a non-zero [fx,fy,fz] in newtons"))?;
    let resolution = match p.get("resolution") {
        None | Some(Value::Null) => 30usize,
        Some(v) => match v.as_f64().filter(|n| n.fract() == 0.0 && (6.0..=80.0).contains(n)) {
            Some(n) => n as usize,
            None => return Err(bad(CMD, "`resolution` must be a whole number 6…80")),
        },
    };
    let st = s.world_state();
    let bodies: Vec<&solidcraft_doc::ModelBody> = st.bodies.iter().filter(|b| s.body_visible(&b.name)).collect();
    if bodies.is_empty() {
        return Err(bad(CMD, "there is no visible body to study"));
    }
    let material = match p.get("material") {
        None | Some(Value::Null) => bodies
            .iter()
            .find_map(|b| material_named(&s.doc.body_material(&b.name)))
            .unwrap_or_else(|| material_named("aluminum").unwrap_or(Material { name: "aluminum".into(), e: 69_000.0, nu: 0.33, yield_mpa: 276.0 })),
        Some(Value::String(n)) => MATERIALS
            .iter()
            .find(|m| m.0 == n.as_str())
            .map(|m| Material { name: m.0.to_string(), e: m.1, nu: m.2, yield_mpa: m.3 })
            .ok_or_else(|| bad(CMD, "unknown `material`: steel, stainless, aluminum, titanium, brass, abs, pla, petg, nylon or wood"))?,
        Some(Value::Object(o)) => {
            let get = |k: &str| o.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
            let e = get("e_mpa").filter(|e| *e > 0.0 && *e < 1e7);
            let nu = get("poisson").filter(|n| (0.0..0.49).contains(n));
            let y = get("yield_mpa").filter(|y| *y > 0.0 && *y < 1e6);
            match (e, nu, y) {
                (Some(e), Some(nu), Some(y)) => Material { name: "custom".into(), e, nu, yield_mpa: y },
                _ => return Err(bad(CMD, "a custom `material` needs e_mpa > 0, poisson 0…0.49 and yield_mpa > 0")),
            }
        }
        Some(_) => return Err(bad(CMD, "`material` must be a name or {e_mpa, poisson, yield_mpa}")),
    };
    let meshes: Vec<std::sync::Arc<Mesh>> = bodies.iter().map(|b| b.mesh()).collect();
    let fixed_tris = face_triangles(&meshes, &fixed, "fixed")?;
    let load_tris = face_triangles(&meshes, &load, "load")?;
    let bounds = meshes.iter().fold(solidcraft_geom::Aabb3::EMPTY, |b, m| b.union(&m.bounds()));
    let size = bounds.max - bounds.min;
    let longest = size.x.max(size.y).max(size.z);
    if !(longest.is_finite() && longest > 0.0) {
        return Err(bad(CMD, "the bodies have no size"));
    }
    let h = longest / resolution as f64;
    let n = [((size.x / h).ceil() as usize).max(1), ((size.y / h).ceil() as usize).max(1), ((size.z / h).ceil() as usize).max(1)];
    if n[0] * n[1] * n[2] > MAX_CELLS * 8 {
        return Err(bad(CMD, "the part is too long and thin for this resolution: lower `resolution`"));
    }
    // Fill: a cube is solid when its centre is inside a body.
    let indexes: Vec<solidcraft_geom::InsideIndex<'_>> = meshes.iter().map(|m| m.inside_index()).collect();
    let centre = |i: usize, j: usize, k: usize| bounds.min + Vec3::new((i as f64 + 0.5) * h, (j as f64 + 0.5) * h, (k as f64 + 0.5) * h);
    let mut cells: Vec<[usize; 3]> = Vec::new();
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                let c = centre(i, j, k);
                if indexes.iter().any(|x| x.contains(c)) {
                    cells.push([i, j, k]);
                }
            }
        }
    }
    if cells.is_empty() {
        return Err(bad(CMD, "the part is thinner than one cube: raise `resolution`"));
    }
    if cells.len() > MAX_CELLS {
        return Err(bad(CMD, "too many cubes: lower `resolution`"));
    }
    // Nodes in use, numbered.
    let node_key = |i: usize, j: usize, k: usize| (k * (n[1] + 1) + j) * (n[0] + 1) + i;
    let mut node_index = std::collections::HashMap::new();
    let mut node_pos: Vec<Vec3> = Vec::new();
    let mut elems: Vec<[usize; 8]> = Vec::with_capacity(cells.len());
    for [i, j, k] in &cells {
        let mut e = [0usize; 8];
        for (c, corner) in CORNERS.iter().enumerate() {
            let (a, b, d) = (i + usize::from(corner[0] > 0.0), j + usize::from(corner[1] > 0.0), k + usize::from(corner[2] > 0.0));
            let key = node_key(a, b, d);
            let len = node_pos.len();
            let id = *node_index.entry(key).or_insert(len);
            if id == len {
                node_pos.push(bounds.min + Vec3::new(a as f64 * h, b as f64 * h, d as f64 * h));
            }
            e[c] = id;
        }
        elems.push(e);
    }
    let dofs = node_pos.len() * 3;
    // Supports and loads: nodes within a cube's reach of the picked faces' triangles.
    let near = |q: Vec3, tris: &[[Vec3; 3]]| tris.iter().any(|[a, b, c]| closest_on_triangle(q, *a, *b, *c).dist(q) <= h * 0.75);
    let fixed_nodes: Vec<usize> = (0..node_pos.len()).filter(|i| near(node_pos[*i], &fixed_tris)).collect();
    let load_nodes: Vec<usize> = (0..node_pos.len()).filter(|i| near(node_pos[*i], &load_tris) && !fixed_nodes.contains(i)).collect();
    if fixed_nodes.is_empty() {
        return Err(bad(CMD, "no part of the body touches the fixed faces at this resolution"));
    }
    if load_nodes.is_empty() {
        return Err(bad(CMD, "no part of the body touches the load faces at this resolution (or they are the fixed faces)"));
    }
    let mut held = vec![false; dofs];
    for i in &fixed_nodes {
        for d in 0..3 {
            held[3 * i + d] = true;
        }
    }
    let mut f = vec![0.0; dofs];
    let share = force * (1.0 / load_nodes.len() as f64);
    for i in &load_nodes {
        f[3 * i] = share.x;
        f[3 * i + 1] = share.y;
        f[3 * i + 2] = share.z;
    }
    let d = elasticity(material.e, material.nu);
    let ke = element_stiffness(h, &d);
    let apply = |u: &[f64], out: &mut [f64]| {
        out.iter_mut().for_each(|x| *x = 0.0);
        let mut ue = [0.0; 24];
        for e in &elems {
            for (c, node) in e.iter().enumerate() {
                for k in 0..3 {
                    ue[3 * c + k] = u[3 * node + k];
                }
            }
            for (c, node) in e.iter().enumerate() {
                for k in 0..3 {
                    let row = &ke[(3 * c + k) * 24..(3 * c + k + 1) * 24];
                    out[3 * node + k] += row.iter().zip(&ue).map(|(a, b)| a * b).sum::<f64>();
                }
            }
        }
        for (o, h) in out.iter_mut().zip(&held) {
            if *h {
                *o = 0.0;
            }
        }
    };
    // Jacobi preconditioner: the assembled diagonal.
    let mut diag = vec![0.0; dofs];
    for e in &elems {
        for (c, node) in e.iter().enumerate() {
            for k in 0..3 {
                diag[3 * node + k] += ke[(3 * c + k) * 25];
            }
        }
    }
    for (i, f) in f.iter_mut().enumerate() {
        if held[i] {
            *f = 0.0;
        }
    }
    let mut u = vec![0.0; dofs];
    let mut r = f.clone();
    let precondition =
        |r: &[f64]| -> Vec<f64> { r.iter().zip(&diag).zip(&held).map(|((r, d), h)| if *h || *d <= 0.0 { 0.0 } else { r / d }).collect() };
    let mut z = precondition(&r);
    let mut dir = z.clone();
    let mut rz: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
    let norm0 = f.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-30);
    let mut ad = vec![0.0; dofs];
    let mut iterations = 0;
    let mut converged = false;
    let max_iter = (dofs * 2).clamp(200, 6000);
    while iterations < max_iter {
        apply(&dir, &mut ad);
        let dad: f64 = dir.iter().zip(&ad).map(|(a, b)| a * b).sum();
        if !(dad.is_finite() && dad > 0.0) {
            break;
        }
        let alpha = rz / dad;
        for i in 0..dofs {
            u[i] += alpha * dir[i];
            r[i] -= alpha * ad[i];
        }
        iterations += 1;
        if r.iter().map(|x| x * x).sum::<f64>().sqrt() / norm0 < 1e-7 {
            converged = true;
            break;
        }
        z = precondition(&r);
        let rz_new: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
        let beta = rz_new / rz;
        rz = rz_new;
        for i in 0..dofs {
            dir[i] = z[i] + beta * dir[i];
        }
    }
    // Stresses at each cube's centre.
    let b0 = strain_matrix(&gradients([0.0; 3], h));
    let mut out_cells = Vec::with_capacity(elems.len());
    let mut max_vm = 0.0;
    let mut max_at = Vec3::ZERO;
    for (e, [i, j, k]) in elems.iter().zip(&cells) {
        let mut ue = [0.0; 24];
        for (c, node) in e.iter().enumerate() {
            for q in 0..3 {
                ue[3 * c + q] = u[3 * node + q];
            }
        }
        let strain: Vec<f64> = (0..6).map(|r| (0..24).map(|c| b0[r][c] * ue[c]).sum()).collect();
        let sg: Vec<f64> = (0..6).map(|r| (0..6).map(|c| d[r][c] * strain[c]).sum()).collect();
        let vm = (0.5 * ((sg[0] - sg[1]).powi(2) + (sg[1] - sg[2]).powi(2) + (sg[2] - sg[0]).powi(2))
            + 3.0 * (sg[3].powi(2) + sg[4].powi(2) + sg[5].powi(2)))
        .sqrt();
        let c = centre(*i, *j, *k);
        if vm > max_vm {
            max_vm = vm;
            max_at = c;
        }
        out_cells.push(json!([c.x, c.y, c.z, vm]));
    }
    let max_disp = (0..node_pos.len()).map(|i| Vec3::new(u[3 * i], u[3 * i + 1], u[3 * i + 2]).len()).fold(0.0, f64::max);
    Ok(json!({
        "max_von_mises_mpa": max_vm,
        "at": [max_at.x, max_at.y, max_at.z],
        "max_displacement_mm": max_disp,
        "safety_factor": if max_vm > 0.0 { material.yield_mpa / max_vm } else { f64::MAX.min(1e9) },
        "material": {"name": material.name, "e_mpa": material.e, "poisson": material.nu, "yield_mpa": material.yield_mpa},
        "cell_mm": h,
        "cells": out_cells,
        "fixed_nodes": fixed_nodes.len(),
        "load_nodes": load_nodes.len(),
        "iterations": iterations,
        "converged": converged,
    }))
}

#[cfg(test)]
#[path = "stress_tests.rs"]
mod tests;
