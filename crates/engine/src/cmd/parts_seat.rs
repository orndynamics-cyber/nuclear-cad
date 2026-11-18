//! Where a fastener seats: the hole's axis, which end it goes in by, and what it bears on there
//! (the face around the hole, a counterbore's shoulder, a countersink's cone, or a plain face
//! picked without a hole), found from the geometry under the pick. Then where the part's frame
//! goes so that its own bearing surface meets that seat, and what can and can't be said about
//! the fit.
//!
//! Nothing here changes the design: the analysis reads the model and `parts.fit` reports it.
//! An aligned axis is only placement. Fit messages say separately what the dimensions show
//! (the hole is smaller than the shank, the head is wider than the counterbore, the countersink
//! has another angle) and never claim more than they checked.

use solidcraft_doc::{Mat, ModelState, apply_point, apply_vector, mat_inverse};
use solidcraft_geom::{Mesh, Vec3};

use super::parts_catalog::{Head, Screw};

/// What the fastener bears on.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SeatKind {
    /// A planar face picked without a hole: the plane and its normal, at the picked point.
    Face,
    /// The flat face around a plain hole's entrance.
    Plain,
    /// A counterbore's shoulder: its diameter and depth below the top surface.
    Counterbore { diameter: f64, depth: f64 },
    /// A countersink: its diameter at the top surface, included angle (deg), depth.
    Countersink { diameter: f64, angle: f64, depth: f64 },
}

impl SeatKind {
    pub(super) fn id(&self) -> &'static str {
        match self {
            SeatKind::Face => "face",
            SeatKind::Plain => "plain",
            SeatKind::Counterbore { .. } => "counterbore",
            SeatKind::Countersink { .. } => "countersink",
        }
    }
}

/// A seat, in world coordinates.
#[derive(Clone, Debug)]
pub(super) struct Seat {
    pub kind: SeatKind,
    /// On the axis, at the plane the seat starts from: the hole wall's end (the bottom of a
    /// countersink, a counterbore's shoulder), or the picked point on a plain face.
    pub point: Vec3,
    /// Out of the material, away from where the shank goes.
    pub normal: Vec3,
    /// The hole's diameter at its wall, when there is a hole.
    pub hole: Option<f64>,
    /// The hole's other end, when it is open too (a through hole).
    pub other: Option<Vec3>,
    /// Both ends are open and the pick did not say which one: the user should choose.
    pub ambiguous: bool,
}

/// Which end of a hole to go in by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Entrance {
    /// The open end nearest the pick.
    Auto,
    /// The other open end than `Auto`'s.
    Other,
    /// The open end nearest this point.
    Near(Vec3),
}

/// A message about the fit: `ok`, `info`, `warning` or `error`, by its message id (the UI's
/// catalogs translate it) with its values, and in English.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Note {
    pub level: &'static str,
    pub key: &'static str,
    pub args: Vec<(&'static str, String)>,
    pub text: String,
}

/// The English text of each fit message, with its `{value}` slots.
pub(super) const TEMPLATES: &[(&str, &str)] = &[
    ("parts.fit.ambiguous", "Both ends of this hole are open: choose the entrance"),
    ("parts.fit.angle", "The countersink is {countersink}° but this head is {head}°: the head would touch only at one edge"),
    ("parts.fit.below", "The head sits {depth} mm below the surface"),
    ("parts.fit.cb_narrow", "The head (Ø{head} mm) is wider than the counterbore (Ø{counterbore} mm)"),
    ("parts.fit.cb_ok", "The head (Ø{head} mm) clears the counterbore (Ø{counterbore} mm)"),
    ("parts.fit.cb_proud", "The head stands {proud} mm above the surface"),
    ("parts.fit.csk_small", "The countersink (Ø{countersink} mm) is smaller than the head (Ø{head} mm): the head stands {proud} mm proud"),
    ("parts.fit.face_csk", "A countersunk head needs a countersink: on a flat face it stands proud"),
    ("parts.fit.flat_in_csk", "A countersink is for a countersunk head: this head's flat underside touches only the countersink's edge"),
    ("parts.fit.flipped", "Flipped: the shank points out of the hole"),
    ("parts.fit.flush", "The head sits flush in the countersink"),
    ("parts.fit.hole_small", "The hole (Ø{hole} mm) is smaller than the screw (Ø{d} mm): it fits only if the hole is tapped for it"),
    ("parts.fit.hole_wide", "The hole (Ø{hole} mm) is wider than the head (Ø{head} mm): the head can't bear on it"),
    ("parts.fit.no_countersink", "This hole has no countersink: the countersunk head rests on its edge and stands proud"),
    ("parts.fit.no_hole", "No hole here: the position is where you picked, and nothing checks the fit"),
    ("parts.fit.no_washer", "No ISO 7089 washer for {size}: none added"),
    ("parts.fit.shank_ok", "Shank Ø{d} mm in a Ø{hole} mm hole"),
    ("parts.fit.washer", "A {thickness} mm washer under the head"),
    ("parts.fit.washer_flat_only", "Only a flat bearing head takes a washer"),
];

pub(super) fn note(level: &'static str, key: &'static str, args: &[(&'static str, String)]) -> Note {
    let mut text = TEMPLATES.iter().find(|(k, _)| *k == key).map_or(key, |(_, t)| *t).to_string();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    Note { level, key, args: args.to_vec(), text }
}

/// A length as the notes show it.
fn mm(v: f64) -> String {
    format!("{v:.2}")
}

/// A body of the shown model: its mesh in the world and the move from its kernel body's frame.
struct Shown<'a> {
    body: &'a solidcraft_doc::ModelBody,
    mesh: std::sync::Arc<Mesh>,
    to_world: Mat,
}

fn bodies<'a>(st: &'a ModelState, skip: &dyn Fn(&solidcraft_doc::ModelBody) -> bool) -> Vec<Shown<'a>> {
    st.bodies
        .iter()
        .filter(|b| !skip(b))
        .map(|b| {
            let (_, m) = b.mesh_in_place();
            Shown { body: b, mesh: b.mesh(), to_world: m }
        })
        .collect()
}

/// The first hit along a ray on any shown body.
fn ray(shown: &[Shown<'_>], o: Vec3, dir: Vec3) -> Option<f64> {
    shown.iter().filter_map(|b| b.mesh.raycast(o, dir).map(|(t, _)| t)).fold(None, |best: Option<f64>, t| Some(best.map_or(t, |b| b.min(t))))
}

/// The internal cylinder (hole wall) at or just inside a pick: axis point, unit axis, radius,
/// and its two ends (world).
fn hole_at(shown: &[Shown<'_>], at: Vec3) -> Option<(Vec3, Vec3, f64, Vec3, Vec3)> {
    hole_on_wall(shown, at).or_else(|| hole_near(shown, at))
}

/// A hole whose rim or countersink was picked rather than its wall: the nearest internal
/// cylinder whose axis passes within about twice its radius of the pick, near one of its ends
/// (a countersink's top rim, an edge of a chamfered entrance). Further away, a pick is a face.
fn hole_near(shown: &[Shown<'_>], at: Vec3) -> Option<(Vec3, Vec3, f64, Vec3, Vec3)> {
    let mut best: Option<(f64, (Vec3, Vec3, f64, Vec3, Vec3))> = None;
    // The wall is below the rim: look for it under the face that was picked.
    let into = face_seat(shown, at).map(|f| f.normal * -1.0).unwrap_or(Vec3::Z * -1.0);
    let probes = [0.0, 1.0, 2.0, 3.0, 5.0, 8.0];
    for b in shown {
        let inv = mat_inverse(&b.to_world)?;
        let local = apply_point(&inv, at);
        let Some(c) = probes
            .iter()
            .find_map(|k| solidcraft_doc::kernel::cylinder_face_at(&b.body.body, apply_point(&inv, at + into * *k)).filter(|c| c.internal))
        else {
            continue;
        };
        if !c.internal || !(c.radius.is_finite() && c.radius > 0.0) {
            continue;
        }
        let axis: Vec3 = c.axis.into();
        let v = local - c.axis_point;
        let along = v.dot(axis);
        let radial = (v - axis * along).len();
        let past_end = (c.start - along).max(along - c.end).max(0.0);
        let (lo, hi) = (c.start.min(c.end), c.start.max(c.end));
        let near_end = (along - lo).abs().min((along - hi).abs());
        if radial > 2.2 * c.radius + 0.5 || past_end > 1e-3 + 0.0 && near_end > c.radius || near_end > 1.5 * c.radius + 0.5 {
            continue;
        }
        let Some(world_axis) = apply_vector(&b.to_world, axis).normalized() else { continue };
        let a = apply_point(&b.to_world, c.axis_point + axis * c.start);
        let e = apply_point(&b.to_world, c.axis_point + axis * c.end);
        let found = (apply_point(&b.to_world, c.axis_point), world_axis, c.radius, a, e);
        if best.as_ref().is_none_or(|(d, _)| radial < *d) {
            best = Some((radial, found));
        }
    }
    best.map(|(_, f)| f)
}

/// A hole whose wall is at (or just beside) the pick.
fn hole_on_wall(shown: &[Shown<'_>], at: Vec3) -> Option<(Vec3, Vec3, f64, Vec3, Vec3)> {
    let dirs = [Vec3::Z * -1.0, Vec3::Z, Vec3::X, Vec3::X * -1.0, Vec3::Y, Vec3::Y * -1.0];
    for step in [0.0, 0.2, 0.5, 1.0, 2.0] {
        for b in shown {
            let inv = mat_inverse(&b.to_world)?;
            for d in dirs {
                let q = at + d * step;
                let local = apply_point(&inv, q);
                let Some(c) = solidcraft_doc::kernel::cylinder_face_at(&b.body.body, local) else { continue };
                let axis: Vec3 = c.axis.into();
                let v = local - c.axis_point;
                let along = v.dot(axis);
                // A pick lies on the drawn facets, inside the true wall by up to their sag.
                let on_wall = (0.03 * c.radius).max(1e-3);
                if ((v - axis * along).len() - c.radius).abs() > on_wall || along < c.start - 1e-6 || along > c.end + 1e-6 {
                    continue;
                }
                let world_axis = apply_vector(&b.to_world, axis).normalized()?;
                let a = apply_point(&b.to_world, c.axis_point + axis * c.start);
                let e = apply_point(&b.to_world, c.axis_point + axis * c.end);
                // A boss or shaft is not a hole: the material must be outside the wall.
                if !c.internal {
                    continue;
                }
                return Some((apply_point(&b.to_world, c.axis_point), world_axis, c.radius, a, e));
            }
        }
    }
    None
}

/// Two unit vectors across `n`.
fn across(n: Vec3) -> (Vec3, Vec3) {
    let seed = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let u = n.cross(seed).normalized().unwrap_or(Vec3::X);
    (u, n.cross(u).normalized().unwrap_or(Vec3::Y))
}

/// Whether the hole is closed just beyond its end `e` (outward `n`): a blind hole's bottom or a
/// counterbore's shoulder, met by a ray from inside the wall at 0.85 of its radius.
fn closed(shown: &[Shown<'_>], e: Vec3, n: Vec3, r: f64) -> bool {
    let (u, _) = across(n);
    let from = e - n * (0.25 * r) + u * (0.85 * r);
    ray(shown, from, n).is_some_and(|t| t < 0.25 * r + (0.05 * r).max(1e-3))
}

/// The height of the material's first surface above `e` along `n`, at distance `rho` from the
/// axis, the middle of four directions around it (`None`: nothing there).
fn height(shown: &[Shown<'_>], e: Vec3, n: Vec3, rho: f64, reach: f64) -> Option<f64> {
    let (u, v) = across(n);
    // Four directions around the axis; a countersink or counterbore is the same in each, so the
    // middle value is taken: a neighbouring hole or boss in one direction does not count.
    let mut hs: Vec<f64> =
        [u, v, u * -1.0, v * -1.0].iter().filter_map(|d| ray(shown, e + n * reach + *d * rho, n * -1.0).map(|t| reach - t)).collect();
    hs.sort_by(f64::total_cmp);
    hs.get(hs.len() / 2).copied()
}

/// What surrounds an open end: a plain face, a counterbore (the hole's wall ends at its
/// shoulder) or a countersink, from the material's height around it.
fn surround(shown: &[Shown<'_>], e: Vec3, n: Vec3, r: f64, reach: f64) -> SeatKind {
    let tol = (0.01 * r).max(2e-3);
    let span = (2.5 * r).max(6.0);
    let samples: Vec<(f64, Option<f64>)> =
        (1..=60).map(|i| r + span * f64::from(i) / 60.0).map(|rho| (rho, height(shown, e, n, rho, reach))).collect();
    // The top surface: the height the outer samples settle at.
    let Some(top) = samples.iter().rev().take(10).filter_map(|(_, h)| *h).fold(None, |a: Option<f64>, h| Some(a.map_or(h, |a| a.max(h)))) else {
        return SeatKind::Plain;
    };
    if top.abs() <= tol {
        return SeatKind::Plain;
    }
    // Where the surface first reaches the top.
    let Some(&(edge, _)) = samples.iter().find(|(_, h)| h.is_some_and(|h| h >= top - tol)) else { return SeatKind::Plain };
    let mid = (r + edge) / 2.0;
    let at_mid = height(shown, e, n, mid, reach).unwrap_or(top);
    if at_mid < 0.2 * top {
        SeatKind::Counterbore { diameter: 2.0 * edge, depth: top }
    } else {
        // The slope between the hole's edge and the top gives the angle.
        let angle = 2.0 * ((edge - r) / top).atan().to_degrees();
        SeatKind::Countersink { diameter: 2.0 * edge, angle, depth: top }
    }
}

/// The seat under a pick at `at` (world). A hole wall or rim gives its axis and entrance; a
/// planar face without a hole gives the plane at the pick.
/// `skip`: bodies the seat is not looked for on, nor measured against (fasteners already
/// placed: a screw in a hole must not make it look closed, a washer must not look like a boss).
/// `circle`: the round edge that was picked (centre, unit normal, radius, world), when the pick
/// was one: the part goes on its axis whatever the faces around it are.
pub(super) fn find(
    st: &ModelState,
    at: Vec3,
    circle: Option<Circle>,
    entrance: Entrance,
    skip: &dyn Fn(&solidcraft_doc::ModelBody) -> bool,
) -> Result<Seat, String> {
    let shown = bodies(st, skip);
    let reach = shown.iter().map(|b| b.mesh.bounds()).fold(solidcraft_geom::Aabb3::EMPTY, |a, b| a.union(&b)).diagonal().max(1.0) * 2.0;
    // A round edge picked: the hole whose wall it bounds, found from a point on the edge itself;
    // a hole on another axis (a cross hole met by the pick) is not it.
    let hole = match circle {
        Some(c) => {
            let (u, v) = across(c.axis);
            [u, v, u * -1.0, v * -1.0]
                .iter()
                .find_map(|d| hole_at(&shown, c.center + *d * c.radius).filter(|h| on_axis(h, &c)))
                .or_else(|| hole_at(&shown, at).filter(|h| on_axis(h, &c)))
        }
        None => hole_at(&shown, at),
    };
    let Some((_, axis, r, a, b)) = hole else {
        // No hole wall the kernel knows as a cylinder (a mesh, a faceted import, a wall made of
        // many faces): the round edge picked, else a round outline of the facets at the pick.
        if let Some(c) = circle.filter(|c| c.radius.is_finite() && c.radius > 1e-6).or_else(|| rim_at(&shown, at)) {
            return circle_seat(&shown, &c, at, entrance, reach);
        }
        return face_seat(&shown, at);
    };
    // Each end's outward direction points away from the other end.
    let ends = [(a, axis * -1.0, b), (b, axis, a)];
    let open: Vec<_> = ends.iter().filter(|(e, n, _)| !closed(&shown, *e, *n, r)).copied().collect();
    if open.is_empty() {
        // A counterbore picked by its own wall has its shoulder at one end and is open at the
        // other; a wall closed at both ends is a pocket nothing can be put into.
        return Err("this hole is closed at both ends".into());
    }
    let nearest = |p: Vec3| {
        let mut sorted = open.clone();
        sorted.sort_by(|x, y| x.0.dist(p).total_cmp(&y.0.dist(p)));
        sorted
    };
    let order = match entrance {
        Entrance::Auto => nearest(at),
        Entrance::Near(p) => nearest(p),
        Entrance::Other => {
            let mut s = nearest(at);
            s.reverse();
            s
        }
    };
    let (e, n, other_end) = order[0];
    let len = a.dist(b);
    // A pick well away from both ends of a through hole does not say which way the part goes.
    // A pick past an end (on the rim around it, a countersink) says that end.
    let (ta, tb) = ((at - a).dot(axis), (at - b).dot(axis));
    let between = ta.min(tb) <= 1e-6 && ta.max(tb) >= -1e-6;
    let ambiguous = open.len() == 2 && entrance == Entrance::Auto && between && ta.abs().min(tb.abs()) > 0.25 * len;
    let other = (open.len() == 2).then_some(other_end);
    // The counterbore's own wall, picked: open at the top, its shoulder at the other end. The
    // part bears on the shoulder, facing the open end.
    if open.len() == 1 && closed(&shown, other_end, n * -1.0, r) && ray(&shown, other_end + n * (0.25 * r), n * -1.0).is_none_or(|t| t > 0.5 * r) {
        let depth = e.dist(other_end);
        return Ok(Seat {
            kind: SeatKind::Counterbore { diameter: 2.0 * r, depth },
            point: other_end,
            normal: n,
            hole: inner_hole(&shown, other_end, n, r),
            other: None,
            ambiguous: false,
        });
    }
    let kind = surround(&shown, e, n, r, reach);
    Ok(Seat { kind, point: e, normal: n, hole: Some(2.0 * r), other, ambiguous })
}

/// A circle in the world: a round edge, or a hole's rim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Circle {
    pub center: Vec3,
    /// Unit normal of its plane (either way).
    pub axis: Vec3,
    pub radius: f64,
}

/// Whether a hole found by its wall is the one `c` bounds: the same axis and radius.
fn on_axis(h: &(Vec3, Vec3, f64, Vec3, Vec3), c: &Circle) -> bool {
    let (p, axis, r, ..) = *h;
    let off = (c.center - p) - axis * (c.center - p).dot(axis);
    axis.dot(c.axis).abs() > 0.99 && off.len() <= (0.1 * c.radius).max(1e-3) && (r - c.radius).abs() <= (0.15 * c.radius).max(1e-3)
}

/// The seat of a hole known by its rim circle alone (no cylindrical wall to read): the part goes
/// on the circle's axis, in by the side the material is not on, with the hole's diameter.
fn circle_seat(shown: &[Shown<'_>], c: &Circle, at: Vec3, entrance: Entrance, reach: f64) -> Result<Seat, String> {
    let r = c.radius;
    let axis = c.axis.normalized().ok_or("the picked circle has no plane")?;
    // The material is on the side whose surface around the rim is level with it: seen from that
    // side's outside, the surface just past the rim stands at the circle's plane.
    let level = |n: Vec3| height(shown, c.center, n, 1.25 * r + 0.05, reach).map(f64::abs);
    let n = match (level(axis), level(axis * -1.0)) {
        (Some(up), Some(down)) if down < up => axis * -1.0,
        (None, Some(_)) => axis * -1.0,
        _ => axis,
    };
    // How deep the hole goes: through the material beside it (a through hole's other end), or
    // to a bottom met inside it (a blind hole).
    let (u, _) = across(n);
    let eps = (0.02 * r).max(1e-3);
    let wall = ray(shown, c.center + u * (1.25 * r + 0.05) - n * eps, n * -1.0).map(|t| t + eps);
    let bottom = ray(shown, c.center + u * (0.5 * r) - n * eps, n * -1.0).map(|t| t + eps);
    let through = match (wall, bottom) {
        (Some(w), Some(b)) => b > w - eps * 2.0,
        (Some(_), None) => true,
        _ => false,
    };
    let other = match wall {
        Some(w) if through && w > eps => Some(c.center - n * w),
        _ => None,
    };
    let (e, n, other) = match (entrance, other) {
        (Entrance::Other, Some(o)) => (o, n * -1.0, Some(c.center)),
        (Entrance::Near(p), Some(o)) if p.dist(o) < p.dist(c.center) => (o, n * -1.0, Some(c.center)),
        _ => (c.center, n, other),
    };
    let _ = at;
    let kind = surround(shown, e, n, r, reach);
    Ok(Seat { kind, point: e, normal: n, hole: Some(2.0 * r), other, ambiguous: false })
}

/// A round outline of the shown facets at a pick: the rim of a hole in a body whose wall the
/// kernel does not know as a cylinder (a mesh, an import faceted into many faces). The drawn
/// edges are read first, then the facets' sharp creases. The pick must be on the rim, or on the
/// wall just below it, or on the face within a third of the radius of it.
fn rim_at(shown: &[Shown<'_>], at: Vec3) -> Option<Circle> {
    let score = |pts: &[Vec3]| -> Option<(f64, Circle)> {
        let c = fit_circle(pts)?;
        let v = at - c.center;
        let along = v.dot(c.axis);
        let radial = (v - c.axis * along).len();
        let near = (0.35 * c.radius).max(0.3);
        // On the rim or the face round it, or on the wall below it.
        if along.abs() <= near && (radial - c.radius).abs() <= near {
            Some(((radial - c.radius).abs() + along.abs(), c))
        } else if (radial - c.radius).abs() <= (0.08 * c.radius).max(0.05) && along.abs() <= 3.0 * c.radius {
            Some(((radial - c.radius).abs() + 0.25 * along.abs(), c))
        } else {
            None
        }
    };
    let best = |found: Vec<(f64, Circle)>| found.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, c)| c);
    best(shown.iter().flat_map(|b| b.mesh.edges.iter().filter_map(|e| score(e)).collect::<Vec<_>>()).collect())
        .or_else(|| best(shown.iter().flat_map(|b| crease_loops(&b.mesh, at).iter().filter_map(|l| score(l)).collect::<Vec<_>>()).collect()))
}

/// The circle through a closed loop of points, when they all lie on one (to 2% of its radius):
/// at least 8 points, closed, in one plane.
fn fit_circle(pts: &[Vec3]) -> Option<Circle> {
    let mut pts: Vec<Vec3> = pts.to_vec();
    if pts.len() >= 2 && pts.first()?.dist(*pts.last()?) <= 1e-9 {
        pts.pop();
    }
    let n = pts.len();
    if n < 8 {
        return None;
    }
    let (a, b, c) = (*pts.first()?, *pts.get(n / 3)?, *pts.get(2 * n / 3)?);
    let (u, v) = (b - a, c - a);
    let w = u.cross(v);
    if !(w.len2() > u.len2() * v.len2() * 1e-12) {
        return None;
    }
    let center = a + (v * u.len2() - u * v.len2()).cross(w) * (1.0 / (2.0 * w.len2()));
    let axis = w.normalized()?;
    let radius = center.dist(a);
    if !(radius.is_finite() && radius > 1e-4) {
        return None;
    }
    let tol = 0.02 * radius;
    let on = pts.iter().all(|p| (p.dist(center) - radius).abs() <= tol && (*p - center).dot(axis).abs() <= tol);
    // A closed loop: the points go all the way round (no gap wider than a third of a turn).
    let longest = pts.iter().zip(pts.iter().cycle().skip(1)).map(|(p, q)| p.dist(*q)).fold(0.0, f64::max);
    (on && longest < radius).then_some(Circle { center, axis, radius })
}

/// Closed chains of the mesh's sharp creases (more than 30° between the facets on each side)
/// near `at`, each as its points in order. Points within a millionth of the mesh's size are one.
fn crease_loops(mesh: &Mesh, at: Vec3) -> Vec<Vec<Vec3>> {
    use std::collections::HashMap;
    let size = mesh.bounds().diagonal().max(1e-6);
    let q = size * 1e-6;
    let key = |p: Vec3| ((p.x / q).round() as i64, (p.y / q).round() as i64, (p.z / q).round() as i64);
    let mut ids: HashMap<(i64, i64, i64), u32> = HashMap::new();
    let mut pos: Vec<Vec3> = Vec::new();
    let mut id = |p: Vec3| -> u32 {
        let next = u32::try_from(pos.len()).unwrap_or(u32::MAX);
        *ids.entry(key(p)).or_insert_with(|| {
            pos.push(p);
            next
        })
    };
    // Each edge's facet normals; only triangles near the pick count.
    let reach = size * 0.25;
    let mut edges: HashMap<(u32, u32), Vec<Vec3>> = HashMap::new();
    for t in &mesh.triangles {
        let Some([a, b, c]) = mesh.tri(t) else { continue };
        if a.dist(at).min(b.dist(at)).min(c.dist(at)) > reach {
            continue;
        }
        let Some(n) = (b - a).cross(c - a).normalized() else { continue };
        let (ia, ib, ic) = (id(a), id(b), id(c));
        for (x, y) in [(ia, ib), (ib, ic), (ic, ia)] {
            edges.entry((x.min(y), x.max(y))).or_default().push(n);
        }
    }
    let crease = 30f64.to_radians().cos();
    let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
    for ((x, y), ns) in &edges {
        let sharp = match ns.as_slice() {
            [n1, n2] => n1.dot(*n2) < crease,
            _ => false,
        };
        if sharp {
            next.entry(*x).or_default().push(*y);
            next.entry(*y).or_default().push(*x);
        }
    }
    // Walk each chain of points with two creases; keep those that close.
    let mut seen = std::collections::HashSet::new();
    let mut loops = Vec::new();
    for (&start, around) in &next {
        if seen.contains(&start) || around.len() != 2 {
            continue;
        }
        let mut chain = vec![start];
        seen.insert(start);
        let (mut prev, mut cur) = (start, around.first().copied().unwrap_or(start));
        let mut closed = false;
        for _ in 0..100_000 {
            if cur == start {
                closed = true;
                break;
            }
            let Some(nb) = next.get(&cur).filter(|n| n.len() == 2) else { break };
            if !seen.insert(cur) {
                break;
            }
            chain.push(cur);
            let step = if nb.first() == Some(&prev) { nb.get(1) } else { nb.first() };
            let Some(&step) = step else { break };
            prev = cur;
            cur = step;
        }
        if closed && chain.len() >= 8 {
            loops.push(chain.iter().filter_map(|i| pos.get(*i as usize).copied()).collect());
        }
    }
    loops
}

/// The diameter of the smaller hole below a counterbore's shoulder: where the shoulder ends
/// going in from the counterbore's wall.
fn inner_hole(shown: &[Shown<'_>], shoulder: Vec3, n: Vec3, r: f64) -> Option<f64> {
    (1..60)
        .map(|i| r * (1.0 - f64::from(i) / 60.0))
        .find(|rho| height(shown, shoulder, n, *rho, r).is_none_or(|h| h < -0.05 * r))
        .map(|rho| 2.0 * rho)
}

/// A planar face picked away from any hole: its plane at the pick, its outward normal.
fn face_seat(shown: &[Shown<'_>], at: Vec3) -> Result<Seat, String> {
    let mut best: Option<(f64, Vec3)> = None;
    for b in shown {
        for (t, n) in b.mesh.triangles.iter().zip(&b.mesh.normals) {
            let Some([p, q, r]) = b.mesh.tri(t) else { continue };
            let d = point_triangle(at, p, q, r);
            if best.is_none_or(|(bd, _)| d < bd) {
                let face_n = (q - p).cross(r - p).normalized().unwrap_or(*n);
                best = Some((d, face_n));
            }
        }
    }
    match best {
        Some((d, n)) if d < 1e-3 => Ok(Seat { kind: SeatKind::Face, point: at, normal: n, hole: None, other: None, ambiguous: false }),
        _ => Err("pick a hole's rim or wall, or a planar face, to seat the part on".into()),
    }
}

/// Where the part's frame goes on a seat: its origin (world), its +z (world), and the notes on
/// the fit. `flip` turns the part over on its seat, `offset` moves it along the seat's normal
/// (a set screw's offset is its depth below the entrance), `washer` is the thickness of a
/// washer under a flat bearing head.
pub(super) fn place(screw: Option<&Screw>, set_screw: bool, seat: &Seat, flip: bool, offset: f64, washer: f64) -> (Vec3, Vec3, Vec<Note>) {
    let mut notes = Vec::new();
    let n = seat.normal;
    let z = if flip { n * -1.0 } else { n };
    if seat.ambiguous {
        notes.push(note("warning", "parts.fit.ambiguous", &[]));
    }
    if flip {
        notes.push(note("info", "parts.fit.flipped", &[]));
    }
    let Some(sc) = screw else {
        return (seat.point + n * offset, z, notes);
    };
    let d = sc.d;
    // Shank and hole.
    match seat.hole {
        Some(h) if h + 1e-6 < d => notes.push(note("warning", "parts.fit.hole_small", &[("hole", mm(h)), ("d", mm(d))])),
        Some(h) if h > sc.head.diameter() - 1e-6 && !set_screw => {
            notes.push(note("error", "parts.fit.hole_wide", &[("hole", mm(h)), ("head", mm(sc.head.diameter()))]))
        }
        Some(h) => notes.push(note("ok", "parts.fit.shank_ok", &[("d", mm(d)), ("hole", mm(h))])),
        None => notes.push(note("info", "parts.fit.no_hole", &[])),
    }
    if set_screw {
        // A set screw has no bearing surface: its top goes `offset` below the entrance.
        let at = match &seat.kind {
            SeatKind::Counterbore { .. } | SeatKind::Plain | SeatKind::Face => seat.point,
            SeatKind::Countersink { depth, .. } => seat.point + n * *depth,
        };
        return (at - n * offset, z, notes);
    }
    let lift = offset + washer;
    if washer > 0.0 {
        notes.push(note("info", "parts.fit.washer", &[("thickness", mm(washer))]));
    }
    let origin = match (&seat.kind, sc.head) {
        // A countersunk head in a countersink: their cones meet. The head's top sits where the
        // countersink is as wide as the head.
        (SeatKind::Countersink { diameter, angle, depth }, Head::Countersunk { dk, angle: head_angle, .. }) => {
            if (angle - head_angle).abs() > 2.0 {
                notes.push(note("error", "parts.fit.angle", &[("countersink", format!("{angle:.0}")), ("head", format!("{head_angle:.0}"))]));
            }
            let r = seat.hole.unwrap_or(d) / 2.0;
            let half = (angle.to_radians() / 2.0).tan().max(1e-6);
            let top = (dk / 2.0 - r) / half;
            if top > depth + (0.01 * dk).max(0.1) {
                notes.push(note("warning", "parts.fit.csk_small", &[("countersink", mm(*diameter)), ("head", mm(dk)), ("proud", mm(top - depth))]));
            } else if top < depth - (0.01 * dk).max(0.1) {
                notes.push(note("info", "parts.fit.below", &[("depth", mm(depth - top))]));
            } else {
                notes.push(note("ok", "parts.fit.flush", &[]));
            }
            seat.point + n * (top + offset)
        }
        // A countersunk head on a plain hole rests on the hole's edge.
        (SeatKind::Plain | SeatKind::Counterbore { .. }, Head::Countersunk { dk, angle, .. }) => {
            notes.push(note("warning", "parts.fit.no_countersink", &[]));
            let r = seat.hole.unwrap_or(d) / 2.0;
            let half = (angle.to_radians() / 2.0).tan().max(1e-6);
            let base = match seat.kind {
                SeatKind::Counterbore { .. } => seat.point,
                _ => seat.point,
            };
            base + n * ((dk / 2.0 - r) / half + offset)
        }
        (SeatKind::Face, Head::Countersunk { k, .. }) => {
            notes.push(note("warning", "parts.fit.face_csk", &[]));
            seat.point + n * (k + offset)
        }
        // A flat underside in a countersink: it bears where the cone is as wide as the head, or
        // on the surface around a smaller countersink.
        (SeatKind::Countersink { diameter, angle, depth }, head) => {
            notes.push(note("warning", "parts.fit.flat_in_csk", &[]));
            let r = seat.hole.unwrap_or(d) / 2.0;
            let half = (angle.to_radians() / 2.0).tan().max(1e-6);
            let rim = head.diameter() / 2.0;
            let up = if rim * 2.0 >= *diameter { *depth } else { (rim - r) / half };
            seat.point + n * (up + lift)
        }
        (SeatKind::Counterbore { diameter, depth }, head) => {
            let (dk, k) = (head.diameter(), head.height());
            if dk > diameter + 1e-6 {
                notes.push(note("error", "parts.fit.cb_narrow", &[("head", mm(dk)), ("counterbore", mm(*diameter))]));
            } else {
                notes.push(note("ok", "parts.fit.cb_ok", &[("head", mm(dk)), ("counterbore", mm(*diameter))]));
            }
            if k + lift > depth + 1e-3 {
                notes.push(note("info", "parts.fit.cb_proud", &[("proud", mm(k + lift - depth))]));
            }
            seat.point + n * lift
        }
        (SeatKind::Plain | SeatKind::Face, _) => seat.point + n * lift,
    };
    (origin, z, notes)
}

/// The distance from `p` to the triangle `a b c`.
fn point_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f64 {
    let n = (b - a).cross(c - a);
    let area2 = n.len2();
    if area2 <= 1e-30 {
        return p.dist(a).min(p.dist(b)).min(p.dist(c));
    }
    // Inside the prism over the triangle: the distance to its plane.
    let inside = [(a, b), (b, c), (c, a)].iter().all(|(u, v)| (*v - *u).cross(p - *u).dot(n) >= 0.0);
    if inside {
        return (p - a).dot(n).abs() / area2.sqrt();
    }
    let seg = |u: Vec3, v: Vec3| {
        let d = v - u;
        let t = if d.len2() > 0.0 { ((p - u).dot(d) / d.len2()).clamp(0.0, 1.0) } else { 0.0 };
        p.dist(u + d * t)
    };
    seg(a, b).min(seg(b, c)).min(seg(c, a))
}
