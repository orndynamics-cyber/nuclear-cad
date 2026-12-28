//! Move/Copy: the move types (Free Move, Translate, Rotate, Point to Point, Point to Position),
//! their rows and inputs, the triad on the canvas and the solid.move they make. Nothing
//! moves until a value is typed or the triad is dragged. Switching the type keeps the move made
//! so far, and the next type moves the bodies on from where it left them: one solid.move holds
//! the whole chain.

use crate::selection::SelectionExt as _;
use crate::ui_kit::{choice_row, expr_row};
use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::{Mat, apply_point, apply_vector, is_identity, mat_inverse, mat_mul, rigid};
use solidcraft_engine::geom::Vec3;

use crate::SolveApp;
use crate::dialogs::{Dialog, Kind};
use crate::gizmo::{self, Change, Drag};
use crate::selection::{AXIS_PICKS, BODIES, EDGES, FACES, ORIGIN, SelInput, VERTICES};

pub const TYPES: [&str; 5] = ["Free Move", "Translate", "Rotate", "Point to Point", "Point to Position"];
pub const FREE: usize = 0;
pub const TRANSLATE: usize = 1;
pub const ROTATE: usize = 2;
pub const POINT_TO_POINT: usize = 3;
pub const POINT_TO_POSITION: usize = 4;
const POINTS: u16 = VERTICES | FACES | EDGES | ORIGIN;

/// A fresh Move dialog of a type (all values zero).
pub fn kind(mode: usize, doc: &solidcraft_engine::doc::Document) -> Kind {
    let z = || crate::length_input::default(doc, "0");
    let a = || "0 deg".to_string();
    Kind::Move { mode, x: z(), y: z(), z: z(), rx: a(), ry: a(), rz: a(), angle: a() }
}

/// The selection inputs of a move type (the bodies first).
pub fn inputs(mode: usize) -> Vec<SelInput> {
    let mut v = vec![SelInput::new("Bodies", BODIES, true)];
    match mode {
        FREE => v.push(SelInput::new("Pivot", POINTS, false)),
        ROTATE => v.push(SelInput::new("Axis", AXIS_PICKS, false)),
        POINT_TO_POINT => {
            v.push(SelInput::new("From", POINTS, false));
            v.push(SelInput::new("To", POINTS, false));
        }
        POINT_TO_POSITION => v.push(SelInput::new("Point", POINTS, false)),
        _ => {}
    }
    v
}

/// The Move Type row (above the inputs); switching keeps the bodies and the move made so far
/// (`chain`), and starts the new type's values at zero.
pub fn type_row(app: &SolveApp, d: &mut Dialog, ui: &mut egui::Ui) {
    let Kind::Move { mode, .. } = d.kind else { return };
    let mut m = mode;
    choice_row(ui, "Move Type", "move_type", &mut m, &TYPES);
    if m != mode {
        switch_type(app, d, m);
    }
}

/// Change the Move Type to `m`, keeping the move made so far.
fn switch_type(app: &SolveApp, d: &mut Dialog, m: usize) {
    // A type whose picks are missing or whose values don't evaluate adds nothing.
    if let Ok(Step::Made(p)) = step(app, d)
        && let Ok(made) = transform(app, &p)
    {
        let total = chain(d).map_or(made, |c| mat_mul(&made, &c));
        d.extra.insert("chain".into(), json!(total));
    }
    let bodies = d.inputs.first().map(|i| i.items.clone()).unwrap_or_default();
    d.kind = kind(m, &app.session.doc);
    d.inputs = inputs(m);
    if let Some(i) = d.inputs.first_mut() {
        i.items = bodies;
    }
    d.extra.remove("pivot");
    d.active = if bodies_empty(d) { 0 } else { 1.min(d.inputs.len() - 1) };
}

fn bodies_empty(d: &Dialog) -> bool {
    d.inputs.first().is_none_or(|i| i.items.is_empty())
}

/// The move made under earlier types, which the current type moves the bodies on from.
fn chain(d: &Dialog) -> Option<Mat> {
    let m: Mat = serde_json::from_value(d.extra.get("chain")?.clone()).ok()?;
    (!is_identity(&m)).then_some(m)
}

/// The moved bodies and where the move so far puts them (the earlier types' move, then the
/// current type's as far as it is made), while a Move dialog moves any: the picker finds them,
/// and their highlights and centres show, where the preview draws them, also mid-drag.
pub(crate) fn chained(app: &SolveApp) -> Option<(Vec<String>, Mat)> {
    let d = app.dialog.as_ref().filter(|d| matches!(d.kind, Kind::Move { .. }))?;
    let m = match (made(app, d), chain(d)) {
        (Some(s), Some(c)) => mat_mul(&s, &c),
        (Some(s), None) => s,
        (None, c) => c?,
    };
    (!is_identity(&m)).then(|| (items(d, 0).body_names(), m))
}

/// Whether the triad is being dragged in a Move dialog (`drag` keeps the values it began from).
pub(crate) fn dragging(app: &SolveApp) -> bool {
    app.dialog.as_ref().is_some_and(|d| matches!(d.kind, Kind::Move { .. }) && d.extra.contains_key("drag0"))
}

/// The current type's own move, when its picks and values make one.
fn made(app: &SolveApp, d: &Dialog) -> Option<Mat> {
    match step(app, d) {
        Ok(Step::Made(p)) => transform(app, &p).ok(),
        _ => None,
    }
}

/// Where a point a pick keeps on moved body `body` (see [`from_shown`]) shows: moved on by the
/// current type's own move.
pub(crate) fn shown_point(app: &SolveApp, body: &str, p: Vec3) -> Vec3 {
    let Some(d) = app.dialog.as_ref().filter(|d| matches!(d.kind, Kind::Move { .. }) && items(d, 0).body_names().iter().any(|n| n == body)) else {
        return p;
    };
    made(app, d).map_or(p, |m| apply_point(&m, p))
}

/// A pick on a moved body is made where the move so far shows it; the current type measures
/// from where the earlier types leave the body, so the pick is taken back by the current type's
/// own move. Kept there, a pivot or From point picked mid-move doesn't move with the move it
/// sets.
pub(crate) fn from_shown(app: &SolveApp, sel: Sel) -> Sel {
    let Some(d) = app.dialog.as_ref().filter(|d| matches!(d.kind, Kind::Move { .. }) && on_moved(d, &sel)) else { return sel };
    let Some(back) = made(app, d).and_then(|m| mat_inverse(&m)) else { return sel };
    match sel {
        Sel::Edge { body, index, point } => Sel::Edge { body, index, point: apply_point(&back, point) },
        Sel::Face { body, index, point } => Sel::Face { body, index, point: apply_point(&back, point) },
        Sel::Vertex { body, point } => Sel::Vertex { body, point: apply_point(&back, point) },
        other => other,
    }
}

/// Whether a pick is on one of the bodies being moved.
fn on_moved(d: &Dialog, s: &Sel) -> bool {
    match s {
        Sel::Edge { body, .. } | Sel::Face { body, .. } | Sel::Vertex { body, .. } => items(d, 0).body_names().contains(body),
        _ => false,
    }
}

/// A point of the model before this move where the earlier types' move puts it: on a moved body
/// (`moved`) or, for the bodies' centre, always.
fn carried(d: &Dialog, moved: bool, p: Vec3) -> Vec3 {
    match chain(d) {
        Some(c) if moved => apply_point(&c, p),
        _ => p,
    }
}

/// The value rows after the inputs; true when Enter was pressed in one.
pub fn rows(ui: &mut egui::Ui, k: &mut Kind) -> bool {
    let Kind::Move { mode, x, y, z, rx, ry, rz, angle } = k else { return false };
    let mut enter = false;
    match *mode {
        FREE | TRANSLATE => {
            enter |= expr_row(ui, "X Distance", x);
            enter |= expr_row(ui, "Y Distance", y);
            enter |= expr_row(ui, "Z Distance", z);
            if *mode == FREE {
                enter |= expr_row(ui, "X Angle", rx);
                enter |= expr_row(ui, "Y Angle", ry);
                enter |= expr_row(ui, "Z Angle", rz);
            }
        }
        ROTATE => enter |= expr_row(ui, "Angle", angle),
        POINT_TO_POSITION => {
            enter |= expr_row(ui, "X", x);
            enter |= expr_row(ui, "Y", y);
            enter |= expr_row(ui, "Z", z);
        }
        _ => {}
    }
    enter
}

/// Where a point pick is: a round edge stands for its centre, where the model is before this
/// move, in the world (a body of a placed component where its occurrence puts it, as it was
/// picked); any other pick is where it was picked.
fn sel_point(app: &SolveApp, d: &Dialog, s: Option<&Sel>) -> Option<Vec3> {
    let s = s?;
    match s {
        Sel::Edge { body, index, point } => {
            let st = match d.editing {
                Some((id, _)) => std::sync::Arc::new(solidcraft_engine::doc::world_state(&app.session.doc, &app.session.model.state_before(id))),
                None => app.session.world_state(),
            };
            // The centre is found where the body was modelled; the picked point is where it stands.
            Some(crate::dialogs::edge_circle_in(&st, body, *index).map_or(*point, |(c, ..)| carried(d, on_moved(d, s), c)))
        }
        Sel::Vertex { point, .. } | Sel::Face { point, .. } => Some(*point),
        _ => None,
    }
}

fn items(d: &Dialog, i: usize) -> &[Sel] {
    crate::selection::items(&d.inputs, i)
}

/// The centre of the picked bodies where they are before this move (after the earlier types').
fn bodies_center(app: &SolveApp, d: &Dialog) -> Option<Vec3> {
    let st = match d.editing {
        Some((id, _)) => app.session.model.state_before(id),
        None => app.session.model.state(),
    };
    let mut bb: Option<(Vec3, Vec3)> = None;
    for n in items(d, 0).body_names() {
        let Some(b) = st.body(&n) else { continue };
        let x = b.mesh().bounds();
        bb = Some(match bb {
            None => (x.min, x.max),
            Some((lo, hi)) => (
                Vec3::new(lo.x.min(x.min.x), lo.y.min(x.min.y), lo.z.min(x.min.z)),
                Vec3::new(hi.x.max(x.max.x), hi.y.max(x.max.y), hi.z.max(x.max.z)),
            ),
        });
    }
    bb.map(|(lo, hi)| carried(d, true, (lo + hi) * 0.5))
}

/// What a Free Move turns about: the picked pivot, else the kept one (editing), else the
/// bodies' centre. A straight edge picked as the pivot stands for its middle, a round one for
/// its centre, a vertex for itself. Picking the pivot moves only the triad, never the model.
fn pivot(app: &SolveApp, d: &Dialog) -> Option<Vec3> {
    if let Some(mid) = items(d, 1).first().and_then(|s| straight_edge_middle(app, d, s)) {
        return Some(mid);
    }
    if let Some(p) = sel_point(app, d, items(d, 1).first()) {
        return Some(p);
    }
    if let Some(a) = d.extra.get("pivot").and_then(|v| serde_json::from_value::<[f64; 3]>(v.clone()).ok()) {
        return Some(Vec3::new(a[0], a[1], a[2]));
    }
    bodies_center(app, d)
}

/// The middle of a straight edge, where the model stands before this move.
fn straight_edge_middle(app: &SolveApp, d: &Dialog, s: &Sel) -> Option<Vec3> {
    let Sel::Edge { body, index, .. } = s else { return None };
    let st = app.session.world_state();
    let m = st.body(body)?.mesh();
    let e = m.edges.get(*index)?;
    let (a, b) = (*e.first()?, *e.last()?);
    let dir = (b - a).normalized()?;
    if !e.iter().all(|p| (*p - a).cross(dir).len() < 1e-6 * (1.0 + (b - a).len())) {
        return None;
    }
    Some(carried(d, on_moved(d, s), (a + b) * 0.5))
}

/// Free Move's pivot: where the triad turns about, how it was set, and Reset (back to the
/// bodies' centre). Setting or resetting the pivot moves the triad only; the model stays.
pub(crate) fn pivot_row(app: &SolveApp, d: &mut Dialog, ui: &mut egui::Ui) {
    let picked = !items(d, 1).is_empty() || d.extra.contains_key("pivot");
    let at = pivot(app, d);
    let text = match at {
        Some(p) => format!(
            "{} ({}, {}, {})",
            crate::i18n::tr(if picked { "move.pivot_set" } else { "move.pivot_centre" }),
            crate::prefs::show_mm_bare(app, p.x),
            crate::prefs::show_mm_bare(app, p.y),
            crate::prefs::show_mm_bare(app, p.z)
        ),
        None => crate::i18n::tr("move.pivot_none").to_string(),
    };
    crate::dialogs::form_row(ui, "move.pivot", |ui| {
        ui.label(egui::RichText::new(text).color(crate::theme::Tokens::get().text_dim));
    });
    crate::ui_kit::text(ui, crate::i18n::tr("move.pivot_hint"), crate::ui_kit::Text::Hint("move:pivot_hint"));
    if picked {
        let reset = crate::ui_kit::button(ui, crate::i18n::tr("move.pivot_reset"), crate::ui_kit::Button::Small);
        crate::scenario::publish_handle("move:pivot_reset", reset.rect.center());
        if reset.clicked() {
            reset_pivot(d);
        }
    }
}

/// Free Move's frame: World (the values and the triad along X, Y and Z) or Local, along the
/// pivot pick: a face's normal is Z, a straight edge is X, a circle's axis is Z. Kept in `extra`
/// as `frame`. Switching it moves nothing until a value is typed or the triad dragged.
pub(crate) fn frame_row(app: &SolveApp, d: &mut Dialog, ui: &mut egui::Ui) {
    let mut i = usize::from(local_asked(d));
    let options = [crate::i18n::tr("move.frame_world"), crate::i18n::tr("move.frame_local")];
    let labels: Vec<&str> = options.iter().map(|s| s.as_ref()).collect();
    let changed = crate::dialogs::form_row(ui, "move.frame", |ui| {
        crate::ui_kit::segmented(
            ui,
            &mut i,
            &labels,
            crate::ui_kit::Segments { targets: &["move:frame_world", "move:frame_local"], small: true, ..Default::default() },
        )
    });
    if changed {
        if i == 1 {
            d.extra.insert("frame".into(), json!("local"));
        } else {
            d.extra.remove("frame");
        }
    }
    if local_asked(d) && frame(app, d).is_none() {
        crate::ui_kit::text(ui, crate::i18n::tr("move.frame_needs_pick"), crate::ui_kit::Text::Hint("move:frame_hint"));
    }
}

/// Whether the Local frame was chosen (it applies once the pivot pick gives it a direction).
fn local_asked(d: &Dialog) -> bool {
    matches!(d.kind, Kind::Move { mode: FREE, .. }) && d.extra.get("frame").and_then(Value::as_str) == Some("local")
}

/// The local frame Free Move works in, when Local is chosen and the pivot pick has a direction:
/// X, Y and Z, orthonormal and right-handed. None means the world axes.
pub(crate) fn frame(app: &SolveApp, d: &Dialog) -> Option<[Vec3; 3]> {
    if !local_asked(d) {
        return None;
    }
    let s = items(d, 1).first()?;
    let turn = |v: Vec3| match chain(d) {
        Some(c) if on_moved(d, s) => apply_vector(&c, v),
        _ => v,
    };
    match s {
        Sel::Face { body, index, point } => {
            let n =
                crate::dialogs::planar_face(&app.session, body, *index).map(|(_, n)| n).or_else(|| face_normal_near(app, body, *index, *point))?;
            frame_from_z(turn(n))
        }
        Sel::Edge { body, index, .. } => {
            let st = app.session.world_state();
            if let Some((_, axis, _)) = crate::dialogs::edge_circle_in(&st, body, *index) {
                return frame_from_z(turn(axis));
            }
            let m = st.body(body)?.mesh();
            let e = m.edges.get(*index)?;
            let (a, b) = (*e.first()?, *e.last()?);
            let dir = (b - a).normalized()?;
            e.iter().all(|p| (*p - a).cross(dir).len() < 1e-6 * (1.0 + (b - a).len())).then_some(())?;
            frame_from_x(turn(dir))
        }
        _ => None,
    }
}

/// A frame whose Z is `z`; X is the world axis least along `z`, made square to it.
pub(crate) fn frame_from_z(z: Vec3) -> Option<[Vec3; 3]> {
    let z = z.normalized()?;
    let w = least_along(z);
    let x = (w - z * w.dot(z)).normalized()?;
    Some([x, z.cross(x), z])
}

/// A frame whose X is `x`; Z is the world axis least along `x` (Z when it can be), made square.
pub(crate) fn frame_from_x(x: Vec3) -> Option<[Vec3; 3]> {
    let x = x.normalized()?;
    let w = if x.dot(Vec3::Z).abs() < 0.9 { Vec3::Z } else { least_along(x) };
    let z = (w - x * w.dot(x)).normalized()?;
    Some([x, z.cross(x), z])
}

fn least_along(v: Vec3) -> Vec3 {
    [Vec3::X, Vec3::Y, Vec3::Z].into_iter().min_by(|a, b| a.dot(v).abs().total_cmp(&b.dot(v).abs())).unwrap_or(Vec3::X)
}

/// Local values `v` along the frame's axes, as a world vector.
fn to_world(f: &[Vec3; 3], v: Vec3) -> Vec3 {
    f[0] * v.x + f[1] * v.y + f[2] * v.z
}

/// The normal of a curved face's mesh triangle nearest the picked point.
fn face_normal_near(app: &SolveApp, body: &str, face: usize, p: Vec3) -> Option<Vec3> {
    let st = app.session.world_state();
    let m = st.body(body)?.mesh();
    m.triangles
        .iter()
        .zip(&m.tri_face)
        .filter(|(_, tf)| **tf as usize == face)
        .filter_map(|(t, _)| m.tri(t))
        .min_by(|a, b| ((a[0] + a[1] + a[2]) / 3.0).dist(p).total_cmp(&((b[0] + b[1] + b[2]) / 3.0).dist(p)))
        .and_then(|[a, b, c]| (b - a).cross(c - a).normalized())
}

/// Back to turning about the bodies' centre: the pivot pick and any kept pivot go.
pub(crate) fn reset_pivot(d: &mut Dialog) {
    if let Some(input) = d.inputs.get_mut(1) {
        input.items.clear();
    }
    d.extra.remove("pivot");
}

fn len(app: &SolveApp, s: &str) -> Result<f64, String> {
    crate::length_input::eval(&app.session.doc, s, ValueKind::Length)
        .map_err(|e| e.to_string())
        .and_then(|v| if v.is_finite() { Ok(v) } else { Err("not a number".into()) })
}

fn ang(app: &SolveApp, s: &str) -> Result<f64, String> {
    crate::length_input::eval(&app.session.doc, s, ValueKind::Angle)
        .map_err(|e| e.to_string())
        .and_then(|v| if v.is_finite() { Ok(v) } else { Err("not a number".into()) })
}

fn mm(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{} mm", if s == "-0" || s.is_empty() { "0" } else { s })
}

fn deg(v: f64) -> String {
    let s = format!("{:.4}", v.to_degrees());
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{} deg", if s == "-0" || s.is_empty() { "0" } else { s })
}

/// The solid.move parameters (bodies, translate, axis, angle): the current type's move after
/// the earlier types' (`chain`), which alone is made while the current type's picks are missing.
pub fn params(app: &SolveApp, d: &Dialog) -> Result<Value, String> {
    let mut p = match (step(app, d)?, chain(d)) {
        (Step::Made(p), None) => p,
        (Step::Needs(e), None) => return Err(e),
        (Step::Made(p), Some(c)) => {
            let made = transform(app, &p)?;
            with_transform(p, &mat_mul(&made, &c))
        }
        (Step::Needs(_), Some(c)) => with_transform(json!({ "bodies": items(d, 0).body_names() }), &c),
    };
    if d.extra.get("copy").and_then(Value::as_bool).unwrap_or(false) {
        p["copy"] = json!(true);
    }
    Ok(p)
}

/// The current type's move, or what it still needs picked.
enum Step {
    Made(Value),
    Needs(String),
}

/// The rigid transform of solid.move parameters: the turn about the origin, then the translation.
fn transform(app: &SolveApp, p: &Value) -> Result<Mat, String> {
    let value = |v: &Value, f: fn(&SolveApp, &str) -> Result<f64, String>| match v {
        Value::String(e) => f(app, e),
        Value::Number(n) => n.as_f64().ok_or_else(|| "not a number".to_string()),
        _ => Err("not a number".into()),
    };
    let t = match p.get("translate").and_then(Value::as_array) {
        Some(a) if a.len() == 3 => Vec3::new(value(&a[0], len)?, value(&a[1], len)?, value(&a[2], len)?),
        _ => Vec3::ZERO,
    };
    let Some(angle) = p.get("angle") else { return Ok(rigid(t, Vec3::ZERO, Vec3::Z, 0.0)) };
    let axis = match p.get("axis").and_then(Value::as_array) {
        Some(a) if a.len() == 3 => Vec3::new(value(&a[0], len)?, value(&a[1], len)?, value(&a[2], len)?),
        _ => Vec3::Z,
    };
    Ok(rigid(t, Vec3::ZERO, axis, value(angle, ang)?))
}

/// `p` with its translation and turn replaced by `m`'s.
fn with_transform(mut p: Value, m: &Mat) -> Value {
    let rows = [0, 1, 2].map(|r| [m[0][r], m[1][r], m[2][r]]);
    let (axis, th) = gizmo::axis_angle(&rows);
    p["translate"] = json!([mm(m[3][0]), mm(m[3][1]), mm(m[3][2])]);
    if let Some(o) = p.as_object_mut() {
        o.remove("axis");
        o.remove("angle");
    }
    if th.abs() > 1e-12 {
        p["axis"] = json!([axis.x, axis.y, axis.z]);
        p["angle"] = json!(deg(th));
    }
    p
}

/// The current type's own move, from where the earlier types leave the bodies.
fn step(app: &SolveApp, d: &Dialog) -> Result<Step, String> {
    let Kind::Move { mode, x, y, z, rx, ry, rz, angle } = &d.kind else { return Err("not a move".into()) };
    let bodies = items(d, 0).body_names();
    if bodies.is_empty() {
        return Err("select bodies first".into());
    }
    let need_point = |i: usize, what: &str| sel_point(app, d, items(d, i).first()).ok_or(format!("select {what} first"));
    let num = |t: Vec3| json!([mm(t.x), mm(t.y), mm(t.z)]);
    let mut p = json!({ "bodies": bodies });
    match *mode {
        TRANSLATE => p["translate"] = json!([x, y, z]),
        FREE if let Some(f) = frame(app, d) => {
            // The values are along and about the local axes: the move in the world is the same
            // turn about the pivot and the same shift, carried into the frame.
            let a = [ang(app, rx)?, ang(app, ry)?, ang(app, rz)?];
            let t = to_world(&f, Vec3::new(len(app, x)?, len(app, y)?, len(app, z)?));
            let r = gizmo::mul(&gizmo::mul(&gizmo::rotation(f[2], a[2]), &gizmo::rotation(f[1], a[1])), &gizmo::rotation(f[0], a[0]));
            let (axis, th) = gizmo::axis_angle(&r);
            if th.abs() > 1e-12 {
                let piv = pivot(app, d).ok_or("select bodies first")?;
                p["translate"] = num(piv - gizmo::apply(&r, piv) + t);
                p["axis"] = json!([axis.x, axis.y, axis.z]);
                p["angle"] = json!(deg(th));
            } else {
                p["translate"] = num(t);
            }
        }
        FREE => {
            let a = [ang(app, rx)?, ang(app, ry)?, ang(app, rz)?];
            let turned: Vec<usize> = (0..3).filter(|i| a[*i].abs() > 1e-12).collect();
            if turned.is_empty() {
                p["translate"] = json!([x, y, z]);
                // A rotation kept from an edited move about another axis.
                for k in ["axis", "angle"] {
                    if let Some(v) = d.extra.get(k) {
                        p[k] = v.clone();
                    }
                }
            } else {
                let piv = pivot(app, d).ok_or("select bodies first")?;
                let r = gizmo::mul(&gizmo::mul(&gizmo::rotation(Vec3::Z, a[2]), &gizmo::rotation(Vec3::Y, a[1])), &gizmo::rotation(Vec3::X, a[0]));
                let (axis, th) = gizmo::axis_angle(&r);
                match turned.as_slice() {
                    // One turn about the origin: the typed values stay as they are.
                    [i] if piv.len() < 1e-9 => {
                        p["translate"] = json!([x, y, z]);
                        p["axis"] = json!([[1, 0, 0], [0, 1, 0], [0, 0, 1]][*i]);
                        p["angle"] = json!([rx, ry, rz][*i]);
                    }
                    _ => {
                        let t = Vec3::new(len(app, x)?, len(app, y)?, len(app, z)?);
                        p["translate"] = num(piv - gizmo::apply(&r, piv) + t);
                        p["axis"] = json!([axis.x, axis.y, axis.z]);
                        p["angle"] = json!(deg(th));
                    }
                }
            }
        }
        ROTATE => {
            let Some((o, a)) = items(d, 1).first().and_then(|s| axis_line(app, d, s)) else {
                return Ok(Step::Needs("select an axis, a straight or circular edge, or a cylinder, cone or torus face first".into()));
            };
            let th = ang(app, angle)?;
            let r = gizmo::rotation(a, th);
            p["translate"] = num(o - gizmo::apply(&r, o));
            p["axis"] = json!([a.x, a.y, a.z]);
            p["angle"] = json!(angle);
        }
        POINT_TO_POINT => {
            let (from, to) = match (need_point(1, "the point to move from"), need_point(2, "the point to move to")) {
                (Ok(from), Ok(to)) => (from, to),
                (Err(e), _) | (_, Err(e)) => return Ok(Step::Needs(e)),
            };
            p["translate"] = num(to - from);
        }
        _ => {
            let from = match need_point(1, "the point to move") {
                Ok(from) => from,
                Err(e) => return Ok(Step::Needs(e)),
            };
            let at = Vec3::new(len(app, x)?, len(app, y)?, len(app, z)?);
            p["translate"] = num(at - from);
        }
    }
    Ok(Step::Made(p))
}

/// An axis line: origin axes and sketch lines, a straight or circular body edge, or a cylinder,
/// cone or torus face (`dialogs::axis_of`), or a straight edge of a body where it was modelled;
/// on a moved body, where the earlier types' move puts it.
fn axis_line(app: &SolveApp, d: &Dialog, s: &Sel) -> Option<(Vec3, Vec3)> {
    let (o, a) = modelled_axis(app, s)?;
    match chain(d) {
        Some(c) if on_moved(d, s) => Some((apply_point(&c, o), apply_vector(&c, a))),
        _ => Some((o, a)),
    }
}

fn modelled_axis(app: &SolveApp, s: &Sel) -> Option<(Vec3, Vec3)> {
    if let Some(a) = crate::dialogs::axis_of(app, s) {
        return Some(a);
    }
    let Sel::Edge { body, index, .. } = s else { return None };
    let st = app.session.model.state();
    let m = st.body(body)?.mesh();
    let e = m.edges.get(*index)?;
    let (a, b) = (*e.first()?, *e.last()?);
    let dir = (b - a).normalized()?;
    // Straight: every point on the chord.
    e.iter().all(|p| (*p - a).cross(dir).len() < 1e-6 * (1.0 + (b - a).len())).then_some((a, dir))
}

/// Where the triad sits: the pivot carried by the move so far (Free Move and Translate only).
pub fn triad(app: &SolveApp, d: &Dialog) -> Option<gizmo::Triad> {
    let Kind::Move { mode, x, y, z, .. } = &d.kind else { return None };
    if !matches!(*mode, FREE | TRANSLATE) || bodies_empty(d) {
        return None;
    }
    let t = Vec3::new(len(app, x).unwrap_or(0.0), len(app, y).unwrap_or(0.0), len(app, z).unwrap_or(0.0));
    let f = frame(app, d);
    let mut triad = gizmo::Triad::world(pivot(app, d)? + f.map_or(t, |f| to_world(&f, t)), true, *mode == FREE);
    if let Some(f) = f {
        triad.axes = f;
    }
    Some(triad)
}

/// Rotate's ring lies on the selected axis, level with the picked bodies' centre.
pub(crate) fn rotation_axis(app: &SolveApp, d: &Dialog) -> Option<(Vec3, Vec3)> {
    if !matches!(d.kind, Kind::Move { mode: ROTATE, .. }) {
        return None;
    }
    let centre = bodies_center(app, d)?;
    let (origin, axis) = axis_line(app, d, items(d, 1).first()?)?;
    let axis = axis.normalized()?;
    Some((origin + axis * (centre - origin).dot(axis), axis))
}

/// Apply a triad drag to the dialog's values (added to the values when the drag began).
/// Which value the canvas box shows and types into, for the types that translate: X, Y or Z
/// (0 to 2), or, in Free Move, the angle about X, Y or Z (3 to 5). Kept in `extra` as
/// `value_field`; X at first.
pub fn value_field(d: &Dialog) -> usize {
    let Kind::Move { mode, .. } = &d.kind else { return 0 };
    let n = fields(*mode);
    d.extra.get("value_field").and_then(Value::as_u64).map_or(0, |f| f as usize).min(n.saturating_sub(1))
}

/// How many values the box can show for a move type (see [`value_field`]).
fn fields(mode: usize) -> usize {
    match mode {
        FREE => 6,
        TRANSLATE | POINT_TO_POSITION => 3,
        _ => 1,
    }
}

/// Show the next (`step` 1) or previous (`step` -1) value in the box, round the type's values.
pub fn step_value_field(d: &mut Dialog, step: i64) {
    let Kind::Move { mode, .. } = &d.kind else { return };
    let n = fields(*mode) as i64;
    let next = (value_field(d) as i64 + step).rem_euclid(n.max(1));
    d.extra.insert("value_field".into(), json!(next));
}

pub fn drag(app: &SolveApp, d: &mut Dialog, g: Drag) {
    // The box shows the value the handle drives: the distance along a dragged arrow, the angle
    // of a dragged ring (#4776). A plane square or the ball moves along two or three axes and
    // leaves it as it is.
    let field = match g.handle {
        crate::gizmo::Handle::Axis(i) => Some(i.min(2)),
        crate::gizmo::Handle::Ring(i) => Some(3 + i.min(2)),
        _ => None,
    };
    if let (Some(f), Kind::Move { mode, .. }) = (field, &d.kind)
        && f < fields(*mode)
    {
        d.extra.insert("value_field".into(), json!(f));
    }
    let Kind::Move { x, y, z, rx, ry, rz, .. } = &d.kind else { return };
    if g.started || !d.extra.contains_key("drag0") {
        let v = [len(app, x), len(app, y), len(app, z), ang(app, rx), ang(app, ry), ang(app, rz)].map(|r| r.unwrap_or(0.0));
        d.extra.insert("drag0".into(), json!(v));
    }
    let v0: [f64; 6] = d.extra.get("drag0").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let local = frame(app, d);
    let Kind::Move { x, y, z, rx, ry, rz, .. } = &mut d.kind else { return };
    match g.change {
        Change::Translate(t) => {
            // A local triad's drag is a shift along its own axes.
            let t = local.map_or(t, |f| Vec3::new(t.dot(f[0]), t.dot(f[1]), t.dot(f[2])));
            *x = crate::length_input::model(&app.session.doc, v0[0] + t.x);
            *y = crate::length_input::model(&app.session.doc, v0[1] + t.y);
            *z = crate::length_input::model(&app.session.doc, v0[2] + t.z);
        }
        Change::Rotate { axis, angle } => {
            let slot = match axis {
                0 => rx,
                1 => ry,
                _ => rz,
            };
            *slot = deg(v0.get(3 + axis.min(2)).copied().unwrap_or(0.0) + angle);
        }
        // Move/Copy's triad has no scale arrows.
        Change::Scale(_) => {}
    }
    if g.done {
        d.extra.remove("drag0");
    }
}

/// The dialog for editing a move: Free Move with its translation and, about a world axis
/// through the origin, its angle (another axis is kept as it is).
pub fn for_feature(
    doc: &solidcraft_engine::doc::Document,
    d: &mut Dialog,
    bodies: &[String],
    translate: &[solidcraft_engine::doc::Expr; 3],
    axis: Option<Vec3>,
    angle: Option<&solidcraft_engine::doc::Expr>,
    copy: bool,
) {
    let [x, y, z] = translate.clone().map(String::from);
    let mut k = kind(FREE, doc);
    if let Kind::Move { x: kx, y: ky, z: kz, rx, ry, rz, .. } = &mut k {
        (*kx, *ky, *kz) = (x, y, z);
        if let Some(a) = angle {
            let dir = axis.unwrap_or(Vec3::Z);
            let world = [Vec3::X, Vec3::Y, Vec3::Z].iter().position(|w| dir.cross(*w).len() < 1e-9 && dir.dot(*w) > 0.0);
            match world {
                Some(0) => *rx = a.to_string(),
                Some(1) => *ry = a.to_string(),
                Some(_) => *rz = a.to_string(),
                None => {
                    d.extra.insert("axis".into(), json!([dir.x, dir.y, dir.z]));
                    d.extra.insert("angle".into(), json!(a));
                }
            }
            // The stored move turns about the origin.
            d.extra.insert("pivot".into(), json!([0.0, 0.0, 0.0]));
        }
    }
    d.kind = k;
    d.inputs = inputs(FREE);
    if let Some(inp) = d.inputs.first_mut() {
        inp.items = bodies.iter().map(|n| Sel::Body { name: n.clone() }).collect();
    }
    if copy {
        d.extra.insert("copy".into(), json!(true));
    }
}

#[cfg(test)]
#[path = "dialogs_move_tests.rs"]
mod tests;
