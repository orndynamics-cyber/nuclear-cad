//! Recognition on reproducible test parts whose expected selections are worked out from their
//! dimensions, independently of the algorithm: a ribbed plate with 30 square cells (26 plain
//! ones and 4 with a screw boss), the same plate turned away from Z, the plate inserted from a
//! STEP file without history, a part with a real pattern feature, and a part whose equal-length
//! upright edges play different roles.

use serde_json::json;

use super::*;
use crate::Session;

// The plate: COLS x ROWS square cells of CELL, between ribs RIB thick, FLOOR thick, H high.
const COLS: usize = 6;
const ROWS: usize = 5;
const CELL: f64 = 12.0;
const RIB: f64 = 3.0;
const H: f64 = 10.0;
const FLOOR: f64 = 2.0;
/// Bosses stand in these cells (column, row), radius BOSS, with a hole HOLE.
const BOSSES: [(usize, usize); 4] = [(1, 1), (4, 1), (1, 3), (4, 3)];
const BOSS: f64 = 7.0;
const HOLE: f64 = 1.6;

fn run(s: &mut Session, id: &str, p: serde_json::Value) {
    if let Err(e) = s.execute(id, &p) {
        panic!("{id} {p}: {e}");
    }
}

fn cell_origin(c: usize, r: usize) -> (f64, f64) {
    (RIB + c as f64 * (CELL + RIB), RIB + r as f64 * (CELL + RIB))
}

fn cell_centre(c: usize, r: usize) -> (f64, f64) {
    let (x, y) = cell_origin(c, r);
    (x + CELL / 2.0, y + CELL / 2.0)
}

fn plate_size() -> (f64, f64) {
    (COLS as f64 * (CELL + RIB) + RIB, ROWS as f64 * (CELL + RIB) + RIB)
}

/// Build the plate as body "Plate".
fn plate(s: &mut Session) {
    let (l, w) = plate_size();
    run(s, "solid.box", json!({"length": l, "width": w, "height": H, "corner": [0, 0, 0], "body_name": "Plate"}));
    for c in 0..COLS {
        for r in 0..ROWS {
            let (x, y) = cell_origin(c, r);
            run(
                s,
                "solid.box",
                json!({"length": CELL, "width": CELL, "height": H, "corner": [x, y, FLOOR], "operation": "cut", "targets": ["Plate"]}),
            );
        }
    }
    for (c, r) in BOSSES {
        let (x, y) = cell_centre(c, r);
        run(s, "solid.cylinder", json!({"radius": BOSS, "height": H - FLOOR, "base": [x, y, FLOOR], "operation": "join", "targets": ["Plate"]}));
        run(s, "solid.cylinder", json!({"radius": HOLE, "height": H + 2.0, "base": [x, y, -1.0], "operation": "cut", "targets": ["Plate"]}));
    }
}

/// Where the inside rib corners are (x, y): four per cell.
fn expected_corners() -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for c in 0..COLS {
        for r in 0..ROWS {
            let (x, y) = cell_origin(c, r);
            for (dx, dy) in [(0.0, 0.0), (CELL, 0.0), (0.0, CELL), (CELL, CELL)] {
                out.push((x + dx, y + dy));
            }
        }
    }
    out
}

/// Where the ribs meet the bosses (x, y): two on each wall of a boss's cell.
fn expected_junctions() -> Vec<(f64, f64)> {
    let half = CELL / 2.0;
    let chord = (BOSS * BOSS - half * half).sqrt();
    let mut out = Vec::new();
    for (c, r) in BOSSES {
        let (cx, cy) = cell_centre(c, r);
        for s in [-1.0, 1.0] {
            for t in [-1.0, 1.0] {
                out.push((cx + s * half, cy + t * chord));
                out.push((cx + t * chord, cy + s * half));
            }
        }
    }
    out
}

fn exterior_corners() -> Vec<(f64, f64)> {
    let (l, w) = plate_size();
    vec![(0.0, 0.0), (l, 0.0), (0.0, w), (l, w)]
}

/// A rotation (Rodrigues) about `axis` through the origin by `angle` radians.
fn rotate(p: Vec3, axis: Vec3, angle: f64) -> Vec3 {
    let k = axis.normalized().unwrap_or(Vec3::Z);
    p * angle.cos() + k.cross(p) * angle.sin() + k * (k.dot(p) * (1.0 - angle.cos()))
}

/// The edges whose middles are at these upright positions (mid-height between `z0` and `z1`),
/// moved by `turn`: (found, missing).
fn upright_at(f: &Facts, xy: &[(f64, f64)], z: f64, turn: &dyn Fn(Vec3) -> Vec3) -> (BTreeSet<usize>, usize) {
    let mut found = BTreeSet::new();
    let mut missing = 0;
    for (x, y) in xy {
        let p = turn(Vec3::new(*x, *y, z));
        match f.edges.iter().enumerate().map(|(i, e)| (e.mid.dist(p), i)).min_by(|a, b| a.0.total_cmp(&b.0)) {
            Some((d, i)) if d < 1e-3 => {
                found.insert(i);
            }
            _ => missing += 1,
        }
    }
    (found, missing)
}

fn facts(s: &Session, body: &str) -> Facts {
    let st = s.world_state();
    let b = st.body(body).unwrap_or_else(|| panic!("no body {body}: {:?}", st.bodies.iter().map(|b| &b.name).collect::<Vec<_>>()));
    analyse_body(b)
}

/// Missed and wrongly suggested items of a result against an expected set.
fn diff(got: &[usize], want: &BTreeSet<usize>) -> (usize, usize) {
    let got: BTreeSet<usize> = got.iter().copied().collect();
    (want.difference(&got).count(), got.difference(want).count())
}

fn group(a: &Alternative, reason: Reason) -> &[usize] {
    a.groups.iter().find(|g| g.reason == Some(reason)).map_or(&[], |g| g.items.as_slice())
}

fn kind(ans: &Answer, k: Kind) -> &Alternative {
    ans.alternatives
        .iter()
        .find(|a| a.kind == k)
        .unwrap_or_else(|| panic!("no {k:?} in {:?}", ans.alternatives.iter().map(|a| (a.kind, a.count())).collect::<Vec<_>>()))
}

/// Check the plate's recognition, turned by `turn` (identity for the plain plate).
fn check_plate(f: &Facts, turn: &dyn Fn(Vec3) -> Vec3, label: &str) {
    let mid = (FLOOR + H) / 2.0;
    let (corners, miss_c) = upright_at(f, &expected_corners(), mid, turn);
    let (junctions, miss_j) = upright_at(f, &expected_junctions(), mid, turn);
    let (outside, miss_o) = upright_at(f, &exterior_corners(), H / 2.0, turn);
    assert_eq!((miss_c, miss_j, miss_o), (0, 0, 0), "{label}: the fixture's expected edges exist");
    assert_eq!((corners.len(), junctions.len(), outside.len()), (120, 32, 4), "{label}");
    // Two representative corners, in different cells.
    let examples: Vec<usize> = corners.iter().copied().take(1).chain(corners.iter().copied().skip(57).take(1)).collect();
    let ans = recognize(f, &Request::new(Target::Edges, Rule::Infer, examples.clone()));
    assert!(ans.problem.is_none());
    let first = ans.alternatives.first().expect("an alternative");
    assert_eq!(first.kind, Kind::InsideCorners, "{label}: narrowest first");
    let (missed, extra) = diff(first.main(), &corners);
    eprintln!("{label}: Inside corners: {} suggested, {missed} missed, {extra} wrong", first.count());
    assert_eq!((missed, extra), (0, 0), "{label}: inside rib corners");
    let (missed, extra) = diff(group(first, Reason::CylindricalWall), &junctions);
    eprintln!("{label}: Rib-to-boss junctions: {} suggested, {missed} missed, {extra} wrong", group(first, Reason::CylindricalWall).len());
    assert_eq!((missed, extra), (0, 0), "{label}: rib-to-boss junctions are their own group");
    let all: BTreeSet<usize> = corners.iter().chain(&junctions).chain(&outside).copied().collect();
    let parallel = kind(&ans, Kind::AllParallel);
    let (missed, extra) = diff(parallel.main(), &all);
    eprintln!("{label}: All parallel edges: {} suggested, {missed} missed, {extra} wrong", parallel.count());
    assert_eq!((missed, extra), (0, 0), "{label}: every upright sharp edge, no seams");
    // No hole rim, seam or horizontal edge in any of them.
    for a in &ans.alternatives {
        for g in &a.groups {
            for e in &g.items {
                assert!(matches!(f.edges[*e].curve, Curve::Line { .. }) && f.edges[*e].corner.sharp(), "{label}: {a:?}");
            }
        }
    }
    // An explicit rule: one example is enough.
    let one = recognize(f, &Request::new(Target::Edges, Rule::Parallel, examples[..1].to_vec()));
    assert_eq!(diff(one.alternatives[0].main(), &all), (0, 0), "{label}: Select Parallel Edges");
    let matching = recognize(f, &Request::new(Target::Edges, Rule::MatchingCorners, examples[..1].to_vec()));
    assert_eq!(diff(matching.alternatives[0].main(), &corners), (0, 0), "{label}: Select Matching Corners");
    assert_eq!(matching.alternatives.len(), 1);
}

#[test]
fn ribbed_plate_rib_corners_boss_junctions_and_all_parallel() {
    let mut s = Session::default();
    plate(&mut s);
    let f = facts(&s, "Plate");
    check_plate(&f, &|p| p, "plate");
    // Normal to the top face's plane: the same upright edges. Parallel to it: none upright.
    let top = f
        .faces
        .iter()
        .position(|x| x.surface == Surface::Plane && x.dir.is_some_and(|n| n.dot(Vec3::Z) > 0.99) && (x.centroid.z - H).abs() < 1e-6)
        .expect("top face");
    let mut normal = Request::new(Target::Edges, Rule::NormalToPlane, Vec::new());
    normal.reference = f.faces[top].dir;
    let n = recognize(&f, &normal);
    assert_eq!(n.alternatives[0].count(), 156);
    let mut flat = Request::new(Target::Edges, Rule::ParallelToPlane, Vec::new());
    flat.reference = f.faces[top].dir;
    let flat = recognize(&f, &flat);
    assert!(flat.alternatives[0].main().iter().all(|e| matches!(f.edges[*e].curve, Curve::Line { dir } if dir.z.abs() < 1e-6)));
    assert!(flat.alternatives[0].count() > 100);
    // A plain cell's floor as support face: its own four boundary edges, and the four upright
    // corners meeting it at a vertex.
    let (x, y) = cell_centre(0, 0);
    let floor = f.faces.iter().position(|q| q.surface == Surface::Plane && q.centroid.dist(Vec3::new(x, y, FLOOR)) < 1e-6).expect("a cell floor");
    let mut meeting = Request::new(Target::Edges, Rule::Parallel, Vec::new());
    meeting.reference = Some(Vec3::Z);
    meeting.scope = Scope::MeetingFace(floor);
    assert_eq!(recognize(&f, &meeting).alternatives[0].count(), 4, "upright edges meeting the floor");
    let mut own = Request::new(Target::Edges, Rule::ParallelToPlane, Vec::new());
    own.reference = Some(Vec3::Z);
    own.scope = Scope::FaceBoundary(floor);
    assert_eq!(recognize(&f, &own).alternatives[0].count(), 4, "the floor's own boundary");
    // Faces: a plain cell's floor matches the 26 plain cells' floors (the boss cells' floors
    // are another shape).
    let faces = recognize(&f, &Request::new(Target::Faces, Rule::Infer, vec![floor]));
    assert_eq!(kind(&faces, Kind::MatchingFaces).count(), 26);
    assert_eq!(edges_of_faces(&f, &[floor]).len(), 4);
    // Vertices: a cell's top corner matches the same corner of every cell; by valence, every
    // cell corner.
    let corner = Vec3::new(RIB, RIB, H);
    let v = f.vertices.iter().position(|q| q.point.dist(corner) < 1e-6).expect("a cell's top corner");
    let verts = recognize(&f, &Request::new(Target::Vertices, Rule::Infer, vec![v]));
    assert_eq!(kind(&verts, Kind::MatchingVertices).count(), 30);
    assert!(kind(&verts, Kind::VerticesSameValence).count() >= 120);
}

/// The same plate turned 35° about a tilted axis: with the plate's own geometry as reference,
/// the same physical corners match. No camera is involved: the analysis has no view input.
#[test]
fn rotated_plate_matches_the_same_physical_corners() {
    let mut s = Session::default();
    plate(&mut s);
    let axis = Vec3::new(1.0, 0.6, 0.2);
    let angle = 35f64.to_radians();
    run(&mut s, "solid.move", json!({"bodies": ["Plate"], "axis": [axis.x, axis.y, axis.z], "angle": "35 deg"}));
    let f = facts(&s, "Plate");
    check_plate(&f, &|p| rotate(p, axis, angle), "rotated plate");
    // Design Z is now no reference for the plate's uprights: Parallel to Z finds none of them.
    let mut z = Request::new(Target::Edges, Rule::Parallel, Vec::new());
    z.reference = Some(Vec3::Z);
    assert_eq!(recognize(&f, &z).alternatives[0].count(), 0);
}

/// Inserted from STEP: no feature history, the geometry path gives the same corners.
#[test]
fn imported_plate_without_history() {
    let mut s = Session::default();
    plate(&mut s);
    let dir = std::env::temp_dir().join(format!("nuclear-recognize-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("plate.step");
    run(&mut s, "file.export", json!({"path": path.to_string_lossy(), "format": "step"}));
    let mut t = Session::default();
    run(&mut t, "file.insert_step", json!({"path": path.to_string_lossy()}));
    let st = t.world_state();
    let name = st.bodies.first().map(|b| b.name.clone()).expect("an inserted body");
    let f = facts(&t, &name);
    check_plate(&f, &|p| p, "imported plate");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A real pattern feature: the pocket cut once and patterned 3 x 2. History says which edges
/// are the instances of a picked one.
#[test]
fn pattern_feature_instances_come_from_history() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 80, "width": 50, "height": 10, "corner": [0, 0, 0], "body_name": "Base"}));
    run(
        &mut s,
        "solid.box",
        json!({"length": 10, "width": 10, "height": 10, "corner": [5, 5, 4], "operation": "cut", "targets": ["Base"], "name": "Pocket"}),
    );
    run(
        &mut s,
        "solid.pattern.rectangular",
        json!({"features": ["Pocket"], "dir1": [1, 0, 0], "count1": 3, "spacing1": 25, "dir2": [0, 1, 0], "count2": 2, "spacing2": 25}),
    );
    let f = facts(&s, "Base");
    let corner = f.edges.iter().position(|e| e.mid.dist(Vec3::new(5.0, 5.0, 7.0)) < 1e-6).expect("the seed pocket's corner");
    let ans = recognize(&f, &Request::new(Target::Edges, Rule::PatternInstances, vec![corner]));
    let a = ans.alternatives.first().expect("pattern instances");
    eprintln!("pattern: {:?} {}", a.kind, a.count());
    assert_eq!(a.count(), 6, "the same corner of each of the 6 pockets: {:?}", a.kind);
    for e in a.main() {
        let m = f.edges[*e].mid;
        assert!(((m.x - 5.0) / 25.0).fract().abs() < 1e-6 && ((m.y - 5.0) / 25.0).fract().abs() < 1e-6, "{m:?}");
    }
    // Inferred: matching corners over the whole body (24), and the instances as an alternative.
    let all = recognize(&f, &Request::new(Target::Edges, Rule::Infer, vec![corner]));
    assert_eq!(kind(&all, Kind::InsideCorners).count(), 24);
}

/// Equal-length upright edges in different roles: a raised block's outside corners and a
/// pocket's inside corners, both 5 long. Parallel takes both; Matching Corners only the role
/// of the example.
#[test]
fn equal_length_uprights_parallel_versus_matching_corners() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 10, "corner": [0, 0, 0], "body_name": "P"}));
    run(&mut s, "solid.box", json!({"length": 15, "width": 15, "height": 5, "corner": [5, 5, 10], "operation": "join", "targets": ["P"]}));
    run(&mut s, "solid.box", json!({"length": 15, "width": 15, "height": 10, "corner": [35, 5, 5], "operation": "cut", "targets": ["P"]}));
    let f = facts(&s, "P");
    let at = |p: Vec3| f.edges.iter().position(|e| e.mid.dist(p) < 1e-6).expect("edge");
    let pocket = at(Vec3::new(35.0, 5.0, 7.5));
    let block = at(Vec3::new(5.0, 5.0, 12.5));
    assert!((f.edges[pocket].length - f.edges[block].length).abs() < 1e-9);
    let par = recognize(&f, &Request::new(Target::Edges, Rule::Parallel, vec![pocket]));
    assert_eq!(par.alternatives[0].count(), 12, "4 plate corners, 4 block corners, 4 pocket corners");
    let m = recognize(&f, &Request::new(Target::Edges, Rule::MatchingCorners, vec![pocket]));
    assert_eq!(m.alternatives[0].kind, Kind::InsideCorners);
    assert_eq!(m.alternatives[0].count(), 4);
    let m = recognize(&f, &Request::new(Target::Edges, Rule::MatchingCorners, vec![block]));
    assert_eq!(m.alternatives[0].kind, Kind::OutsideCorners);
    assert_eq!(m.alternatives[0].count(), 4, "the plate's own corners are taller");
    // One example of each role: no single corner rule explains both, parallel does.
    let both = recognize(&f, &Request::new(Target::Edges, Rule::Infer, vec![pocket, block]));
    assert!(both.alternatives.iter().all(|a| !matches!(a.kind, Kind::InsideCorners | Kind::OutsideCorners)), "{both:?}");
    assert!(both.alternatives.iter().any(|a| a.kind == Kind::AllParallel && a.count() == 12));
}

#[test]
fn instance_tags_and_hostile_requests() {
    assert_eq!(instance_base("F3:side:c1@F7.2|F1:top~2"), ("F1:top|F3:side:c1".to_owned(), true));
    assert_eq!(instance_base("F3:side:c1|F1:top"), ("F1:top|F3:side:c1".to_owned(), false));
    assert_eq!(instance_base("F2:-x@F3.2#[F2:+y,F2:-z@F3.2]|F2:-y"), ("F2:-x|F2:-y".to_owned(), true));
    assert_eq!(instance_base("@F|@F9.|~"), ("|@F|@F9.".to_owned(), false));
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "body_name": "B"}));
    let f = facts(&s, "B");
    assert_eq!(recognize(&f, &Request::new(Target::Edges, Rule::Infer, vec![9999])).problem, Some(Problem::UnknownExample));
    assert_eq!(recognize(&f, &Request::new(Target::Edges, Rule::Infer, vec![])).problem, Some(Problem::NoExamples));
    assert_eq!(recognize(&f, &Request::new(Target::Edges, Rule::Parallel, vec![])).problem, Some(Problem::NoReference));
    let mut r = Request::new(Target::Edges, Rule::Parallel, vec![]);
    r.reference = Some(Vec3::new(f64::NAN, 0.0, 0.0));
    assert_eq!(recognize(&f, &r).problem, Some(Problem::NoReference));
    r.reference = Some(Vec3::Z);
    r.angle_tol = f64::NAN;
    assert_eq!(recognize(&f, &r).alternatives[0].count(), 4);
    // A box: 12 sharp convex edges, all straight.
    assert_eq!(f.edges.iter().filter(|e| e.corner == Corner::Convex).count(), 12);
}

/// Latency on the example plate and a larger one (run with `--ignored --nocapture`, release).
#[test]
#[ignore = "timing report"]
fn recognition_latency() {
    for (label, cols, rows) in [("plate 6x5", COLS, ROWS), ("plate 16x12", 16, 12)] {
        let mut s = Session::default();
        let (l, w) = (cols as f64 * (CELL + RIB) + RIB, rows as f64 * (CELL + RIB) + RIB);
        run(&mut s, "solid.box", json!({"length": l, "width": w, "height": H, "body_name": "Plate"}));
        run(
            &mut s,
            "solid.box",
            json!({"length": CELL, "width": CELL, "height": H, "corner": [RIB, RIB, FLOOR], "operation": "cut", "targets": ["Plate"], "name": "Pocket"}),
        );
        run(
            &mut s,
            "solid.pattern.rectangular",
            json!({"features": ["Pocket"], "dir1": [1, 0, 0], "count1": cols, "spacing1": CELL + RIB, "dir2": [0, 1, 0], "count2": rows, "spacing2": CELL + RIB}),
        );
        let st = s.world_state();
        let b = st.body("Plate").expect("plate");
        let m = b.mesh();
        let t0 = std::time::Instant::now();
        let f = analyse_body(b);
        let t1 = t0.elapsed();
        let e = f.edges.iter().position(|e| e.mid.dist(Vec3::new(RIB, RIB, (FLOOR + H) / 2.0)) < 1e-6).expect("corner");
        let t2 = std::time::Instant::now();
        let ans = recognize(&f, &Request::new(Target::Edges, Rule::Infer, vec![e]));
        let t3 = t2.elapsed();
        eprintln!(
            "{label}: {} faces, {} edges, {} triangles; analysis {:.1} ms (once per model revision), suggestion {:.2} ms; first offer {:?}",
            f.faces.len(),
            f.edges.len(),
            m.triangles.len(),
            t1.as_secs_f64() * 1000.0,
            t3.as_secs_f64() * 1000.0,
            ans.alternatives.first().map(|a| (a.kind, a.count()))
        );
    }
}

/// How the kernel's Fillet copes with what recognition hands it: the rib corners build, the
/// rib-to-boss junctions (one wall cylindrical) are refused, so the UI must let that group be
/// left out without losing the rest.
#[test]
#[ignore = "timing report"]
fn fillet_of_recognized_groups() {
    let mut base = Session::default();
    plate(&mut base);
    let f = facts(&base, "Plate");
    let (corners, _) = upright_at(&f, &expected_corners(), (FLOOR + H) / 2.0, &|p| p);
    let (junctions, _) = upright_at(&f, &expected_junctions(), (FLOOR + H) / 2.0, &|p| p);
    let corners: Vec<usize> = corners.into_iter().collect();
    let junctions: Vec<usize> = junctions.into_iter().collect();
    for (label, set, r) in [("120 corners", corners.clone(), 2.0), ("16 corners + 1 junction", [&corners[..16], &junctions[..1]].concat(), 2.0)] {
        let mut s = Session::default();
        plate(&mut s);
        let pts: Vec<[f64; 3]> = set
            .iter()
            .map(|&i| {
                let m = f.edges[i].mid;
                [m.x, m.y, m.z]
            })
            .collect();
        let t = std::time::Instant::now();
        let r = s.execute("solid.fillet", &json!({"edges": pts, "radius": r}));
        eprintln!("{label}: {:.1} s {:?}", t.elapsed().as_secs_f64(), r.as_ref().map(|_| "ok").map_err(|e| e.to_string()));
    }
}
