//! The viewport side of the canvas card (`browser_canvas`):
//! - Edit Canvas: the move/turn triad on the image, along its own X and Y, with scale arrows
//!   at its centre (the pivot); the arrow keys nudge it one step (Shift: ten).
//! - Calibrate: clicks on the image pick the two points (snapping to the image's corners, edge
//!   middles and centre), shown with the line between them and its length; both can be dragged.
//! - Canvas to Sketch: the trace previewed on the image.

use egui::{Align2, Color32, FontId, Pos2, Sense, Stroke, vec2};
use serde_json::json;
use solidcraft_engine::doc::canvas::Canvas;
use solidcraft_engine::geom::{Plane, Vec2, Vec3};

use crate::SolveApp;
use crate::browser::CanvasPanel;
use crate::gizmo::{self, Change, Triad};
use crate::theme::Tokens;
use crate::viewport::Proj;

/// How near (screen points) a calibration pick snaps to a spot on the image.
const SNAP_PX: f32 = 10.0;
/// Radius of a calibration point (screen points).
const POINT_PX: f32 = 5.0;

fn open(app: &SolveApp) -> Option<(CanvasPanel, Canvas, Plane)> {
    let m = app.tree.canvas_panel.clone()?;
    let c = app.session.doc.canvases.iter().find(|c| c.id == m.canvas)?.clone();
    let (vals, _) = app.session.doc.param_values();
    let plane = app.session.doc.canvas_plane(&vals, &c).ok()?;
    Some((m, c, plane))
}

/// The canvas's own X and Y in the world (its plane's, turned by its angle).
fn frame(c: &Canvas, plane: &Plane) -> (Vec3, Vec3) {
    let (s, k) = c.angle.sin_cos();
    (plane.x * k + plane.y * s, plane.y * k - plane.x * s)
}

/// The triad on the canvas being edited.
pub(crate) fn triad(app: &SolveApp) -> Option<Triad> {
    let (m, c, plane) = open(app)?;
    // A tool or dialog started meanwhile (another image, a decal…) has the view's clicks.
    if !m.editing() || app.applying.is_some() || app.tool.is_some() || app.dialog.is_some() {
        return None;
    }
    let (x, y) = frame(&c, &plane);
    Some(Triad::planar(plane.to_world(c.center), x, y, true))
}

/// A canvas handle under the pointer: navigation and picking leave the press to it.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    if triad(app).is_some_and(|t| gizmo::contains_pointer(proj, &t, p)) {
        return true;
    }
    point_under(app, proj, p).is_some()
}

/// The calibration point (0: A, 1: B) under the screen point.
fn point_under(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<usize> {
    let (m, _, plane) = open(app)?;
    if !m.calibrate {
        return None;
    }
    [m.a, m.b].iter().enumerate().find_map(|(i, q)| {
        let s = proj.to_screen(plane.to_world(Vec2::from((*q)?)))?;
        (s.distance(p) <= POINT_PX * 2.0).then_some(i)
    })
}

/// The spots a calibration pick snaps to: the image's corners, edge middles and centre.
fn snap_spots(c: &Canvas) -> Vec<Vec2> {
    let k = c.corners();
    let mut out = k.to_vec();
    for i in 0..4 {
        out.push((k[i] + k[(i + 1) % 4]) * 0.5);
    }
    out.push(c.center);
    out
}

/// The point on the canvas plane under the screen point, snapped to a spot of the image near
/// it; and whether it snapped.
fn pick_point(c: &Canvas, plane: &Plane, proj: &Proj, p: Pos2) -> Option<(Vec2, bool)> {
    let (o, d) = proj.ray(p);
    let q = plane.to_local(plane.intersect_ray(o, d)?);
    let near = snap_spots(c)
        .into_iter()
        .filter_map(|s| Some((s, proj.to_screen(plane.to_world(s))?.distance(p))))
        .filter(|(_, d)| *d <= SNAP_PX)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    Some(near.map_or((q, false), |(s, _)| (s, true)))
}

/// A click in the view while calibrating picks a point: A, then B (the distance then starts
/// from what they measure), then A again. True when the click was taken.
pub(crate) fn click(app: &mut SolveApp, proj: &Proj, p: Pos2) -> bool {
    let Some((mut m, c, plane)) = open(app) else { return false };
    if !m.calibrate || app.dialog.is_some() {
        return false;
    }
    if point_under(app, proj, p).is_some() {
        return true;
    }
    let Some((q, _)) = pick_point(&c, &plane, proj, p) else { return true };
    match (m.a, m.b) {
        (None, _) => m.a = Some([q.x, q.y]),
        (Some(a), None) => {
            let d = Vec2::from(a).dist(q);
            if d < 1e-9 {
                return true;
            }
            m.b = Some([q.x, q.y]);
            m.distance = (d * 1e6).round() / 1e6;
            // The card's distance field takes the keyboard.
            m.focus = true;
        }
        _ => {
            m.a = Some([q.x, q.y]);
            m.b = None;
        }
    }
    app.tree.canvas_panel = Some(m);
    true
}

/// Draw the card's handles and previews, and run their drags.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    let Some((m, c, plane)) = open(app) else { return };
    let tk = Tokens::get();
    // The image's outline, so it reads as the thing being worked on.
    let border: Vec<Pos2> = c.world_corners(&plane).iter().filter_map(|w| proj.to_screen(*w)).collect();
    if border.len() == 4 {
        painter.add(egui::Shape::closed_line(border, Stroke::new(1.0, tk.text_dim)));
    }
    if m.trace.is_some() {
        preview(painter, proj, &c, &plane, tk.accent);
    } else if m.calibrate {
        calibrate(app, ui, painter, proj, m, &c, &plane);
    } else {
        handles(app, ui, painter, proj, m, &c, &plane);
    }
}

fn preview(painter: &egui::Painter, proj: &Proj, c: &Canvas, plane: &Plane, colour: Color32) {
    crate::browser_canvas::with_preview(c.id, |r| {
        let Ok((_, lines)) = r else { return };
        for (pts, closed) in lines {
            let s: Vec<Pos2> = pts.iter().filter_map(|q| proj.to_screen(plane.to_world(*q))).collect();
            if s.len() < 2 {
                continue;
            }
            let stroke = Stroke::new(1.8, colour);
            painter.add(if *closed { egui::Shape::closed_line(s, stroke) } else { egui::Shape::line(s, stroke) });
        }
    });
}

fn handles(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj, mut m: CanvasPanel, c: &Canvas, plane: &Plane) {
    let Some(t) = triad(app) else { return };
    let step = crate::manipulator_step::linear(proj, t.center);
    let now = ([c.center.x, c.center.y], c.width, c.angle);
    let mut want = now;
    let mut label = None;
    if let Some(g) = gizmo::show(ui, painter, proj, egui::Id::new("sc_canvas_triad"), &t, step) {
        if g.started || m.drag0.is_none() {
            m.drag0 = Some(now);
        }
        let (c0, w0, a0) = m.drag0.unwrap_or(now);
        match g.change {
            Change::Translate(v) => {
                let d = Vec2::new(v.dot(plane.x), v.dot(plane.y));
                want.0 = [c0[0] + d.x, c0[1] + d.y];
                label = Some(crate::browser_canvas::length_text(app, d.len()));
            }
            Change::Rotate { angle, .. } => {
                want.2 = a0 + angle;
                label = Some(format!("{:.1}°", angle.to_degrees()));
            }
            Change::Scale(k) => {
                want.1 = (w0 * k).clamp(0.01, 1e6);
                label = Some(format!("×{k:.2}  {}", crate::browser_canvas::length_text(app, want.1)));
            }
        }
        if g.done {
            m.drag0 = None;
        }
    }
    // Arrow keys: a step along the plane's X and Y (Shift: ten), while the pointer is on the view.
    let over = ui.rect_contains_pointer(proj.rect);
    if over {
        crate::manipulator_step::note_arrow_hovered();
        let (dx, dy) = arrow_keys(ui.ctx());
        if dx != 0 || dy != 0 {
            want.0 = [want.0[0] + f64::from(dx) * step, want.0[1] + f64::from(dy) * step];
        }
    }
    if want != now {
        let (center, width, angle) = want;
        crate::browser_canvas::edit_live(app, m.depth, json!({ "canvas": c.id, "center": center, "width": width, "angle": angle.to_degrees() }));
    }
    if let (Some(text), Some(at)) = (label, ui.input(|i| i.pointer.hover_pos())) {
        let tk = Tokens::get();
        painter.text(at + vec2(16.0, -14.0), Align2::LEFT_BOTTOM, text, FontId::proportional(tk.font_label), tk.text);
    }
    // Keep the card's own state (it may have changed this frame too); only the drag is ours.
    if let Some(p) = app.tree.canvas_panel.as_mut() {
        p.drag0 = m.drag0;
    }
}

/// Arrow keys pressed this frame as steps along X and Y; the keys are taken. Nothing while a
/// field or menu has the keyboard, or with Ctrl, Cmd or Alt (those keep moving the view).
fn arrow_keys(ctx: &egui::Context) -> (i32, i32) {
    if ctx.memory(|m| m.focused().is_some()) || egui::Popup::is_any_open(ctx) {
        return (0, 0);
    }
    let dir = |key: &egui::Key| match key {
        egui::Key::ArrowRight => (1, 0),
        egui::Key::ArrowLeft => (-1, 0),
        egui::Key::ArrowUp => (0, 1),
        egui::Key::ArrowDown => (0, -1),
        _ => (0, 0),
    };
    ctx.input_mut(|i| {
        if i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt {
            return (0, 0);
        }
        let each = if i.modifiers.shift { 10 } else { 1 };
        let (mut x, mut y) = (0, 0);
        for e in &i.events {
            if let egui::Event::Key { key, pressed: true, .. } = e {
                let (a, b) = dir(key);
                x += a * each;
                y += b * each;
            }
        }
        i.events.retain(|e| !matches!(e, egui::Event::Key { key, .. } if dir(key) != (0, 0)));
        (x, y)
    })
}

fn calibrate(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj, mut m: CanvasPanel, c: &Canvas, plane: &Plane) {
    let tk = Tokens::get();
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|p| proj.rect.contains(*p) && !crate::shell::covered(app, *p));
    let to_screen = |q: Vec2| proj.to_screen(plane.to_world(q));
    // Drags of the points already picked.
    let mut changed = false;
    for (i, slot) in [m.a, m.b].into_iter().enumerate() {
        let Some(q) = slot.and_then(|q| to_screen(Vec2::from(q))) else { continue };
        let rect = egui::Rect::from_center_size(q, egui::Vec2::splat(POINT_PX * 4.0));
        let r = ui.interact(rect, egui::Id::new(("sc_canvas_cal_point", i)), Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab);
        crate::scenario::publish_handle(if i == 0 { "canvas:a" } else { "canvas:b" }, q);
        if r.drag_started() {
            m.point_drag = Some(i);
        }
        if (r.dragged() || r.drag_stopped())
            && m.point_drag == Some(i)
            && let Some(p) = r.interact_pointer_pos().or(hover)
            && let Some((v, _)) = pick_point(c, plane, proj, p)
        {
            let slot = if i == 0 { &mut m.a } else { &mut m.b };
            *slot = Some([v.x, v.y]);
            changed = true;
        }
        if r.drag_stopped() {
            m.point_drag = None;
        }
    }
    if changed && let (Some(a), Some(b)) = (m.a, m.b) {
        m.distance = (Vec2::from(a).dist(Vec2::from(b)) * 1e6).round() / 1e6;
    }
    // Where the next click lands (snapped), with a rubber band from A.
    let next = hover.filter(|_| m.point_drag.is_none() && m.b.is_none()).and_then(|p| pick_point(c, plane, proj, p));
    if let Some((q, snapped)) = next {
        if let Some(s) = to_screen(q) {
            if snapped {
                painter.rect_stroke(
                    egui::Rect::from_center_size(s, egui::Vec2::splat(12.0)),
                    1.0,
                    Stroke::new(1.5, tk.accent),
                    egui::StrokeKind::Middle,
                );
            }
            painter.circle_stroke(s, POINT_PX, Stroke::new(1.5, tk.accent));
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if let Some(a) = m.a {
            line(app, painter, proj, plane, Vec2::from(a), q, tk.accent.gamma_multiply(0.7));
        }
    }
    if let (Some(a), Some(b)) = (m.a, m.b) {
        line(app, painter, proj, plane, Vec2::from(a), Vec2::from(b), tk.accent);
    }
    for (q, name) in [(m.a, "A"), (m.b, "B")] {
        if let Some(s) = q.and_then(|q| to_screen(Vec2::from(q))) {
            painter.circle(s, POINT_PX, tk.accent, Stroke::new(1.5, tk.overlay));
            painter.text(s + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, name, FontId::proportional(tk.font_label), tk.text);
        }
    }
    if let Some(p) = app.tree.canvas_panel.as_mut() {
        p.a = m.a;
        p.b = m.b;
        p.point_drag = m.point_drag;
        if changed {
            p.distance = m.distance;
        }
    }
}

/// The line between two points of the image with its length at the middle.
fn line(app: &SolveApp, painter: &egui::Painter, proj: &Proj, plane: &Plane, a: Vec2, b: Vec2, colour: Color32) {
    let (Some(sa), Some(sb)) = (proj.to_screen(plane.to_world(a)), proj.to_screen(plane.to_world(b))) else { return };
    painter.line_segment([sa, sb], Stroke::new(2.0, colour));
    let tk = Tokens::get();
    let text = crate::browser_canvas::length_text(app, a.dist(b));
    let mid = sa + (sb - sa) * 0.5;
    let galley = painter.layout_no_wrap(text, FontId::proportional(tk.font_label), tk.text);
    let rect = egui::Rect::from_center_size(mid + vec2(0.0, -14.0), galley.size() + vec2(8.0, 4.0));
    painter.rect_filled(rect, 3.0, tk.overlay);
    painter.galley(rect.min + vec2(4.0, 2.0), galley, tk.text);
}
