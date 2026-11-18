//! Checking and repairing imported triangle meshes (STL, OBJ, 3MF, PLY, glTF) before they are
//! converted to solids.
//!
//! [`check`] says what keeps a mesh from enclosing a volume: open sides (holes), sides shared by
//! more than two triangles, triangles that disagree about which way they face, collapsed and
//! repeated triangles. [`repair`] fixes what it can: it welds vertices closer than a tolerance,
//! drops collapsed and repeated triangles, trims extra triangles off overfull sides, turns the
//! triangles of each piece one way, fills every hole with new triangles and turns closed pieces
//! outward. It never moves a vertex it keeps.
//!
//! Both work on shared-vertex triangles (`positions`, `triangles`) and are bounded: sizes are
//! capped and every loop is linear or `n log n` in the triangles, except ear clipping of a hole,
//! which is quadratic in that hole's sides and falls back to a fan above [`MAX_EAR_SIDES`].

use std::collections::HashMap;

use crate::{Aabb3, Vec2, Vec3};

/// Most triangles [`check`] and [`repair`] take.
pub const MAX_TRIANGLES: usize = 20_000_000;

/// Holes with more sides than this are filled with a fan around their centre instead of by ear
/// clipping (quadratic in the sides).
pub const MAX_EAR_SIDES: usize = 4_000;

/// Most holes [`repair`] fills; more are left open and reported.
pub const MAX_HOLES: usize = 200_000;

/// What is wrong with a triangle mesh as the boundary of a solid. All counts are after vertices
/// closer than the check's tolerance are taken as one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeshCheck {
    pub triangles: usize,
    pub vertices: usize,
    /// Sides with only one triangle: the edges of holes.
    pub open_edges: usize,
    /// Separate rings of open sides.
    pub holes: usize,
    /// Sides shared by more than two triangles.
    pub non_manifold_edges: usize,
    /// Sides whose two triangles run them the same way (one of them faces the wrong way).
    pub flipped_edges: usize,
    /// Triangles with no area (two corners in one place, or all three in a line).
    pub degenerate_triangles: usize,
    /// Triangles on the same three corners as an earlier one.
    pub duplicate_triangles: usize,
    /// Separate pieces (triangles connected through shared corners).
    pub pieces: usize,
    /// Vertices that were apart in the file but closer than the tolerance (cracks).
    pub welded_vertices: usize,
}

impl MeshCheck {
    /// Every side shared by two triangles running it opposite ways, nothing collapsed or
    /// repeated: the mesh encloses a volume.
    pub fn is_closed(&self) -> bool {
        self.open_edges == 0
            && self.non_manifold_edges == 0
            && self.flipped_edges == 0
            && self.degenerate_triangles == 0
            && self.duplicate_triangles == 0
    }

    /// Problems [`repair`] can fix.
    pub fn problems(&self) -> usize {
        self.open_edges + self.non_manifold_edges + self.flipped_edges + self.degenerate_triangles + self.duplicate_triangles
    }
}

/// How [`repair`] works.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RepairOptions {
    /// Vertices closer than this (mm) become one. `None`: a hundred-thousandth of the mesh's
    /// size, at most 0.01 mm.
    pub weld: Option<f64>,
    /// Fill holes.
    pub fill_holes: bool,
    /// Drop separate pieces with fewer triangles than this (stray specks); 0 keeps them all.
    pub min_piece_triangles: usize,
}

impl Default for RepairOptions {
    fn default() -> Self {
        RepairOptions { weld: None, fill_holes: true, min_piece_triangles: 0 }
    }
}

/// What [`repair`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepairReport {
    pub welded_vertices: usize,
    pub removed_degenerate: usize,
    pub removed_duplicate: usize,
    /// Triangles taken off sides shared by more than two triangles.
    pub removed_non_manifold: usize,
    pub removed_pieces: usize,
    /// Triangles turned over so each piece faces one way.
    pub flipped_triangles: usize,
    pub filled_holes: usize,
    pub added_triangles: usize,
    /// Holes left open (too many).
    pub open_holes: usize,
    /// Closed pieces turned inside out.
    pub inverted_pieces: usize,
    /// Open sides split at a vertex lying on them (T-junctions), so they meet their neighbours.
    pub split_edges: usize,
}

impl RepairReport {
    /// Did the repair change anything?
    pub fn changed(&self) -> bool {
        self.welded_vertices
            + self.removed_degenerate
            + self.removed_duplicate
            + self.removed_non_manifold
            + self.removed_pieces
            + self.flipped_triangles
            + self.filled_holes
            + self.inverted_pieces
            + self.split_edges
            > 0
    }
}

/// Why a mesh could not be checked or repaired.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RepairError {
    #[error("the mesh has {0} triangles, more than the {MAX_TRIANGLES} a repair can take")]
    TooBig(usize),
    #[error("the mesh has non-finite or huge coordinates")]
    BadCoordinates,
    #[error("a triangle refers to a missing vertex")]
    MissingVertex,
    #[error("the mesh has no triangles left")]
    Empty,
    #[error("the weld tolerance must be a number between 0 and 10 mm")]
    BadTolerance,
}

/// The tolerance [`check`] takes vertices as one within: the one Convert Mesh welds with
/// (a ten-millionth of the mesh's size, at most 0.0005 mm).
pub fn check_tolerance(positions: &[Vec3]) -> f64 {
    let d = bounds(positions).diagonal();
    let d = if d.is_finite() { d.max(1.0) } else { 1.0 };
    (d * 1e-7).clamp(1e-9, 5e-4)
}

/// The tolerance [`repair`] welds within when it is given none.
pub fn default_weld(positions: &[Vec3]) -> f64 {
    let d = bounds(positions).diagonal();
    let d = if d.is_finite() { d.max(1.0) } else { 1.0 };
    (d * 1e-5).clamp(check_tolerance(positions), 0.01)
}

fn bounds(positions: &[Vec3]) -> Aabb3 {
    positions.iter().copied().collect()
}

fn validate(positions: &[Vec3], triangles: &[[u32; 3]]) -> Result<(), RepairError> {
    if triangles.len() > MAX_TRIANGLES {
        return Err(RepairError::TooBig(triangles.len()));
    }
    if positions.iter().any(|p| !(p.is_finite() && p.x.abs() < 1e9 && p.y.abs() < 1e9 && p.z.abs() < 1e9)) {
        return Err(RepairError::BadCoordinates);
    }
    let n = positions.len();
    if triangles.iter().flatten().any(|&i| i as usize >= n) {
        return Err(RepairError::MissingVertex);
    }
    Ok(())
}

/// Say what keeps the mesh from enclosing a volume.
pub fn check(positions: &[Vec3], triangles: &[[u32; 3]]) -> Result<MeshCheck, RepairError> {
    validate(positions, triangles)?;
    let tol = check_tolerance(positions);
    let (welded, remap) = weld(positions, tol);
    let mut out = MeshCheck { triangles: triangles.len(), vertices: welded.len(), ..MeshCheck::default() };
    out.welded_vertices = distinct_places(positions, triangles).saturating_sub(distinct_used_mapped(triangles, &remap, welded.len()));
    let mapped = map_triangles(triangles, &remap);
    let mut kept: Vec<[u32; 3]> = Vec::with_capacity(mapped.len());
    for t in &mapped {
        if degenerate(&welded, t) {
            out.degenerate_triangles += 1;
        } else {
            kept.push(*t);
        }
    }
    let (kept, duplicates) = without_duplicates(kept);
    out.duplicate_triangles = duplicates;
    let sides = sides(&kept);
    let mut boundary: Vec<(u32, u32)> = Vec::new();
    for group in sides.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        match group {
            [one] => {
                out.open_edges += 1;
                boundary.push((one.0, one.1));
            }
            [a, b] => {
                if a.3 == b.3 {
                    out.flipped_edges += 1;
                }
            }
            _ => out.non_manifold_edges += 1,
        }
    }
    out.holes = rings(&boundary, welded.len());
    out.pieces = pieces(&kept, welded.len()).1;
    Ok(out)
}

/// Repair the mesh: the new positions and triangles and what was done.
pub fn repair(positions: &[Vec3], triangles: &[[u32; 3]], options: &RepairOptions) -> Result<(Vec<Vec3>, Vec<[u32; 3]>, RepairReport), RepairError> {
    validate(positions, triangles)?;
    let tol = match options.weld {
        None => default_weld(positions),
        Some(w) if w.is_finite() && w > 0.0 && w <= 10.0 => w.max(check_tolerance(positions)),
        Some(_) => return Err(RepairError::BadTolerance),
    };
    let mut report = RepairReport::default();
    let (mut points, remap) = weld(positions, tol);
    report.welded_vertices = distinct_places(positions, triangles).saturating_sub(distinct_used_mapped(triangles, &remap, points.len()));
    let mapped = map_triangles(triangles, &remap);
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(mapped.len());
    for t in mapped {
        if degenerate(&points, &t) {
            report.removed_degenerate += 1;
        } else {
            tris.push(t);
        }
    }
    let (deduped, duplicates) = without_duplicates(tris);
    report.removed_duplicate = duplicates;
    tris = deduped;
    // Sides shared by more than two triangles: keep the first two triangles on each side (in
    // file order) and drop a triangle that would be a third on any of its sides. The holes this
    // leaves are filled below.
    let (manifold, removed) = trim_overfull(&tris);
    report.removed_non_manifold = removed;
    tris = manifold;
    if options.min_piece_triangles > 0 {
        let (labels, count) = pieces(&tris, points.len());
        let mut size = vec![0usize; count];
        for t in &tris {
            if let Some(l) = labels.get(t[0] as usize).and_then(|l| *l)
                && let Some(s) = size.get_mut(l)
            {
                *s += 1;
            }
        }
        let small: Vec<bool> = size.iter().map(|&s| s < options.min_piece_triangles).collect();
        // Never drop every piece.
        if small.iter().any(|s| !s) {
            report.removed_pieces = small.iter().filter(|s| **s).count();
            tris.retain(|t| !labels.get(t[0] as usize).and_then(|l| *l).and_then(|l| small.get(l).copied()).unwrap_or(false));
        }
    }
    report.split_edges = split_t_junctions(&points, &mut tris, tol);
    report.flipped_triangles = orient(&mut tris);
    if options.fill_holes {
        let (filled, added, open) = fill_holes(&mut points, &mut tris);
        report.filled_holes = filled;
        report.added_triangles = added;
        report.open_holes = open;
    }
    report.inverted_pieces = outward(&points, &mut tris);
    // Drop vertices no triangle uses any more.
    let (points, tris) = compact(&points, &tris);
    if tris.is_empty() {
        return Err(RepairError::Empty);
    }
    Ok((points, tris, report))
}

/// Merge vertices closer than `tol`: the kept positions (the first of each cluster, unmoved)
/// and, per input vertex, its index among them.
fn weld(positions: &[Vec3], tol: f64) -> (Vec<Vec3>, Vec<u32>) {
    let mut out: Vec<Vec3> = Vec::with_capacity(positions.len());
    let mut remap: Vec<u32> = Vec::with_capacity(positions.len());
    let cell = tol.max(1e-12);
    let key = |p: Vec3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::with_capacity(positions.len());
    for &p in positions {
        let k = key(p);
        let mut found = None;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(list) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) else { continue };
                    // A cell holds few points unless the file stacks many in one spot; a short
                    // look keeps a hostile file linear.
                    for &i in list.iter().take(64) {
                        if out.get(i as usize).is_some_and(|q| q.dist(p) <= tol) {
                            found = Some(i);
                            break 'search;
                        }
                    }
                }
            }
        }
        let i = match found {
            Some(i) => i,
            None => {
                let i = u32::try_from(out.len()).unwrap_or(u32::MAX);
                out.push(p);
                grid.entry(k).or_default().push(i);
                i
            }
        };
        remap.push(i);
    }
    (out, remap)
}

fn map_triangles(triangles: &[[u32; 3]], remap: &[u32]) -> Vec<[u32; 3]> {
    triangles.iter().filter_map(|t| Some([*remap.get(t[0] as usize)?, *remap.get(t[1] as usize)?, *remap.get(t[2] as usize)?])).collect()
}

fn distinct_used(triangles: &[[u32; 3]], n: usize) -> usize {
    let mut seen = vec![false; n];
    let mut count = 0;
    for &i in triangles.iter().flatten() {
        if let Some(s) = seen.get_mut(i as usize)
            && !*s
        {
            *s = true;
            count += 1;
        }
    }
    count
}

/// Distinct places (exact coordinates) of the vertices triangles use: vertices repeated at the
/// same place are one, so only real cracks count as welded.
fn distinct_places(positions: &[Vec3], triangles: &[[u32; 3]]) -> usize {
    let mut seen = std::collections::HashSet::new();
    for &i in triangles.iter().flatten() {
        if let Some(p) = positions.get(i as usize) {
            seen.insert([(p.x + 0.0).to_bits(), (p.y + 0.0).to_bits(), (p.z + 0.0).to_bits()]);
        }
    }
    seen.len()
}

fn distinct_used_mapped(triangles: &[[u32; 3]], remap: &[u32], n: usize) -> usize {
    distinct_used(&map_triangles(triangles, remap), n)
}

/// Two corners in one place, or no area at all.
fn degenerate(points: &[Vec3], t: &[u32; 3]) -> bool {
    if t[0] == t[1] || t[1] == t[2] || t[2] == t[0] {
        return true;
    }
    let (Some(a), Some(b), Some(c)) = (points.get(t[0] as usize), points.get(t[1] as usize), points.get(t[2] as usize)) else { return true };
    (*b - *a).cross(*c - *a).normalized().is_none()
}

/// Triangles on the same three corners as an earlier one are dropped (either way round).
fn without_duplicates(tris: Vec<[u32; 3]>) -> (Vec<[u32; 3]>, usize) {
    let mut seen: std::collections::HashSet<[u32; 3]> = std::collections::HashSet::with_capacity(tris.len());
    let mut out = Vec::with_capacity(tris.len());
    let mut dropped = 0;
    for t in tris {
        let mut k = t;
        k.sort_unstable();
        if seen.insert(k) {
            out.push(t);
        } else {
            dropped += 1;
        }
    }
    (out, dropped)
}

/// Every triangle side as (low vertex, high vertex, triangle, runs low to high), sorted.
fn sides(tris: &[[u32; 3]]) -> Vec<(u32, u32, u32, bool)> {
    let mut out = Vec::with_capacity(tris.len().saturating_mul(3));
    for (i, t) in tris.iter().enumerate() {
        let i = u32::try_from(i).unwrap_or(u32::MAX);
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            out.push((a.min(b), a.max(b), i, a < b));
        }
    }
    out.sort_unstable();
    out
}

/// Drop each triangle that would be a third on one of its sides. Returns the triangles kept and
/// how many were dropped.
fn trim_overfull(tris: &[[u32; 3]]) -> (Vec<[u32; 3]>, usize) {
    let all = sides(tris);
    if !all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).any(|g| g.len() > 2) {
        return (tris.to_vec(), 0);
    }
    let mut count: HashMap<(u32, u32), u8> = HashMap::with_capacity(all.len() / 2 + 1);
    let mut out = Vec::with_capacity(tris.len());
    let mut dropped = 0;
    for t in tris {
        let keys = [(t[0].min(t[1]), t[0].max(t[1])), (t[1].min(t[2]), t[1].max(t[2])), (t[2].min(t[0]), t[2].max(t[0]))];
        if keys.iter().any(|k| count.get(k).copied().unwrap_or(0) >= 2) {
            dropped += 1;
            continue;
        }
        for k in keys {
            *count.entry(k).or_default() += 1;
        }
        out.push(*t);
    }
    (out, dropped)
}

/// Label each vertex used by a triangle with its piece; the labels and how many pieces.
fn pieces(tris: &[[u32; 3]], n: usize) -> (Vec<Option<usize>>, usize) {
    let mut parent: Vec<u32> = (0..u32::try_from(n).unwrap_or(u32::MAX)).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        let mut guard = 0usize;
        while let Some(&p) = parent.get(x as usize) {
            if p == x || guard > 64 {
                break;
            }
            let gp = parent.get(p as usize).copied().unwrap_or(p);
            if let Some(slot) = parent.get_mut(x as usize) {
                *slot = gp;
            }
            x = gp;
            guard += 1;
        }
        x
    }
    for t in tris {
        let a = find(&mut parent, t[0]);
        for &v in &t[1..] {
            let b = find(&mut parent, v);
            if a != b
                && let Some(slot) = parent.get_mut(b as usize)
            {
                *slot = a;
            }
        }
    }
    let mut used = vec![false; n];
    for &v in tris.iter().flatten() {
        if let Some(u) = used.get_mut(v as usize) {
            *u = true;
        }
    }
    let mut labels: Vec<Option<usize>> = vec![None; n];
    let mut root_label: HashMap<u32, usize> = HashMap::new();
    for v in 0..n {
        if !used.get(v).copied().unwrap_or(false) {
            continue;
        }
        let r = find(&mut parent, u32::try_from(v).unwrap_or(u32::MAX));
        let next = root_label.len();
        let l = *root_label.entry(r).or_insert(next);
        if let Some(slot) = labels.get_mut(v) {
            *slot = Some(l);
        }
    }
    let count = root_label.len();
    (labels, count)
}

/// Rings among the open sides: connected groups of them.
fn rings(boundary: &[(u32, u32)], n: usize) -> usize {
    if boundary.is_empty() {
        return 0;
    }
    let tris: Vec<[u32; 3]> = boundary.iter().map(|&(a, b)| [a, b, b]).collect();
    pieces(&tris, n).1
}

/// Turn triangles over so neighbours run their common side opposite ways, piece by piece (a side
/// shared by more than two is not followed). Returns how many were turned.
fn orient(tris: &mut [[u32; 3]]) -> usize {
    let all = sides(tris);
    let mut neighbours: Vec<Vec<u32>> = vec![Vec::new(); tris.len()];
    for g in all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        if let [a, b] = g {
            if let Some(n) = neighbours.get_mut(a.2 as usize) {
                n.push(b.2);
            }
            if let Some(n) = neighbours.get_mut(b.2 as usize) {
                n.push(a.2);
            }
        }
    }
    let runs = |t: &[u32; 3], a: u32, b: u32| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].contains(&(a, b));
    let mut done = vec![false; tris.len()];
    let mut flipped = 0;
    for start in 0..tris.len() {
        if done.get(start).copied().unwrap_or(true) {
            continue;
        }
        if let Some(d) = done.get_mut(start) {
            *d = true;
        }
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            let Some(t) = tris.get(i).copied() else { continue };
            let list = neighbours.get(i).cloned().unwrap_or_default();
            for j in list {
                let j = j as usize;
                if done.get(j).copied().unwrap_or(true) {
                    continue;
                }
                if let Some(d) = done.get_mut(j) {
                    *d = true;
                }
                if let Some(u) = tris.get_mut(j) {
                    // Their common side: the one `t` runs.
                    let shared = [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].into_iter().find(|&(a, b)| u.contains(&a) && u.contains(&b));
                    if let Some((a, b)) = shared
                        && runs(u, a, b)
                    {
                        u.swap(1, 2);
                        flipped += 1;
                    }
                }
                stack.push(j);
            }
        }
    }
    flipped
}

/// Most splits [`split_t_junctions`] makes.
const MAX_SPLITS: usize = 1_000_000;

/// Split each open side that another open side's vertex lies on (a T-junction: one face cut
/// finer than its neighbour along their common edge), so the sides on both faces match and
/// meet. Returns the sides split.
fn split_t_junctions(points: &[Vec3], tris: &mut Vec<[u32; 3]>, tol: f64) -> usize {
    let mut splits = 0;
    for _pass in 0..64 {
        let all = sides(tris);
        // Open sides as their triangle runs them, with the triangle.
        let open: Vec<(u32, u32, usize)> = all
            .chunk_by(|a, b| (a.0, a.1) == (b.0, b.1))
            .filter_map(|g| match g {
                [one] => Some(if one.3 { (one.0, one.1, one.2 as usize) } else { (one.1, one.0, one.2 as usize) }),
                _ => None,
            })
            .collect();
        if open.is_empty() {
            break;
        }
        let mut ends: Vec<u32> = open.iter().flat_map(|&(a, b, _)| [a, b]).collect();
        ends.sort_unstable();
        ends.dedup();
        // A grid of the open sides' ends, cells about a typical open side long.
        let mut lengths: Vec<f64> = open
            .iter()
            .filter_map(|&(a, b, _)| Some(points.get(a as usize)?.dist(*points.get(b as usize)?)))
            .filter(|l| l.is_finite() && *l > 0.0)
            .collect();
        if lengths.is_empty() {
            break;
        }
        let mid = lengths.len() / 2;
        let cell = lengths.select_nth_unstable_by(mid, f64::total_cmp).1.max(tol * 4.0);
        let key = |p: Vec3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
        let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
        for &v in &ends {
            if let Some(p) = points.get(v as usize) {
                grid.entry(key(*p)).or_default().push(v);
            }
        }
        let mut split_tri: HashMap<usize, (u32, u32, u32)> = HashMap::new();
        for &(a, b, t) in &open {
            if split_tri.contains_key(&t) {
                continue;
            }
            let (Some(&pa), Some(&pb)) = (points.get(a as usize), points.get(b as usize)) else { continue };
            let d = pb - pa;
            let len2 = d.dot(d);
            if !(len2 > 0.0) {
                continue;
            }
            let (lo, hi) = (key(pa.min(pb)), key(pa.max(pb)));
            // A side crossing very many cells is walked only near its ends' cells.
            let cells = (hi.0 - lo.0 + 1).saturating_mul(hi.1 - lo.1 + 1).saturating_mul(hi.2 - lo.2 + 1);
            if cells > 4096 {
                continue;
            }
            let mut best: Option<(f64, u32)> = None;
            for x in lo.0 - 1..=hi.0 + 1 {
                for y in lo.1 - 1..=hi.1 + 1 {
                    for z in lo.2 - 1..=hi.2 + 1 {
                        for &v in grid.get(&(x, y, z)).into_iter().flatten() {
                            if v == a || v == b {
                                continue;
                            }
                            let Some(&pv) = points.get(v as usize) else { continue };
                            let s = (pv - pa).dot(d) / len2;
                            if !(s > 1e-9 && s < 1.0 - 1e-9) {
                                continue;
                            }
                            if pv.dist(pa + d * s) <= tol && best.is_none_or(|(bs, _)| s < bs) {
                                best = Some((s, v));
                            }
                        }
                    }
                }
            }
            if let Some((_, v)) = best {
                split_tri.insert(t, (a, b, v));
            }
        }
        if split_tri.is_empty() {
            break;
        }
        for (t, (a, b, v)) in split_tri {
            let Some(tri) = tris.get(t).copied() else { continue };
            // The corner opposite the side, keeping the triangle's turn: (a, b, c) → (a, v, c), (v, b, c).
            let Some(c) = tri.iter().copied().find(|&x| x != a && x != b) else { continue };
            if let Some(slot) = tris.get_mut(t) {
                *slot = [a, v, c];
            }
            tris.push([v, b, c]);
            splits += 1;
            if splits >= MAX_SPLITS {
                return splits;
            }
        }
    }
    splits
}

/// Fill every ring of open sides with triangles. Returns the holes filled, the triangles added
/// and the holes left open.
fn fill_holes(points: &mut Vec<Vec3>, tris: &mut Vec<[u32; 3]>) -> (usize, usize, usize) {
    let all = sides(tris);
    // Open sides as the triangle runs them.
    let mut open: Vec<(u32, u32)> = Vec::new();
    for g in all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        if let [one] = g {
            open.push(if one.3 { (one.0, one.1) } else { (one.1, one.0) });
        }
    }
    if open.is_empty() {
        return (0, 0, 0);
    }
    let mut from: HashMap<u32, Vec<usize>> = HashMap::with_capacity(open.len());
    for (k, &(a, _)) in open.iter().enumerate() {
        from.entry(a).or_default().push(k);
    }
    let mut used = vec![false; open.len()];
    let mut loops: Vec<Vec<u32>> = Vec::new();
    for start in 0..open.len() {
        if used.get(start).copied().unwrap_or(true) {
            continue;
        }
        // Walk head to tail until back at the start or stuck.
        let mut walk: Vec<u32> = Vec::new();
        let mut k = start;
        let Some(&(first, _)) = open.get(start) else { continue };
        let mut closed = false;
        for _ in 0..=open.len() {
            if let Some(u) = used.get_mut(k) {
                *u = true;
            }
            let Some(&(a, b)) = open.get(k) else { break };
            walk.push(a);
            if b == first {
                closed = true;
                break;
            }
            let next = from.get(&b).and_then(|list| list.iter().copied().find(|&j| !used.get(j).copied().unwrap_or(true)));
            match next {
                Some(j) => k = j,
                None => break,
            }
        }
        if !closed {
            continue;
        }
        // Split the walk where it passes a vertex twice: each simple ring is a hole of its own.
        let mut stack: Vec<u32> = Vec::new();
        let mut at: HashMap<u32, usize> = HashMap::new();
        for v in walk {
            if let Some(&p) = at.get(&v) {
                let ring: Vec<u32> = stack.drain(p..).collect();
                for r in &ring {
                    at.remove(r);
                }
                if ring.len() >= 3 {
                    loops.push(ring);
                }
            }
            at.insert(v, stack.len());
            stack.push(v);
        }
        if stack.len() >= 3 {
            loops.push(stack);
        }
    }
    let total = loops.len();
    let mut filled = 0;
    let mut added = 0;
    for ring in loops.into_iter().take(MAX_HOLES) {
        let new = fill_ring(points, &ring);
        if new.is_empty() {
            continue;
        }
        added += new.len();
        tris.extend(new);
        filled += 1;
    }
    let open_holes = total - filled;
    (filled, added, open_holes)
}

/// Triangles that close one ring of open sides, `ring` in the order its triangles run the sides:
/// the new triangles run them the other way.
fn fill_ring(points: &mut Vec<Vec3>, ring: &[u32]) -> Vec<[u32; 3]> {
    let n = ring.len();
    let at = |i: u32| points.get(i as usize).copied();
    if n == 3 {
        return match ring {
            [a, b, c] => vec![[*a, *c, *b]],
            _ => Vec::new(),
        };
    }
    let Some(pts) = ring.iter().map(|&i| at(i)).collect::<Option<Vec<Vec3>>>() else { return Vec::new() };
    // Newell's normal: the ring is counter-clockwise about it.
    let mut normal = Vec3::ZERO;
    for (k, p) in pts.iter().enumerate() {
        let q = pts.get((k + 1) % n).copied().unwrap_or(*p);
        normal += Vec3::new((p.y - q.y) * (p.z + q.z), (p.z - q.z) * (p.x + q.x), (p.x - q.x) * (p.y + q.y));
    }
    if n <= MAX_EAR_SIDES
        && let Some(normal) = normal.normalized()
    {
        let u = normal.any_perp().normalized().unwrap_or(Vec3::X);
        let v = normal.cross(u);
        let flat: Vec<Vec2> = pts.iter().map(|p| Vec2::new(p.dot(u), p.dot(v))).collect();
        if let Some(ears) = ear_clip(&flat) {
            return ears.into_iter().filter_map(|[a, b, c]| Some([*ring.get(a)?, *ring.get(c)?, *ring.get(b)?])).collect();
        }
    }
    // A fan around a new vertex at the ring's centre.
    let centre = pts.iter().fold(Vec3::ZERO, |s, p| s + *p) * (1.0 / n as f64);
    let Ok(c) = u32::try_from(points.len()) else { return Vec::new() };
    points.push(centre);
    (0..n).filter_map(|k| Some([*ring.get(k)?, c, *ring.get((k + 1) % n)?])).collect()
}

/// Ear clipping of a simple counter-clockwise polygon: triangles as index triples,
/// counter-clockwise. `None` when no ear is found (the projection crosses itself).
fn ear_clip(poly: &[Vec2]) -> Option<Vec<[usize; 3]>> {
    let n = poly.len();
    let mut idx: Vec<usize> = (0..n).collect();
    let area: f64 = (0..n).map(|k| poly.get(k).zip(poly.get((k + 1) % n)).map_or(0.0, |(p, q)| p.cross(*q))).sum();
    if !area.is_finite() || area == 0.0 {
        return None;
    }
    // The ring may run clockwise in the projection when it is not flat: follow its own turn.
    let sign = area.signum();
    let pt = |i: usize| poly.get(i).copied().unwrap_or(Vec2::new(0.0, 0.0));
    let mut out = Vec::with_capacity(n.saturating_sub(2));
    let mut guard = 0usize;
    while idx.len() > 3 {
        guard += 1;
        if guard > n * n + 16 {
            return None;
        }
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let (Some(&a), Some(&b), Some(&c)) = (idx.get((k + m - 1) % m), idx.get(k), idx.get((k + 1) % m)) else { return None };
            let (pa, pb, pc) = (pt(a), pt(b), pt(c));
            let turn = (pb - pa).cross(pc - pb) * sign;
            if turn <= 0.0 {
                continue;
            }
            let inside = idx.iter().any(|&j| {
                let q = pt(j);
                j != a && j != b && j != c && q != pa && q != pb && q != pc && in_triangle(q, pa, pb, pc, sign)
            });
            if inside {
                continue;
            }
            out.push([a, b, c]);
            idx.remove(k);
            clipped = true;
            break;
        }
        if !clipped {
            return None;
        }
    }
    if let [a, b, c] = idx[..] {
        out.push([a, b, c]);
    }
    // A triangle with no area (the last three corners in a line) would not close the hole.
    let flat = out.iter().any(|&[a, b, c]| (pt(b) - pt(a)).cross(pt(c) - pt(a)) * sign <= 0.0);
    if flat { None } else { Some(out) }
}

fn in_triangle(p: Vec2, a: Vec2, b: Vec2, c: Vec2, sign: f64) -> bool {
    let d1 = (b - a).cross(p - a) * sign;
    let d2 = (c - b).cross(p - b) * sign;
    let d3 = (a - c).cross(p - c) * sign;
    d1 > 0.0 && d2 > 0.0 && d3 > 0.0
}

/// Turn each closed piece that encloses a negative volume inside out. Returns how many were.
fn outward(points: &[Vec3], tris: &mut [[u32; 3]]) -> usize {
    let (labels, count) = pieces(tris, points.len());
    let mut volume = vec![0.0f64; count];
    for t in tris.iter() {
        let (Some(a), Some(b), Some(c)) = (points.get(t[0] as usize), points.get(t[1] as usize), points.get(t[2] as usize)) else { continue };
        if let Some(l) = labels.get(t[0] as usize).and_then(|l| *l)
            && let Some(v) = volume.get_mut(l)
        {
            *v += a.dot(b.cross(*c));
        }
    }
    // Only pieces with no open side have a meaningful volume.
    let mut open_piece = vec![false; count];
    let all = sides(tris);
    for g in all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        if g.len() != 2
            && let Some(first) = g.first()
            && let Some(l) = labels.get(first.0 as usize).and_then(|l| *l)
            && let Some(o) = open_piece.get_mut(l)
        {
            *o = true;
        }
    }
    let turn: Vec<bool> = volume.iter().zip(&open_piece).map(|(v, open)| !open && *v < 0.0).collect();
    for t in tris.iter_mut() {
        if labels.get(t[0] as usize).and_then(|l| *l).and_then(|l| turn.get(l).copied()).unwrap_or(false) {
            t.swap(1, 2);
        }
    }
    turn.iter().filter(|t| **t).count()
}

/// Keep only the vertices triangles use, renumbered in first-use order.
fn compact(points: &[Vec3], tris: &[[u32; 3]]) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let mut map: Vec<Option<u32>> = vec![None; points.len()];
    let mut out_points = Vec::new();
    let mut out_tris = Vec::with_capacity(tris.len());
    for t in tris {
        let mut nt = [0u32; 3];
        let mut ok = true;
        for (slot, &v) in nt.iter_mut().zip(t) {
            match map.get(v as usize).copied().flatten() {
                Some(i) => *slot = i,
                None => {
                    let (Some(p), Ok(i)) = (points.get(v as usize), u32::try_from(out_points.len())) else {
                        ok = false;
                        break;
                    };
                    out_points.push(*p);
                    if let Some(m) = map.get_mut(v as usize) {
                        *m = Some(i);
                    }
                    *slot = i;
                }
            }
        }
        if ok {
            out_tris.push(nt);
        }
    }
    (out_points, out_tris)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed axis-aligned box from (0,0,0) to (w,h,d), 12 triangles, outward.
    fn cube(w: f64, h: f64, d: f64) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let p = vec![
            Vec3::new(0., 0., 0.),
            Vec3::new(w, 0., 0.),
            Vec3::new(w, h, 0.),
            Vec3::new(0., h, 0.),
            Vec3::new(0., 0., d),
            Vec3::new(w, 0., d),
            Vec3::new(w, h, d),
            Vec3::new(0., h, d),
        ];
        let t =
            vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]];
        (p, t)
    }

    fn volume(p: &[Vec3], t: &[[u32; 3]]) -> f64 {
        t.iter().map(|t| p[t[0] as usize].dot(p[t[1] as usize].cross(p[t[2] as usize]))).sum::<f64>() / 6.0
    }

    #[test]
    fn a_closed_box_is_closed_and_needs_nothing() {
        let (p, t) = cube(10., 20., 30.);
        let c = check(&p, &t).unwrap();
        assert!(c.is_closed(), "{c:?}");
        assert_eq!((c.triangles, c.vertices, c.pieces, c.holes), (12, 8, 1, 0));
        let (q, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
        assert!(!r.changed(), "{r:?}");
        assert_eq!(u.len(), 12);
        assert!((volume(&q, &u) - 6000.0).abs() < 1e-9);
    }

    #[test]
    fn a_box_with_a_missing_side_is_filled_back_to_its_volume() {
        let (p, mut t) = cube(10., 20., 30.);
        t.drain(2..4); // the top
        let c = check(&p, &t).unwrap();
        assert_eq!((c.open_edges, c.holes), (4, 1));
        assert!(!c.is_closed());
        let (q, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
        assert_eq!((r.filled_holes, r.added_triangles, r.open_holes), (1, 2, 0));
        let after = check(&q, &u).unwrap();
        assert!(after.is_closed(), "{after:?}");
        assert!((volume(&q, &u) - 6000.0).abs() < 1e-9, "{}", volume(&q, &u));
    }

    #[test]
    fn a_soup_of_unshared_corners_with_cracks_is_welded_closed() {
        // Every triangle has its own corners, a hair apart: what many STL writers produce.
        let (p, t) = cube(5., 5., 5.);
        let mut soup = Vec::new();
        let mut tris = Vec::new();
        for (k, tri) in t.iter().enumerate() {
            let base = soup.len() as u32;
            for &v in tri {
                let jitter = 1e-6 * (k as f64 % 3.0);
                soup.push(p[v as usize] + Vec3::new(jitter, -jitter, jitter));
            }
            tris.push([base, base + 1, base + 2]);
        }
        let c = check(&soup, &tris).unwrap();
        assert!(!c.is_closed(), "cracks wider than the check tolerance stay open: {c:?}");
        let (q, u, r) = repair(&soup, &tris, &RepairOptions::default()).unwrap();
        assert!(r.welded_vertices > 0);
        assert_eq!(q.len(), 8);
        assert!(check(&q, &u).unwrap().is_closed());
        assert!((volume(&q, &u) - 125.0).abs() < 1e-3);
    }

    #[test]
    fn flipped_duplicate_and_collapsed_triangles_are_fixed() {
        let (p, mut t) = cube(1., 1., 1.);
        t[5].swap(1, 2); // one facet faces in
        t.push(t[0]); // a repeat
        t.push([0, 0, 1]); // collapsed
        t.push([0, 1, 1]);
        let c = check(&p, &t).unwrap();
        assert_eq!(c.duplicate_triangles, 1);
        assert_eq!(c.degenerate_triangles, 2);
        assert!(c.flipped_edges > 0);
        let (q, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
        assert_eq!((r.removed_duplicate, r.removed_degenerate, r.flipped_triangles), (1, 2, 1));
        assert!(check(&q, &u).unwrap().is_closed());
        assert!((volume(&q, &u) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn an_inside_out_box_is_turned_outward() {
        let (p, mut t) = cube(2., 2., 2.);
        t.iter_mut().for_each(|t| t.swap(1, 2));
        let (q, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
        assert_eq!(r.inverted_pieces, 1);
        assert!((volume(&q, &u) - 8.0).abs() < 1e-12);
    }

    #[test]
    fn a_fin_on_a_side_is_trimmed_and_the_box_stays_closed() {
        let (mut p, mut t) = cube(1., 1., 1.);
        p.push(Vec3::new(0.5, 0.5, 3.0));
        t.push([0, 1, 8]); // a third triangle on side 0-1
        let c = check(&p, &t).unwrap();
        assert_eq!(c.non_manifold_edges, 1);
        let (q, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
        assert_eq!(r.removed_non_manifold, 1);
        assert!(check(&q, &u).unwrap().is_closed());
        assert!((volume(&q, &u) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_large_round_hole_is_filled_by_ears_or_a_fan() {
        // An open cylinder wall with two rings of n sides: both caps are filled.
        for n in [8usize, 64, MAX_EAR_SIDES + 10] {
            let mut p = Vec::new();
            for z in [0.0, 5.0] {
                for k in 0..n {
                    let a = k as f64 / n as f64 * std::f64::consts::TAU;
                    p.push(Vec3::new(a.cos() * 10.0, a.sin() * 10.0, z));
                }
            }
            let mut t = Vec::new();
            for k in 0..n {
                let (a, b) = (k as u32, ((k + 1) % n) as u32);
                let (c, d) = (a + n as u32, b + n as u32);
                t.push([a, b, d]);
                t.push([a, d, c]);
            }
            let c = check(&p, &t).unwrap();
            assert_eq!(c.holes, 2, "n = {n}");
            let (q, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
            assert_eq!(r.filled_holes, 2, "n = {n}");
            assert!(check(&q, &u).unwrap().is_closed(), "n = {n}");
            let expected = 0.5 * n as f64 * (std::f64::consts::TAU / n as f64).sin() * 100.0 * 5.0;
            assert!((volume(&q, &u) - expected).abs() < 1e-6 * expected, "n = {n}: {} vs {expected}", volume(&q, &u));
        }
    }

    #[test]
    fn small_pieces_are_dropped_only_on_request() {
        let (mut p, mut t) = cube(10., 10., 10.);
        // A stray tetrahedron (4 triangles) beside the box.
        let off = p.len() as u32;
        p.extend([Vec3::new(50., 0., 0.), Vec3::new(51., 0., 0.), Vec3::new(50., 1., 0.), Vec3::new(50., 0., 1.)]);
        t.extend([[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]].map(|t: [u32; 3]| t.map(|v| v + off)));
        assert_eq!(check(&p, &t).unwrap().pieces, 2);
        let (_, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
        assert_eq!((u.len(), r.removed_pieces), (16, 0));
        let (_, u, r) = repair(&p, &t, &RepairOptions { min_piece_triangles: 5, ..RepairOptions::default() }).unwrap();
        assert_eq!((u.len(), r.removed_pieces), (12, 1));
    }

    #[test]
    fn a_t_junction_is_split_so_the_faces_meet_without_slivers() {
        // A box whose top is cut in two along x = 5 but whose side walls are not: the cut's
        // ends lie on the walls' top sides.
        let (mut p, t) = cube(10., 10., 10.);
        p.extend([Vec3::new(5., 0., 10.), Vec3::new(5., 10., 10.)]); // 8, 9
        let mut t: Vec<[u32; 3]> = t.into_iter().filter(|t| !t.iter().all(|&v| v >= 4)).collect();
        t.extend([[4, 8, 9], [4, 9, 7], [8, 5, 6], [8, 6, 9]]);
        let c = check(&p, &t).unwrap();
        assert!(!c.is_closed());
        let (q, u, r) = repair(&p, &t, &RepairOptions::default()).unwrap();
        assert_eq!(r.split_edges, 2, "{r:?}");
        assert_eq!(r.filled_holes, 0, "nothing left to fill: {r:?}");
        let after = check(&q, &u).unwrap();
        assert!(after.is_closed(), "{after:?}");
        assert!((volume(&q, &u) - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn hostile_input_is_refused() {
        assert_eq!(check(&[Vec3::ZERO], &[[0, 1, 2]]), Err(RepairError::MissingVertex));
        assert_eq!(check(&[Vec3::new(f64::NAN, 0., 0.)], &[]), Err(RepairError::BadCoordinates));
        let (p, t) = cube(1., 1., 1.);
        assert_eq!(repair(&p, &t, &RepairOptions { weld: Some(-1.0), ..RepairOptions::default() }).err(), Some(RepairError::BadTolerance));
        assert_eq!(repair(&p, &[[0, 0, 0]], &RepairOptions::default()).err(), Some(RepairError::Empty));
    }
}
