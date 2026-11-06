//! Offline, geometry-based selection suggestions: from a few picked examples (or a direct rule
//! such as "edges parallel to this axis"), the other edges, faces or vertices of a body that
//! follow the same geometric rule.
//!
//! Everything here reads the body's B-rep in model space: its edges (with the faces each one
//! bounds), the analytic surfaces of those faces and, for which side of an edge is solid, the
//! outward triangles that touch it. Nothing depends on the camera, on a network or on a trained
//! model, so orbiting the view never changes a result and the same input always gives the same
//! answer.
//!
//! - Straight edges are compared by unit direction with `|dot|`, so an edge's endpoint order
//!   never matters. A rule's "height" is measured along its own direction (the examples', or the
//!   reference the user chose), never along world Z, so a part rotated away from Z matches the
//!   same physical corners.
//! - A sharp corner is concave (an inside corner, such as a pocket's) or convex (an outside one).
//!   Smooth joins, the seams of periodic surfaces and open (sheet) edges never match a corner
//!   rule; nothing a fillet cannot round is suggested.
//! - When the examples' neighbourhood differs from a candidate's only in its walls (a straight
//!   rib meeting a cylindrical screw boss), the candidate goes into its own group with a reason,
//!   so the user decides about it deliberately.
//! - Pattern instances come from feature history where the face names carry it (`@F<n>.<i>`),
//!   and otherwise from congruent geometry, so an imported solid without history still works.
//!
//! The analysis of a body ([`Facts`]) is computed once and reused for every request on that
//! body; a request is then a filter over it.

use std::collections::BTreeSet;

use solidcraft_doc::ModelBody;
use solidcraft_geom::Mesh;
use solidcraft_geom::Vec3;

/// What kind of entity the selection field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Edges,
    Faces,
    Vertices,
}

/// The rule a request asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// Work out from the examples which rules explain them, and offer each with its count.
    #[default]
    Infer,
    /// Straight edges parallel (or antiparallel) to the reference direction.
    Parallel,
    /// Straight edges along the normal of the reference plane.
    NormalToPlane,
    /// Straight edges whose direction lies in (is parallel to) the reference plane.
    ParallelToPlane,
    /// Edges whose corner matches an example's: direction, inside or outside, the walls beside
    /// it and its extent along its direction.
    MatchingCorners,
    /// The instances of the examples in a pattern (history first, then congruent geometry).
    PatternInstances,
}

/// Where candidates are looked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// The whole body the examples are on.
    #[default]
    Body,
    /// Only edges made or changed by the feature the examples share.
    Feature,
    /// Edges that meet this support face at one of its vertices without bounding it.
    MeetingFace(usize),
    /// The edges bounding this face.
    FaceBoundary(usize),
}

/// One request: a rule over a body, with its examples and reference.
#[derive(Clone, Debug)]
pub struct Request {
    pub target: Target,
    pub rule: Rule,
    /// Indices of the examples (edges, faces or vertices of [`Facts`], by `target`).
    pub examples: Vec<usize>,
    /// The reference direction: an axis for [`Rule::Parallel`], a plane normal for the plane
    /// rules. `None`: the examples' own direction.
    pub reference: Option<Vec3>,
    pub scope: Scope,
    /// Angular tolerance (radians).
    pub angle_tol: f64,
}

impl Request {
    pub fn new(target: Target, rule: Rule, examples: Vec<usize>) -> Request {
        Request { target, rule, examples, reference: None, scope: Scope::Body, angle_tol: DEFAULT_ANGLE_TOL }
    }
}

/// One degree: directions closer than this are the same direction.
pub const DEFAULT_ANGLE_TOL: f64 = std::f64::consts::PI / 180.0;

/// What an alternative selects, for its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Inside (concave) corners like the examples, at their height.
    InsideCorners,
    /// Outside (convex) corners like the examples, at their height.
    OutsideCorners,
    /// Inside corners in the examples' direction, at any height and between any walls.
    InsideCornersAnyHeight,
    /// Outside corners in the examples' direction, at any height and between any walls.
    OutsideCornersAnyHeight,
    /// Every sharp straight edge parallel to the examples or the reference.
    AllParallel,
    /// Straight edges along the reference plane's normal.
    NormalToPlane,
    /// Straight edges lying parallel to the reference plane.
    ParallelToPlane,
    /// Circular edges like the examples (radius, axis, side and height).
    MatchingCircles,
    /// Circular edges with the examples' radius and axis at any height.
    CirclesAnyHeight,
    /// Other curves congruent with the examples.
    MatchingEdges,
    /// The examples' instances in a pattern feature (from history).
    PatternInstances,
    /// Congruent copies of the examples (from geometry, for parts without history).
    CongruentCopies,
    /// Faces like the examples: surface, orientation, size and boundary.
    MatchingFaces,
    /// Faces of the examples' surface type facing the same way (or around the same axis).
    FacesSameOrientation,
    /// Vertices whose corner (incident edges and their sides) matches an example's.
    MatchingVertices,
    /// Vertices with as many inside and outside edges as an example, in any direction.
    VerticesSameValence,
}

/// Why a group is shown apart from the main suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Same direction and height; one adjacent wall is cylindrical (a rib meeting a boss).
    CylindricalWall,
    /// Same direction and height; the walls beside it are of other surface types.
    OtherWalls,
    /// Same direction, height and walls; the walls meet at another angle.
    OtherAngle,
}

/// What a group of an alternative is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The rule's own matches: included unless the user says otherwise.
    Main,
    /// Compatible matches whose surroundings differ (see the reason): shown, left out until the
    /// user includes them.
    Related,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub role: Role,
    pub reason: Option<Reason>,
    /// Indices of the entities, sorted, each once (across the alternative's groups too).
    pub items: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alternative {
    pub kind: Kind,
    pub groups: Vec<Group>,
}

impl Alternative {
    /// The main group's count (what the rule itself selects).
    pub fn count(&self) -> usize {
        self.groups.iter().filter(|g| g.role == Role::Main).map(|g| g.items.len()).sum()
    }

    pub fn main(&self) -> &[usize] {
        self.groups.iter().find(|g| g.role == Role::Main).map_or(&[], |g| g.items.as_slice())
    }
}

/// The answer to a request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// Narrowest first; the first is the one to show.
    pub alternatives: Vec<Alternative>,
    /// The direction the rule measured along (its "vertical"), when it had one.
    pub direction: Option<Vec3>,
    /// Why there is nothing to offer, when there is not.
    pub problem: Option<Problem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// No examples and no reference.
    NoExamples,
    /// The rule needs a straight edge, an axis or a plane to measure from.
    NoReference,
    /// An example is not on this body (or out of range).
    UnknownExample,
    /// The examples are of a kind this rule does not take (a curve for a direction rule).
    WrongKind,
}

// ---------------------------------------------------------------------------------------------
// The analysis of one body.

/// The analytic surface type of a face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Surface {
    Plane,
    Cylinder,
    Cone,
    Sphere,
    Torus,
    Other,
}

impl Surface {
    fn curved(self) -> bool {
        matches!(self, Surface::Cylinder | Surface::Cone | Surface::Sphere | Surface::Torus)
    }
}

/// Which side of an edge the solid is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    /// An inside corner (the faces make a valley).
    Concave,
    /// An outside corner (a ridge).
    Convex,
    /// The faces meet tangentially: nothing to round.
    Smooth,
    /// A seam of one periodic surface, or a display split: not a corner at all.
    Seam,
    /// A free edge of a sheet: one face.
    Open,
}

impl Corner {
    pub fn sharp(self) -> bool {
        matches!(self, Corner::Concave | Corner::Convex)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// A straight edge; `dir` is a unit vector (its sign carries no meaning).
    Line {
        dir: Vec3,
    },
    Circle {
        center: Vec3,
        axis: Vec3,
        radius: f64,
    },
    Other,
}

#[derive(Clone, Debug)]
pub struct EdgeFacts {
    pub curve: Curve,
    pub faces: Vec<u32>,
    pub corner: Corner,
    /// The angle between the outward normals of the two faces where they meet (radians).
    pub turn: f64,
    /// The surface types of the faces beside it, sorted.
    pub walls: Vec<Surface>,
    pub length: f64,
    pub ends: [Vec3; 2],
    pub mid: Vec3,
}

#[derive(Clone, Debug)]
pub struct FaceFacts {
    pub surface: Surface,
    /// Outward unit normal of a plane; the axis of a cylinder, cone or torus (sign-free).
    pub dir: Option<Vec3>,
    /// A cylinder's or sphere's radius.
    pub radius: Option<f64>,
    /// A curved face bulging outward (a boss), not inward (a hole).
    pub convex: bool,
    /// A point on a cylinder's axis, or a sphere's centre.
    pub origin: Option<Vec3>,
    pub area: f64,
    pub centroid: Vec3,
    /// A point on the face (the centre of its largest triangle), for picking it.
    pub point: Vec3,
    pub edges: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct VertexFacts {
    pub point: Vec3,
    pub edges: Vec<usize>,
}

/// Everything recognition needs about one body, computed once.
#[derive(Clone, Debug)]
pub struct Facts {
    pub edges: Vec<EdgeFacts>,
    pub faces: Vec<FaceFacts>,
    pub vertices: Vec<VertexFacts>,
    /// Per edge, the indices of its two end vertices (one for a closed edge).
    pub edge_vertices: Vec<Vec<usize>>,
    /// Edge names from history (`<face>|<face>`), when the body has them.
    pub names: Option<Vec<String>>,
    /// The linear tolerance used (model units, mm).
    pub tol: f64,
}

/// Analyse a body of the model, with its history names.
pub fn analyse_body(b: &ModelBody) -> Facts {
    let mesh = b.mesh();
    let surfaces: Vec<Option<solidcraft_kernel::FaceSurface>> = if b.body.is_mesh() {
        Vec::new()
    } else {
        let count = mesh.tri_face.iter().map(|f| *f as usize + 1).max().unwrap_or(0);
        (0..count).map(|f| solidcraft_kernel::face_surface(&b.body, f)).collect()
    };
    let names = (!b.body.is_mesh()).then(|| solidcraft_doc::naming::edge_names(b));
    analyse(&mesh, &surfaces, names)
}

/// Analyse a tessellated B-rep body: `surfaces` per face (missing: not analytic).
pub fn analyse(mesh: &Mesh, surfaces: &[Option<solidcraft_kernel::FaceSurface>], names: Option<Vec<String>>) -> Facts {
    let size = mesh.bounds().diagonal();
    let tol = if size.is_finite() { (size * 1e-6).max(1e-6) } else { 1e-6 };
    let face_count = mesh.tri_face.iter().map(|f| *f as usize + 1).max().unwrap_or(0).max(surfaces.len());
    // Triangles by face, with their outward unit normals and areas.
    let mut tris: Vec<Vec<usize>> = vec![Vec::new(); face_count];
    for (t, f) in mesh.tri_face.iter().enumerate() {
        if let Some(list) = tris.get_mut(*f as usize) {
            list.push(t);
        }
    }
    let corners = |t: usize| -> Option<[Vec3; 3]> {
        let tri = mesh.triangles.get(t)?;
        Some([*mesh.positions.get(tri[0] as usize)?, *mesh.positions.get(tri[1] as usize)?, *mesh.positions.get(tri[2] as usize)?])
    };
    let mut faces: Vec<FaceFacts> = (0..face_count)
        .map(|f| {
            let mut area = 0.0;
            let mut centroid = Vec3::ZERO;
            let mut normal = Vec3::ZERO;
            let mut point = (0.0, Vec3::ZERO);
            for &t in tris.get(f).map(Vec::as_slice).unwrap_or(&[]) {
                if let Some([a, b, c]) = corners(t) {
                    let n = (b - a).cross(c - a);
                    let ar = n.len() * 0.5;
                    if ar > point.0 {
                        point = (ar, (a + b + c) * (1.0 / 3.0));
                    }
                    area += ar;
                    centroid = centroid + (a + b + c) * (ar / 3.0);
                    normal = normal + n;
                }
            }
            let centroid = if area > 0.0 { centroid * (1.0 / area) } else { centroid };
            let (surface, dir, radius, convex, origin) = match surfaces.get(f).copied().flatten() {
                Some(solidcraft_kernel::FaceSurface::Plane { normal: n, .. }) => {
                    // The mesh's winding says which way is out.
                    let n = n.vec();
                    let n = if normal.dot(n) < 0.0 { -n } else { n };
                    (Surface::Plane, Some(n), None, false, None)
                }
                Some(solidcraft_kernel::FaceSurface::Cylinder { origin, axis, radius }) => {
                    let a = axis.vec();
                    let radial = centroid - origin - a * (centroid - origin).dot(a);
                    let convex = face_bulges(&tris, f, &corners, |p| {
                        let r = p - origin - a * (p - origin).dot(a);
                        r.normalized().unwrap_or(radial)
                    });
                    (Surface::Cylinder, Some(a), Some(radius), convex, Some(origin))
                }
                Some(solidcraft_kernel::FaceSurface::Cone { axis, .. }) => (Surface::Cone, Some(axis.vec()), None, false, None),
                Some(solidcraft_kernel::FaceSurface::Sphere { center, radius }) => {
                    let convex = face_bulges(&tris, f, &corners, |p| (p - center).normalized().unwrap_or(Vec3::Z));
                    (Surface::Sphere, None, Some(radius), convex, Some(center))
                }
                Some(solidcraft_kernel::FaceSurface::Torus { axis, .. }) => (Surface::Torus, Some(axis.vec()), None, false, None),
                None => (Surface::Other, None, None, false, None),
            };
            FaceFacts { surface, dir, radius, convex, origin, area, centroid, point: point.1, edges: Vec::new() }
        })
        .collect();
    let mut edges = Vec::with_capacity(mesh.edges.len());
    for (e, line) in mesh.edges.iter().enumerate() {
        let fs: Vec<u32> = mesh.edge_faces.get(e).cloned().unwrap_or_default();
        for f in &fs {
            if let Some(face) = faces.get_mut(*f as usize)
                && !face.edges.contains(&e)
            {
                face.edges.push(e);
            }
        }
        edges.push(edge_facts(mesh, e, line, fs, &faces, &tris, &corners, tol));
    }
    let (vertices, edge_vertices) = vertices_of(&edges, tol * 10.0);
    Facts { edges, faces, vertices, edge_vertices, names: names.filter(|n| n.len() == mesh.edges.len()), tol }
}

/// Whether a curved face's outward triangles point along `out(p)` (a boss) rather than against
/// it (a hole).
fn face_bulges(tris: &[Vec<usize>], f: usize, corners: &dyn Fn(usize) -> Option<[Vec3; 3]>, out: impl Fn(Vec3) -> Vec3) -> bool {
    let mut s = 0.0;
    for &t in tris.get(f).map(Vec::as_slice).unwrap_or(&[]) {
        if let Some([a, b, c]) = corners(t) {
            let n = (b - a).cross(c - a);
            s += n.dot(out((a + b + c) * (1.0 / 3.0)));
        }
    }
    s > 0.0
}

#[allow(clippy::too_many_arguments)]
fn edge_facts(
    mesh: &Mesh,
    e: usize,
    line: &[Vec3],
    faces: Vec<u32>,
    face_facts: &[FaceFacts],
    tris: &[Vec<usize>],
    corners: &dyn Fn(usize) -> Option<[Vec3; 3]>,
    tol: f64,
) -> EdgeFacts {
    let first = line.first().copied().unwrap_or(Vec3::ZERO);
    let last = line.last().copied().unwrap_or(first);
    let length: f64 = line.windows(2).map(|w| w[0].dist(w[1])).sum();
    let (mid, tangent) = point_at_half(line);
    let chord = last - first;
    let straight = line.len() >= 2
        && chord.len() > tol * 10.0
        && line.iter().all(|p| p.dist_to_segment(first, last) <= (tol * 50.0).max(chord.len() * 1e-6))
        && (length - chord.len()).abs() <= (tol * 50.0).max(chord.len() * 1e-6);
    let curve = if straight {
        chord.normalized().map_or(Curve::Other, |dir| Curve::Line { dir: canonical(dir) })
    } else {
        circle_of(line, tol).unwrap_or(Curve::Other)
    };
    let walls = {
        let mut w: Vec<Surface> = faces.iter().map(|f| face_facts.get(*f as usize).map_or(Surface::Other, |x| x.surface)).collect();
        w.sort();
        w
    };
    let seam = mesh.seams.get(e).copied().unwrap_or(false) && !mesh.sharp_edges.get(e).copied().unwrap_or(false);
    let (corner, turn) = match faces.as_slice() {
        [a, b] if a == b => (Corner::Seam, 0.0),
        [a, b] => {
            let side = |f: u32| near_triangle(tris.get(f as usize).map(Vec::as_slice).unwrap_or(&[]), corners, mid, tangent);
            match (side(*a), side(*b)) {
                (Some((t1, v1)), Some((t2, v2))) => {
                    // The exact surface normal where there is one: a coarse tessellation of a
                    // round face tilts its triangles, which would make a smooth join look sharp.
                    let n1 = analytic_normal(face_facts.get(*a as usize), mid, t1);
                    let n2 = analytic_normal(face_facts.get(*b as usize), mid, t2);
                    let cos = n1.dot(n2).clamp(-1.0, 1.0);
                    let turn = cos.acos();
                    if seam {
                        (Corner::Seam, turn)
                    } else if turn < 3f64.to_radians() {
                        (Corner::Smooth, turn)
                    } else if v1.dot(n2) + v2.dot(n1) > 0.0 {
                        (Corner::Concave, turn)
                    } else {
                        (Corner::Convex, turn)
                    }
                }
                _ => (if seam { Corner::Seam } else { Corner::Smooth }, 0.0),
            }
        }
        [_] => (Corner::Open, 0.0),
        _ => (Corner::Open, 0.0),
    };
    EdgeFacts { curve, faces, corner, turn, walls, length, ends: [first, last], mid }
}

/// A face's exact outward normal at `p` (planes, cylinders, spheres), else `fallback`.
fn analytic_normal(f: Option<&FaceFacts>, p: Vec3, fallback: Vec3) -> Vec3 {
    let Some(f) = f else { return fallback };
    let exact = match (f.surface, f.dir, f.origin) {
        (Surface::Plane, Some(n), _) => Some(n),
        (Surface::Cylinder, Some(a), Some(o)) => {
            let r = p - o - a * (p - o).dot(a);
            r.normalized()
        }
        (Surface::Sphere, _, Some(c)) => (p - c).normalized(),
        _ => None,
    };
    match exact {
        // Outward: the side the mesh's own triangle faces.
        Some(n) => {
            if n.dot(fallback) < 0.0 {
                -n
            } else {
                n
            }
        }
        None => fallback,
    }
}

/// The point halfway along a polyline, and the unit tangent there.
fn point_at_half(line: &[Vec3]) -> (Vec3, Vec3) {
    let total: f64 = line.windows(2).map(|w| w[0].dist(w[1])).sum();
    let mut left = total * 0.5;
    for w in line.windows(2) {
        let d = w[0].dist(w[1]);
        if d >= left && d > 0.0 {
            return (w[0].lerp(w[1], left / d), (w[1] - w[0]).normalized().unwrap_or(Vec3::X));
        }
        left -= d;
    }
    (line.first().copied().unwrap_or(Vec3::ZERO), Vec3::X)
}

/// The triangle of a face nearest a point on an edge: its outward normal, and the direction from
/// the edge into the face (across the edge's tangent).
fn near_triangle(tris: &[usize], corners: &dyn Fn(usize) -> Option<[Vec3; 3]>, p: Vec3, tangent: Vec3) -> Option<(Vec3, Vec3)> {
    let mut best: Option<(f64, f64, [Vec3; 3])> = None;
    for &t in tris {
        let Some(c) = corners(t) else { continue };
        let d = closest_on_triangle(p, c).dist(p);
        let centre = (c[0] + c[1] + c[2]) * (1.0 / 3.0);
        let key = (d, centre.dist(p));
        if best.is_none_or(|(bd, bc, _)| key.0 < bd - 1e-12 || ((key.0 - bd).abs() <= 1e-12 && key.1 < bc)) {
            best = Some((key.0, key.1, c));
        }
    }
    let (_, _, [a, b, c]) = best?;
    let n = (b - a).cross(c - a).normalized()?;
    // Into the face: from the edge towards the triangle's far side, across the tangent.
    let centre = (a + b + c) * (1.0 / 3.0);
    let across = centre - p;
    let across = across - tangent * across.dot(tangent);
    let into = across.normalized().or_else(|| n.cross(tangent).normalized())?;
    Some((n, into))
}

/// The point of triangle `t` nearest `p`.
fn closest_on_triangle(p: Vec3, t: [Vec3; 3]) -> Vec3 {
    let [a, b, c] = t;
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
    let denom = va + vb + vc;
    if denom.abs() < 1e-300 {
        return a;
    }
    a + ab * (vb / denom) + ac * (vc / denom)
}

/// A direction with a fixed sign (its first clearly non-zero component positive), so parallel
/// and antiparallel edges read the same.
fn canonical(d: Vec3) -> Vec3 {
    let first = [d.x, d.y, d.z].into_iter().find(|c| c.abs() > 1e-9).unwrap_or(1.0);
    if first < 0.0 { -d } else { d }
}

/// The circle a polyline lies on, when it does (three or more points, all at one distance from
/// a centre in one plane).
fn circle_of(line: &[Vec3], tol: f64) -> Option<Curve> {
    if line.len() < 3 {
        return None;
    }
    let a = *line.first()?;
    let b = *line.get(line.len() / 3)?;
    let c = *line.get(2 * line.len() / 3)?;
    let (ab, ac) = (b - a, c - a);
    let n = ab.cross(ac);
    let n2 = n.len2();
    if n2 <= 1e-24 {
        return None;
    }
    // Circumcentre of a, b, c.
    let center = a + (n.cross(ab) * ac.len2() + ac.cross(n) * ab.len2()) * (0.5 / n2);
    let radius = center.dist(a);
    let axis = n.normalized()?;
    let fit = (tol * 100.0).max(radius * 2e-3);
    let on = line.iter().all(|p| (p.dist(center) - radius).abs() <= fit && (*p - center).dot(axis).abs() <= fit);
    on.then(|| Curve::Circle { center, axis: canonical(axis), radius })
}

/// The vertices of a body (edge ends merged within `tol`), and each edge's vertices.
fn vertices_of(edges: &[EdgeFacts], tol: f64) -> (Vec<VertexFacts>, Vec<Vec<usize>>) {
    let mut vertices: Vec<VertexFacts> = Vec::new();
    let mut grid: std::collections::HashMap<(i64, i64, i64), Vec<usize>> = std::collections::HashMap::new();
    let cell = (tol * 4.0).max(1e-9);
    let key = |p: Vec3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
    let mut per_edge = Vec::with_capacity(edges.len());
    for (e, f) in edges.iter().enumerate() {
        let mut mine = Vec::new();
        let closed = f.ends[0].dist(f.ends[1]) <= tol;
        for p in if closed { &f.ends[..1] } else { &f.ends[..] } {
            let k = key(*p);
            let mut found = None;
            'look: for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        for &v in grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)).map(Vec::as_slice).unwrap_or(&[]) {
                            if vertices.get(v).is_some_and(|x| x.point.dist(*p) <= tol) {
                                found = Some(v);
                                break 'look;
                            }
                        }
                    }
                }
            }
            let v = found.unwrap_or_else(|| {
                vertices.push(VertexFacts { point: *p, edges: Vec::new() });
                grid.entry(k).or_default().push(vertices.len() - 1);
                vertices.len() - 1
            });
            if let Some(x) = vertices.get_mut(v)
                && !x.edges.contains(&e)
            {
                x.edges.push(e);
            }
            if !mine.contains(&v) {
                mine.push(v);
            }
        }
        per_edge.push(mine);
    }
    (vertices, per_edge)
}

// ---------------------------------------------------------------------------------------------
// Rules.

/// The feature tags (`F<n>`) in an edge's history name.
fn feature_tags(name: &str) -> BTreeSet<String> {
    let mut tags = BTreeSet::new();
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b.get(i) == Some(&b'F') && (i == 0 || !b.get(i - 1).is_some_and(u8::is_ascii_alphanumeric)) {
            let start = i + 1;
            let mut j = start;
            while b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            if j > start {
                tags.insert(name.get(i..j).unwrap_or_default().to_owned());
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    tags
}

/// An edge name with its pattern instance tags (`@F<n>.<i>`), neighbour lists (`#[…]`) and piece
/// numbers (`~<k>`) taken
/// out: what corresponding instances have in common.
pub fn instance_base(name: &str) -> (String, bool) {
    let mut out = String::with_capacity(name.len());
    let mut tagged = false;
    let mut chars = name.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '@' && name.get(i + 1..).is_some_and(|r| r.starts_with('F')) {
            // Skip `@F<digits>.<digits>`.
            let rest = name.get(i + 2..).unwrap_or_default();
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let after = rest.get(digits..).unwrap_or_default();
            if digits > 0 && after.starts_with('.') {
                let inst = after.get(1..).unwrap_or_default().bytes().take_while(u8::is_ascii_digit).count();
                if inst > 0 {
                    tagged = true;
                    let skip = 1 + digits + 1 + inst;
                    for _ in 0..skip {
                        chars.next();
                    }
                    continue;
                }
            }
        }
        if c == '#' && name.get(i + 1..).is_some_and(|r| r.starts_with('[')) {
            // A neighbour list that tells apart faces of the same name: it names other
            // instances' faces, so it differs between corresponding instances.
            let mut depth = 0usize;
            for (_, d) in chars.by_ref() {
                match d {
                    '[' => depth += 1,
                    ']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        if c == '~' {
            // A piece number runs to the end of the part (digits).
            while chars.peek().is_some_and(|(_, d)| d.is_ascii_digit()) {
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    // Parts of the name are sorted face names: sort again after stripping.
    let mut parts: Vec<&str> = out.split('|').collect();
    parts.sort_unstable();
    (parts.join("|"), tagged)
}

struct Ctx<'a> {
    f: &'a Facts,
    cos: f64,
    sin: f64,
    ang: f64,
    span_tol: f64,
    in_scope: Vec<bool>,
}

impl Ctx<'_> {
    fn parallel(&self, a: Vec3, b: Vec3) -> bool {
        a.dot(b).abs() >= self.cos
    }

    fn line(&self, e: usize) -> Option<Vec3> {
        match self.f.edges.get(e)?.curve {
            Curve::Line { dir } => Some(dir),
            _ => None,
        }
    }

    /// The extent of edge `e` along `d`: (low, high).
    fn span(&self, e: usize, d: Vec3) -> (f64, f64) {
        let Some(x) = self.f.edges.get(e) else { return (0.0, 0.0) };
        let (a, b) = (x.ends[0].dot(d), x.ends[1].dot(d));
        (a.min(b), a.max(b))
    }

    fn same_span(&self, a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() <= self.span_tol && (a.1 - b.1).abs() <= self.span_tol
    }

    fn candidates(&self) -> impl Iterator<Item = (usize, &EdgeFacts)> {
        self.f.edges.iter().enumerate().filter(|(e, x)| x.corner.sharp() && self.in_scope.get(*e).copied().unwrap_or(false))
    }
}

/// Answer a request on a body's facts.
pub fn recognize(f: &Facts, req: &Request) -> Answer {
    let ang = if req.angle_tol.is_finite() && req.angle_tol > 0.0 { req.angle_tol.min(0.5) } else { DEFAULT_ANGLE_TOL };
    let count = match req.target {
        Target::Edges => f.edges.len(),
        Target::Faces => f.faces.len(),
        Target::Vertices => f.vertices.len(),
    };
    if req.examples.iter().any(|x| *x >= count) {
        return Answer { problem: Some(Problem::UnknownExample), ..Answer::default() };
    }
    let reference = req.reference.and_then(Vec3::normalized);
    let mut ctx = Ctx { f, cos: ang.cos(), sin: ang.sin(), ang, span_tol: f.tol * 100.0, in_scope: vec![true; f.edges.len()] };
    ctx.in_scope = scope_mask(f, req);
    match req.target {
        Target::Faces => return faces(&ctx, req),
        Target::Vertices => return vertices(&ctx, req),
        Target::Edges => {}
    }
    let examples: Vec<usize> = req.examples.clone();
    match req.rule {
        Rule::Parallel | Rule::NormalToPlane | Rule::ParallelToPlane => {
            let dir = reference.or_else(|| examples.iter().find_map(|e| ctx.line(*e)));
            let Some(d) = dir else {
                return Answer { problem: Some(Problem::NoReference), ..Answer::default() };
            };
            let (kind, keep): (Kind, Box<dyn Fn(Vec3) -> bool>) = match req.rule {
                Rule::ParallelToPlane => (Kind::ParallelToPlane, Box::new(move |x: Vec3| x.dot(d).abs() <= ctx.sin)),
                Rule::NormalToPlane => (Kind::NormalToPlane, Box::new(move |x: Vec3| x.dot(d).abs() >= ctx.cos)),
                _ => (Kind::AllParallel, Box::new(move |x: Vec3| x.dot(d).abs() >= ctx.cos)),
            };
            let items: Vec<usize> = ctx.candidates().filter(|(e, _)| ctx.line(*e).is_some_and(&keep)).map(|(e, _)| e).collect();
            Answer { alternatives: vec![alt(kind, items, Vec::new())], direction: Some(d), problem: None }
        }
        Rule::Infer | Rule::MatchingCorners | Rule::PatternInstances => {
            if examples.is_empty() {
                return Answer { problem: Some(Problem::NoExamples), ..Answer::default() };
            }
            infer_edges(&ctx, &examples, reference, req.rule)
        }
    }
}

fn alt(kind: Kind, main: Vec<usize>, related: Vec<(Reason, Vec<usize>)>) -> Alternative {
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut groups = Vec::new();
    let main: Vec<usize> = main.into_iter().filter(|x| seen.insert(*x)).collect::<BTreeSet<_>>().into_iter().collect();
    groups.push(Group { role: Role::Main, reason: None, items: main });
    for (reason, items) in related {
        let items: Vec<usize> = items.into_iter().filter(|x| seen.insert(*x)).collect::<BTreeSet<_>>().into_iter().collect();
        if items.is_empty() {
            continue;
        }
        if let Some(g) = groups.iter_mut().find(|g| g.reason == Some(reason)) {
            g.items.extend(items);
            g.items.sort_unstable();
        } else {
            groups.push(Group { role: Role::Related, reason: Some(reason), items });
        }
    }
    Alternative { kind, groups }
}

/// Which edges a request's scope allows.
fn scope_mask(f: &Facts, req: &Request) -> Vec<bool> {
    let n = f.edges.len();
    match req.scope {
        Scope::Body => vec![true; n],
        Scope::FaceBoundary(face) => {
            let mut m = vec![false; n];
            for e in f.faces.get(face).map(|x| x.edges.as_slice()).unwrap_or(&[]) {
                if let Some(x) = m.get_mut(*e) {
                    *x = true;
                }
            }
            m
        }
        Scope::MeetingFace(face) => {
            let own: BTreeSet<usize> = f.faces.get(face).map(|x| x.edges.iter().copied().collect()).unwrap_or_default();
            let verts: BTreeSet<usize> = own.iter().flat_map(|e| f.edge_vertices.get(*e).cloned().unwrap_or_default()).collect();
            (0..n).map(|e| !own.contains(&e) && f.edge_vertices.get(e).is_some_and(|vs| vs.iter().any(|v| verts.contains(v)))).collect()
        }
        Scope::Feature => {
            let Some(names) = &f.names else { return vec![true; n] };
            let tags: Vec<BTreeSet<String>> = names.iter().map(|x| feature_tags(x)).collect();
            // Tags every example has, and that not every edge of the body has.
            let mut shared: Option<BTreeSet<String>> = None;
            let ex: Vec<usize> = if req.target == Target::Edges { req.examples.clone() } else { Vec::new() };
            for e in &ex {
                let t = tags.get(*e).cloned().unwrap_or_default();
                shared = Some(match shared {
                    None => t,
                    Some(s) => s.intersection(&t).cloned().collect(),
                });
            }
            let common: BTreeSet<String> =
                tags.iter().skip(1).fold(tags.first().cloned().unwrap_or_default(), |acc, t| acc.intersection(t).cloned().collect());
            let Some(wanted) = shared.map(|s| s.difference(&common).cloned().collect::<BTreeSet<_>>()).filter(|s| !s.is_empty()) else {
                return vec![true; n];
            };
            tags.iter().map(|t| t.iter().any(|x| wanted.contains(x))).collect()
        }
    }
}

/// The inferred alternatives for edge examples, narrowest first.
fn infer_edges(ctx: &Ctx, examples: &[usize], reference: Option<Vec3>, rule: Rule) -> Answer {
    let f = ctx.f;
    let ex: Vec<&EdgeFacts> = examples.iter().filter_map(|e| f.edges.get(*e)).collect();
    let mut alternatives: Vec<Alternative> = Vec::new();
    let lines: Vec<(usize, Vec3)> = examples.iter().filter_map(|e| ctx.line(*e).map(|d| (*e, d))).collect();
    // The direction measured along: the reference when given and the examples follow it, else
    // the first straight example's.
    let direction = match reference {
        Some(r) if lines.iter().all(|(_, d)| ctx.parallel(*d, r)) => Some(canonical(r)),
        _ => lines.first().map(|(_, d)| *d),
    };
    let concave = ex.iter().all(|x| x.corner == Corner::Concave);
    let convex = ex.iter().all(|x| x.corner == Corner::Convex);
    let all_lines = lines.len() == examples.len();
    if all_lines && !lines.is_empty() {
        // Strict: direction, side, walls, angle and extent along the direction of an example.
        let strict = |e: usize, x: &EdgeFacts| -> Option<Option<Reason>> {
            let d = ctx.line(e)?;
            let mut best: Option<Option<Reason>> = None;
            for (k, y) in examples.iter().zip(&ex) {
                let Some(dk) = ctx.line(*k) else { continue };
                if !ctx.parallel(d, dk) || x.corner != y.corner {
                    continue;
                }
                let axis = direction.filter(|g| ctx.parallel(*g, dk)).unwrap_or(dk);
                if !ctx.same_span(ctx.span(e, axis), ctx.span(*k, axis)) {
                    continue;
                }
                let reason = if x.walls != y.walls {
                    let curved = x.walls.iter().any(|w| w.curved()) && !y.walls.iter().any(|w| w.curved());
                    Some(if curved { Reason::CylindricalWall } else { Reason::OtherWalls })
                } else if (x.turn - y.turn).abs() > ctx.ang.max(2f64.to_radians()) {
                    Some(Reason::OtherAngle)
                } else {
                    None
                };
                if reason.is_none() {
                    return Some(None);
                }
                best = best.or(Some(reason));
            }
            best
        };
        let mut main = Vec::new();
        let mut related: Vec<(Reason, Vec<usize>)> = Vec::new();
        for (e, x) in ctx.candidates() {
            match strict(e, x) {
                Some(None) => main.push(e),
                Some(Some(r)) => match related.iter_mut().find(|(k, _)| *k == r) {
                    Some((_, v)) => v.push(e),
                    None => related.push((r, vec![e])),
                },
                None => {}
            }
        }
        let corners_kind = if concave {
            Some((Kind::InsideCorners, Kind::InsideCornersAnyHeight))
        } else if convex {
            Some((Kind::OutsideCorners, Kind::OutsideCornersAnyHeight))
        } else {
            None
        };
        if let Some((tight, loose)) = corners_kind {
            alternatives.push(alt(tight, main.clone(), related));
            if rule == Rule::Infer {
                let side = if concave { Corner::Concave } else { Corner::Convex };
                let any: Vec<usize> = ctx
                    .candidates()
                    .filter(|(e, x)| x.corner == side && ctx.line(*e).is_some_and(|d| lines.iter().any(|(_, k)| ctx.parallel(d, *k))))
                    .map(|(e, _)| e)
                    .collect();
                alternatives.push(alt(loose, any, Vec::new()));
            }
        }
        if rule == Rule::Infer {
            let all: Vec<usize> = ctx
                .candidates()
                .filter(|(e, _)| ctx.line(*e).is_some_and(|d| lines.iter().any(|(_, k)| ctx.parallel(d, *k))))
                .map(|(e, _)| e)
                .collect();
            alternatives.push(alt(Kind::AllParallel, all, Vec::new()));
        }
    } else if ex.iter().all(|x| matches!(x.curve, Curve::Circle { .. })) {
        let circle = |x: &EdgeFacts| match x.curve {
            Curve::Circle { center, axis, radius } => Some((center, axis, radius)),
            _ => None,
        };
        let matches = |x: &EdgeFacts, height: bool| {
            let Some((c, a, r)) = circle(x) else { return false };
            ex.iter().any(|y| {
                let Some((c2, a2, r2)) = circle(y) else { return false };
                ctx.parallel(a, a2)
                    && (r - r2).abs() <= ctx.span_tol.max(r2 * 1e-4)
                    && x.corner == y.corner
                    && x.walls == y.walls
                    && (!height || (c.dot(a2) - c2.dot(a2)).abs() <= ctx.span_tol)
            })
        };
        let tight: Vec<usize> = ctx.candidates().filter(|(_, x)| matches(x, true)).map(|(e, _)| e).collect();
        alternatives.push(alt(Kind::MatchingCircles, tight, Vec::new()));
        if rule == Rule::Infer {
            let loose: Vec<usize> = ctx.candidates().filter(|(_, x)| matches(x, false)).map(|(e, _)| e).collect();
            alternatives.push(alt(Kind::CirclesAnyHeight, loose, Vec::new()));
        }
    } else {
        // Other curves, or a mix: congruent edges (length, side, walls).
        let m: Vec<usize> = ctx
            .candidates()
            .filter(|(_, x)| {
                ex.iter().any(|y| {
                    (x.length - y.length).abs() <= ctx.span_tol.max(y.length * 1e-4)
                        && x.corner == y.corner
                        && x.walls == y.walls
                        && std::mem::discriminant(&x.curve) == std::mem::discriminant(&y.curve)
                })
            })
            .map(|(e, _)| e)
            .collect();
        alternatives.push(alt(Kind::MatchingEdges, m, Vec::new()));
    }
    if matches!(rule, Rule::Infer | Rule::PatternInstances) {
        if let Some(p) = pattern_instances(ctx, examples) {
            alternatives.push(p);
        } else if rule == Rule::PatternInstances || all_lines {
            // Congruent copies: the strict corner match with equal length too.
            let copies: Vec<usize> = ctx
                .candidates()
                .filter(|(e, x)| {
                    examples.iter().zip(&ex).any(|(k, y)| {
                        x.corner == y.corner
                            && x.walls == y.walls
                            && (x.length - y.length).abs() <= ctx.span_tol.max(y.length * 1e-4)
                            && (x.turn - y.turn).abs() <= ctx.ang.max(2f64.to_radians())
                            && match (ctx.line(*e), ctx.line(*k)) {
                                (Some(a), Some(b)) => ctx.parallel(a, b),
                                (None, None) => std::mem::discriminant(&x.curve) == std::mem::discriminant(&y.curve),
                                _ => false,
                            }
                    })
                })
                .map(|(e, _)| e)
                .collect();
            alternatives.push(alt(Kind::CongruentCopies, copies, Vec::new()));
        }
    }
    if rule == Rule::PatternInstances {
        alternatives.retain(|a| matches!(a.kind, Kind::PatternInstances | Kind::CongruentCopies));
    }
    finish(alternatives, examples, direction)
}

/// Pattern instances from history names: edges whose name, with instance tags taken out, is an
/// example's, where at least one of them carries an instance tag.
fn pattern_instances(ctx: &Ctx, examples: &[usize]) -> Option<Alternative> {
    let names = ctx.f.names.as_ref()?;
    let bases: Vec<(String, bool)> = names.iter().map(|n| instance_base(n)).collect();
    let wanted: Vec<&(String, bool)> = examples.iter().filter_map(|e| bases.get(*e)).collect();
    let mut tagged = wanted.iter().any(|(_, t)| *t);
    let items: Vec<usize> = ctx
        .candidates()
        .filter(|(e, _)| {
            bases.get(*e).is_some_and(|(b, t)| {
                let hit = wanted.iter().any(|(w, _)| w == b);
                if hit && *t {
                    tagged = true;
                }
                hit
            })
        })
        .map(|(e, _)| e)
        .collect();
    (tagged && items.len() > examples.len()).then(|| alt(Kind::PatternInstances, items, Vec::new()))
}

/// Keep the alternatives that hold every example (in their main group), drop repeats of the same
/// set, narrowest first (the order they were made in, which is narrowest first by design, unless
/// a later one is smaller).
fn finish(alternatives: Vec<Alternative>, examples: &[usize], direction: Option<Vec3>) -> Answer {
    let mut out: Vec<Alternative> = Vec::new();
    for a in alternatives {
        if !examples.iter().all(|e| a.groups.iter().any(|g| g.items.binary_search(e).is_ok())) {
            continue;
        }
        if out.iter().any(|b| b.main() == a.main()) {
            continue;
        }
        out.push(a);
    }
    // Stable: narrower main groups first.
    out.sort_by_key(Alternative::count);
    Answer { alternatives: out, direction, problem: None }
}

// ---------------------------------------------------------------------------------------------
// Faces and vertices.

fn faces(ctx: &Ctx, req: &Request) -> Answer {
    let f = ctx.f;
    if req.examples.is_empty() {
        return Answer { problem: Some(Problem::NoExamples), ..Answer::default() };
    }
    let ex: Vec<&FaceFacts> = req.examples.iter().filter_map(|i| f.faces.get(*i)).collect();
    let oriented = |x: &FaceFacts, y: &FaceFacts| match (x.surface, x.dir, y.dir) {
        // A plane's normal keeps its sign: a floor is not a ceiling.
        (Surface::Plane, Some(a), Some(b)) => a.dot(b) >= ctx.cos,
        (_, Some(a), Some(b)) => ctx.parallel(a, b),
        (_, None, None) => true,
        _ => false,
    };
    let same_kind = |x: &FaceFacts, y: &FaceFacts| {
        x.surface == y.surface
            && x.convex == y.convex
            && match (x.radius, y.radius) {
                (Some(a), Some(b)) => (a - b).abs() <= ctx.span_tol.max(b * 1e-4),
                (None, None) => true,
                _ => false,
            }
    };
    let level = |x: &FaceFacts, y: &FaceFacts| match (x.surface, y.dir) {
        (Surface::Plane, Some(n)) => (x.centroid.dot(n) - y.centroid.dot(n)).abs() <= ctx.span_tol,
        _ => true,
    };
    let tight: Vec<usize> = f
        .faces
        .iter()
        .enumerate()
        .filter(|(_, x)| {
            ex.iter().any(|y| {
                same_kind(x, y)
                    && oriented(x, y)
                    && level(x, y)
                    && x.edges.len() == y.edges.len()
                    && (x.area - y.area).abs() <= (y.area * 0.01).max(ctx.span_tol * ctx.span_tol)
            })
        })
        .map(|(i, _)| i)
        .collect();
    let loose: Vec<usize> =
        f.faces.iter().enumerate().filter(|(_, x)| ex.iter().any(|y| same_kind(x, y) && oriented(x, y))).map(|(i, _)| i).collect();
    let mut alternatives = vec![alt(Kind::MatchingFaces, tight, Vec::new())];
    if req.rule == Rule::Infer {
        alternatives.push(alt(Kind::FacesSameOrientation, loose, Vec::new()));
    }
    finish(alternatives, &req.examples, ex.first().and_then(|x| x.dir))
}

/// A vertex's corner: its incident sharp edges as (direction pointing away from the vertex,
/// side), for straight edges.
fn vertex_signature(f: &Facts, v: usize) -> Option<Vec<(Vec3, Corner)>> {
    let x = f.vertices.get(v)?;
    let mut out = Vec::new();
    for e in &x.edges {
        let ed = f.edges.get(*e)?;
        if !ed.corner.sharp() {
            continue;
        }
        let away = if ed.ends[0].dist(x.point) <= ed.ends[1].dist(x.point) { ed.ends[1] - ed.ends[0] } else { ed.ends[0] - ed.ends[1] };
        out.push((away.normalized().unwrap_or(Vec3::ZERO), ed.corner));
    }
    Some(out)
}

fn vertices(ctx: &Ctx, req: &Request) -> Answer {
    let f = ctx.f;
    if req.examples.is_empty() {
        return Answer { problem: Some(Problem::NoExamples), ..Answer::default() };
    }
    let sigs: Vec<Option<Vec<(Vec3, Corner)>>> = (0..f.vertices.len()).map(|v| vertex_signature(f, v)).collect();
    let ex: Vec<&Vec<(Vec3, Corner)>> = req.examples.iter().filter_map(|v| sigs.get(*v).and_then(Option::as_ref)).collect();
    let counts = |s: &[(Vec3, Corner)]| (s.len(), s.iter().filter(|(_, c)| *c == Corner::Concave).count());
    // Same incident directions (each matched once) with the same sides: the same corner.
    let same = |a: &[(Vec3, Corner)], b: &[(Vec3, Corner)]| {
        if a.len() != b.len() {
            return false;
        }
        let mut used = vec![false; b.len()];
        a.iter().all(|(d, c)| {
            let hit = b.iter().enumerate().position(|(i, (d2, c2))| !used.get(i).copied().unwrap_or(true) && c == c2 && d.dot(*d2) >= ctx.cos);
            if let Some(i) = hit
                && let Some(u) = used.get_mut(i)
            {
                *u = true;
            }
            hit.is_some()
        })
    };
    let tight: Vec<usize> = sigs.iter().enumerate().filter_map(|(v, s)| s.as_ref().filter(|s| ex.iter().any(|y| same(s, y))).map(|_| v)).collect();
    let loose: Vec<usize> =
        sigs.iter().enumerate().filter_map(|(v, s)| s.as_ref().filter(|s| ex.iter().any(|y| counts(s) == counts(y))).map(|_| v)).collect();
    let mut alternatives = vec![alt(Kind::MatchingVertices, tight, Vec::new())];
    if req.rule == Rule::Infer {
        alternatives.push(alt(Kind::VerticesSameValence, loose, Vec::new()));
    }
    finish(alternatives, &req.examples, None)
}

/// The edges a fillet would round for these faces (every sharp edge bounding them), so face
/// suggestions can be previewed as the edges they become.
pub fn edges_of_faces(f: &Facts, faces: &[usize]) -> Vec<usize> {
    let mut out: BTreeSet<usize> = BTreeSet::new();
    for face in faces {
        for e in f.faces.get(*face).map(|x| x.edges.as_slice()).unwrap_or(&[]) {
            if f.edges.get(*e).is_some_and(|x| x.corner.sharp()) {
                out.insert(*e);
            }
        }
    }
    out.into_iter().collect()
}

/// The edge of a body nearest a point, within `reach` (for examples given as points).
pub fn edge_at(mesh: &Mesh, p: Vec3, reach: f64) -> Option<usize> {
    mesh.edges
        .iter()
        .enumerate()
        .map(|(i, e)| (e.windows(2).map(|w| p.dist_to_segment(w[0], w[1])).fold(f64::INFINITY, f64::min), i))
        .filter(|(d, _)| *d <= reach)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

#[cfg(test)]
#[path = "recognize_tests.rs"]
mod tests;
