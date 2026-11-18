//! Contracts and result types for the mesh health commands in `cmd/mesh.rs`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Say what keeps mesh bodies from enclosing a volume, so Convert Mesh can take them.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MeshCheckParams {
    /// One mesh body by name. Default: the selected mesh bodies, else every mesh body.
    #[serde(default)]
    pub body: Option<String>,
}

/// One mesh body's health.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct MeshHealth {
    /// The body's name.
    pub body: String,
    pub triangles: usize,
    pub vertices: usize,
    /// Sides with only one triangle: the edges of holes.
    pub open_edges: usize,
    /// Separate rings of open sides.
    pub holes: usize,
    /// Sides shared by more than two triangles.
    pub non_manifold_edges: usize,
    /// Sides whose two triangles disagree about which way they face.
    pub flipped_edges: usize,
    /// Triangles with no area.
    pub degenerate_triangles: usize,
    /// Triangles repeated on the same corners.
    pub duplicate_triangles: usize,
    /// Separate pieces.
    pub pieces: usize,
    /// The mesh encloses a volume (every side shared by two triangles running it opposite ways).
    pub closed: bool,
    /// What mesh.repair can fix (open, overfull, flipped, collapsed and repeated): 0 when none.
    pub problems: usize,
    /// It is small enough for Convert Mesh (at most `convert_limit` triangles).
    pub convert_size_ok: bool,
    /// The most triangles Convert Mesh takes.
    pub convert_limit: usize,
    /// Convert Mesh can be tried as it is (closed and small enough). It still refuses shapes
    /// that are not one profile extruded straight.
    pub convertible: bool,
    /// mesh.repair would help: `problems` > 0.
    pub repair_suggested: bool,
}

/// What `mesh.check` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MeshCheckResult {
    /// Each mesh body checked, in the model's order.
    pub bodies: Vec<MeshHealth>,
    /// Bodies that mesh.repair would help.
    pub need_repair: usize,
}

/// Repair a mesh body inserted with Insert Mesh: weld cracks, drop collapsed, repeated and
/// extra triangles, turn triangles one way, fill holes and turn it outward. One undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MeshRepairParams {
    /// The mesh body. Default: the one selected mesh body.
    #[serde(default)]
    pub body: Option<String>,
    /// Vertices closer than this many mm become one. Default: a hundred-thousandth of the
    /// body's size, at most 0.01 mm.
    #[serde(default)]
    pub weld: Option<f64>,
    /// Fill holes (default true).
    #[serde(default)]
    pub fill_holes: Option<bool>,
    /// Drop separate pieces with fewer triangles than this (default 0: keep them all).
    #[serde(default)]
    pub min_piece_triangles: Option<u64>,
}

/// What `mesh.repair` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MeshRepairResult {
    /// The repaired body.
    pub body: String,
    /// The Insert Mesh feature whose mesh was replaced.
    pub feature: u64,
    pub welded_vertices: usize,
    pub removed_degenerate: usize,
    pub removed_duplicate: usize,
    pub removed_non_manifold: usize,
    pub removed_pieces: usize,
    pub flipped_triangles: usize,
    pub filled_holes: usize,
    pub added_triangles: usize,
    /// Holes left open.
    pub open_holes: usize,
    pub inverted_pieces: usize,
    /// Open sides split where a neighbour's corner lies on them (T-junctions), closing the crack.
    pub split_edges: usize,
    /// Nothing needed fixing: the design is unchanged.
    pub unchanged: bool,
    /// The body's health after the repair.
    pub after: MeshHealth,
}
