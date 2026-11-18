//! Imported mesh bodies: checking their health, repairing them, and the parametric
//! reconstruction of mechanical ones (Convert Mesh).

use serde_json::Value;
use solidcraft_doc::FeatureKind;
use solidcraft_doc::expr::Kind;
use solidcraft_geom::Vec3;
use solidcraft_geom::mesh_repair::{self, MeshCheck, RepairOptions};

use super::{
    CommandSpec,
    features::{add_feature, check_expr},
};
use crate::schema::mesh::{MeshCheckParams, MeshCheckResult, MeshHealth, MeshRepairParams, MeshRepairResult};
use crate::schema::{TypedContract, output_schema_for};
use crate::{
    EngineError, Result, Sel, Session,
    params::{bad, expr, str_},
};

const CHECK_CONTRACT: TypedContract<MeshCheckParams> = TypedContract::new();
const REPAIR_CONTRACT: TypedContract<MeshRepairParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("mesh.check", "Check Mesh", crate::checked!("mesh.check", check))
        .icon("inspect")
        .noundo()
        .contract(&CHECK_CONTRACT)
        .output(output_schema_for::<MeshCheckResult>)
        .params(
            "body?: a mesh body (default: the selected mesh bodies, else every mesh body). What keeps each from enclosing a \
             volume: {bodies: [{body, triangles, vertices, open_edges, holes, non_manifold_edges, flipped_edges, \
             degenerate_triangles, duplicate_triangles, pieces, closed, problems, convert_size_ok, convert_limit, convertible, \
             repair_suggested}], need_repair}. A body with repair_suggested is fixed by mesh.repair",
        ),
    CommandSpec::new("mesh.repair", "Repair Mesh", crate::checked!("mesh.repair", repair))
        .at("SURFACE", "CONVERT")
        .icon("edit")
        .contract(&REPAIR_CONTRACT)
        .output(output_schema_for::<MeshRepairResult>)
        .params(
            "body?: a mesh body from Insert Mesh (default: the selected mesh body, else the design's only one); weld?: mm (vertices closer become one; \
             default a hundred-thousandth of the body's size, at most 0.01 mm); fill_holes?: bool (default true); \
             min_piece_triangles?: drop separate pieces with fewer triangles (default 0). Welds cracks, drops collapsed, \
             repeated and extra triangles, turns the triangles one way, fills the holes and turns the body outward, in the \
             Insert Mesh feature itself (one undo step) → {body, feature, welded_vertices, removed_degenerate, \
             removed_duplicate, removed_non_manifold, removed_pieces, flipped_triangles, filled_holes, added_triangles, \
             open_holes, inverted_pieces, split_edges, unchanged, after: <mesh.check row>}. Then mesh.convert can take a closed body",
        ),
    CommandSpec::new("mesh.convert", "Convert Mesh", convert)
        .icon("import")
        .params("body?: mesh body name (default: the selected mesh body); tolerance?: length expression (default 0.05 mm): reconstruct a closed constant-section mechanical mesh as editable planar and cylindrical faces, with a parametric timeline feature in the mesh body's owning component (the active component must be that component or an ancestor; otherwise activate the named component first); the active component is unchanged; name?"),
];

/// The mesh body to convert: `body`, else the one selected body.
fn target(s: &Session, p: &Value, cmd: &str) -> Result<String> {
    if let Some(name) = str_(p, "body").filter(|b| !b.trim().is_empty()) {
        return Ok(name.to_owned());
    }
    let selected: Vec<&str> = s.selection.iter().filter_map(|x| if let Sel::Body { name } = x { Some(name.as_str()) } else { None }).collect();
    match selected.as_slice() {
        [name] => Ok((*name).to_owned()),
        [] => Err(bad(cmd, "select a mesh body")),
        _ => Err(bad(cmd, "select one mesh body")),
    }
}

fn convert(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "mesh.convert";
    let state = s.model.state();
    let body = target(s, p, cmd)?;
    let source = state.body(&body).ok_or_else(|| bad(cmd, format!("no body `{body}`")))?;
    if !source.body.is_mesh() {
        return Err(bad(cmd, "select a mesh body"));
    }
    let owner = s.doc.model_body_component(source);
    if !s.doc.component_within(owner, s.active_component) {
        let name = s.doc.components.iter().find(|c| c.id == owner).map(|c| c.name.as_str()).unwrap_or(s.doc.name.as_str());
        return Err(bad(cmd, format!("activate component '{name}' first")));
    }
    let tolerance = expr(p, "tolerance").unwrap_or_else(|| "0.05 mm".into());
    check_expr(s, &tolerance, Kind::Length, cmd, "tolerance")?;
    // Conversion edits the component definition, independent of its occurrence placement.
    let active_component = std::mem::replace(&mut s.active_component, owner);
    let active_occurrence_path = s.active_occurrence_path.take();
    let result = add_feature(s, p, FeatureKind::MeshConvert { body: body.into(), tolerance });
    s.active_component = active_component;
    s.active_occurrence_path = active_occurrence_path;
    result
}

/// The health of one mesh body as `mesh.check` reports it.
pub fn health(name: &str, positions: &[Vec3], triangles: &[[u32; 3]]) -> std::result::Result<MeshHealth, String> {
    let c = mesh_repair::check(positions, triangles).map_err(|e| e.to_string())?;
    Ok(health_of(name, &c))
}

fn health_of(name: &str, c: &MeshCheck) -> MeshHealth {
    let limit = solidcraft_kernel::MAX_CONVERT_TRIANGLES;
    let closed = c.is_closed();
    let size_ok = c.triangles <= limit;
    MeshHealth {
        body: name.to_owned(),
        triangles: c.triangles,
        vertices: c.vertices,
        open_edges: c.open_edges,
        holes: c.holes,
        non_manifold_edges: c.non_manifold_edges,
        flipped_edges: c.flipped_edges,
        degenerate_triangles: c.degenerate_triangles,
        duplicate_triangles: c.duplicate_triangles,
        pieces: c.pieces,
        closed,
        problems: c.problems(),
        convert_size_ok: size_ok,
        convert_limit: limit,
        convertible: closed && size_ok,
        repair_suggested: c.problems() > 0,
    }
}

fn body_health(cmd: &str, b: &solidcraft_doc::ModelBody) -> Result<MeshHealth> {
    let (positions, triangles) = b.body.triangle_mesh().ok_or_else(|| bad(cmd, format!("`{}` is not a mesh body", b.name)))?;
    health(&b.name, positions, triangles).map_err(|e| bad(cmd, format!("`{}`: {e}", b.name)))
}

fn check(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "mesh.check";
    let state = s.model.state();
    let named = str_(p, "body").filter(|b| !b.trim().is_empty());
    let picked: Vec<&str> = s.selection.iter().filter_map(|x| if let Sel::Body { name } = x { Some(name.as_str()) } else { None }).collect();
    let picked: Vec<&str> = picked.into_iter().filter(|n| state.body(n).is_some_and(|b| b.body.is_mesh())).collect();
    let mut rows = Vec::new();
    for b in state.bodies.iter().filter(|b| b.body.is_mesh()) {
        let wanted = match named {
            Some(n) => b.name == n,
            None if !picked.is_empty() => picked.contains(&b.name.as_str()),
            None => true,
        };
        if wanted {
            rows.push(body_health(cmd, b)?);
        }
    }
    if let Some(n) = named
        && rows.is_empty()
    {
        return Err(match state.body(n) {
            Some(_) => bad(cmd, format!("`{n}` is not a mesh body")),
            None => bad(cmd, format!("no body `{n}`")),
        });
    }
    let need_repair = rows.iter().filter(|r| r.repair_suggested).count();
    serde_json::to_value(MeshCheckResult { bodies: rows, need_repair }).map_err(|e| EngineError::Other(e.to_string()))
}

/// The Insert Mesh feature that made mesh body `b` and the index of its mesh there.
fn source_of(s: &Session, b: &solidcraft_doc::ModelBody) -> Option<(u64, usize)> {
    let state = s.model.state();
    let triangles = b.body.triangle_mesh().map(|(_, t)| t.len())?;
    // The same triangles as the body has, once read the way Insert Mesh reads them.
    let same = |m: &solidcraft_doc::MeshData| {
        let positions: Vec<Vec3> = m.positions.as_chunks::<3>().0.iter().map(|c| Vec3::new(c[0], c[1], c[2])).collect();
        let tris: Vec<[u32; 3]> = m.triangles.as_chunks::<3>().0.to_vec();
        solidcraft_kernel::mesh_body(&positions, &tris).ok().and_then(|x| x.triangle_mesh().map(|(_, t)| t.len())) == Some(triangles)
    };
    // The body is still the feature's own: its place among the feature's bodies.
    if let Some(f) = s.doc.feature(b.feature)
        && let FeatureKind::MeshImport { meshes, .. } = &f.kind
    {
        let made: Vec<&str> = state.bodies.iter().filter(|x| x.feature == f.id).map(|x| x.name.as_str()).collect();
        if made.len() == meshes.len()
            && let Some(k) = made.iter().position(|n| *n == b.name)
            && meshes.get(k).is_some_and(same)
        {
            return Some((f.id, k));
        }
    }
    // Moved since: the Insert Mesh feature whose mesh carries the body's name.
    let mut found = None;
    for f in &s.doc.features {
        let FeatureKind::MeshImport { meshes, .. } = &f.kind else { continue };
        for (k, m) in meshes.iter().enumerate() {
            let base = f.body_names.get(k).filter(|n| !n.trim().is_empty()).unwrap_or(&m.name);
            if (b.name == *base || b.name.starts_with(base.as_str())) && same(m) {
                if found.is_some() {
                    return None;
                }
                found = Some((f.id, k));
            }
        }
    }
    found
}

fn repair(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "mesh.repair";
    let state = s.model.state();
    let name = match target(s, p, cmd) {
        Ok(name) => name,
        // Nothing picked: the design's only mesh body, if it has one.
        Err(e) if s.selection.is_empty() => {
            let mut meshes = state.bodies.iter().filter(|b| b.body.is_mesh());
            match (meshes.next(), meshes.next()) {
                (Some(only), None) => only.name.clone(),
                _ => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    let b = state.body(&name).ok_or_else(|| bad(cmd, format!("no body `{name}`")))?;
    if !b.body.is_mesh() {
        return Err(bad(cmd, "select a mesh body"));
    }
    let weld = match p.get("weld") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64()
                .filter(|w| w.is_finite() && *w > 0.0 && *w <= 10.0)
                .ok_or_else(|| bad(cmd, "`weld` must be a number of mm above 0, at most 10"))?,
        ),
    };
    let fill_holes = match p.get("fill_holes") {
        None | Some(Value::Null) => true,
        Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "`fill_holes` must be true or false"))?,
    };
    let min_piece_triangles = match p.get("min_piece_triangles") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= mesh_repair::MAX_TRIANGLES)
            .ok_or_else(|| bad(cmd, "`min_piece_triangles` must be a whole number"))?,
    };
    let (feature, k) = source_of(s, b).ok_or_else(|| bad(cmd, format!("`{name}` was not made by Insert Mesh, so it cannot be repaired in place")))?;
    let data = match s.doc.feature(feature).map(|f| &f.kind) {
        Some(FeatureKind::MeshImport { meshes, .. }) => meshes.get(k).cloned(),
        _ => None,
    }
    .ok_or_else(|| bad(cmd, "the Insert Mesh feature changed"))?;
    let positions: Vec<Vec3> = data.positions.as_chunks::<3>().0.iter().map(|c| Vec3::new(c[0], c[1], c[2])).collect();
    let triangles: Vec<[u32; 3]> = data.triangles.as_chunks::<3>().0.to_vec();
    let options = RepairOptions { weld, fill_holes, min_piece_triangles };
    let (points, tris, report) = mesh_repair::repair(&positions, &triangles, &options).map_err(|e| bad(cmd, format!("`{name}`: {e}")))?;
    let unchanged = !report.changed();
    let after = health_of(&name, &mesh_repair::check(&points, &tris).map_err(|e| bad(cmd, e.to_string()))?);
    if !unchanged {
        let flat_points: Vec<f64> = points.iter().flat_map(|p| [p.x, p.y, p.z]).collect();
        let flat_tris: Vec<u32> = tris.iter().flatten().copied().collect();
        if let Some(f) = s.doc_mut().feature_mut(feature)
            && let FeatureKind::MeshImport { meshes, .. } = &mut f.kind
            && let Some(m) = meshes.get_mut(k)
        {
            m.positions = flat_points.into();
            m.triangles = flat_tris.into();
        }
        s.refresh();
        if let Some(r) = s.model.results.iter().find(|r| r.id == feature)
            && let Some(e) = &r.error
        {
            return Err(EngineError::Other(format!("the repaired mesh did not build: {e}")));
        }
    }
    let out = MeshRepairResult {
        body: name,
        feature,
        welded_vertices: report.welded_vertices,
        removed_degenerate: report.removed_degenerate,
        removed_duplicate: report.removed_duplicate,
        removed_non_manifold: report.removed_non_manifold,
        removed_pieces: report.removed_pieces,
        flipped_triangles: report.flipped_triangles,
        filled_holes: report.filled_holes,
        added_triangles: report.added_triangles,
        open_holes: report.open_holes,
        inverted_pieces: report.inverted_pieces,
        split_edges: report.split_edges,
        unchanged,
        after,
    };
    serde_json::to_value(out).map_err(|e| EngineError::Other(e.to_string()))
}
