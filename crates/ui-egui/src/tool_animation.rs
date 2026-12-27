//! Animated tooltips (R4): a small looping picture under the help of the main modelling tools, so
//! a new user sees what the tool does before trying it. Drawn with the painter in theme colours
//! (no image assets): a block, the part the tool works on in the accent colour, and the change
//! played over about two seconds, held, then started again.

use egui::{Color32, Pos2, Shape, Stroke, Vec2, pos2, vec2};

use crate::theme::Tokens;

/// The picture's size in points.
pub const SIZE: Vec2 = vec2(220.0, 96.0);

/// One loop, in seconds (the change plays over the first 70%, then holds).
const LOOP_S: f64 = 2.6;

/// The commands that have an animated tip.
pub const ANIMATED: &[&str] = &[
    "solid.chamfer",
    "solid.combine",
    "solid.draft",
    "solid.extrude",
    "solid.fillet",
    "solid.hole",
    "solid.mirror",
    "solid.move",
    "solid.offset_face",
    "solid.pattern.circular",
    "solid.pattern.rectangular",
    "solid.press_pull",
    "solid.revolve",
    "solid.shell",
];

/// Whether `command` has an animated tip.
pub fn has(command: &str) -> bool {
    ANIMATED.contains(&command)
}

/// Draw `command`'s animated tip in `ui`, if it has one, and keep it moving.
pub fn show(ui: &mut egui::Ui, command: &str) {
    if !has(command) {
        return;
    }
    let time = ui.input(|i| i.time);
    let (rect, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
    let t = Tokens::get();
    ui.painter().rect_filled(rect, t.radius_sm, t.panel_header);
    let shapes = frame(command, progress(time), rect.min, &t);
    ui.painter().with_clip_rect(rect).extend(shapes);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// How far the change has played (0 to 1) at `time` seconds: eased, then held at the end.
pub fn progress(time: f64) -> f32 {
    let phase = (time.rem_euclid(LOOP_S) / LOOP_S) as f32;
    let p = (phase / 0.7).clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

/// The colours of a picture.
struct Ink {
    front: Color32,
    side: Color32,
    top: Color32,
    edge: Stroke,
    accent: Stroke,
    accent_fill: Color32,
    hole: Color32,
    ghost: Stroke,
}

impl Ink {
    fn new(t: &Tokens) -> Ink {
        Ink {
            front: t.hover,
            side: t.border,
            top: t.icon.gamma_multiply(0.55),
            edge: Stroke::new(1.0, t.text_dim),
            accent: Stroke::new(2.0, t.accent),
            accent_fill: t.accent.gamma_multiply(0.55),
            hole: t.panel,
            ghost: Stroke::new(1.0, t.text_dim.gamma_multiply(0.5)),
        }
    }
}

/// The depth offset of the oblique view: back faces sit up and to the right.
const DEPTH: Vec2 = vec2(22.0, -14.0);

/// A prism: the convex `profile` (front face, clockwise on screen) pushed back by [`DEPTH`].
/// `top_fill` replaces the colour of the side faces that look up.
fn prism(out: &mut Vec<Shape>, ink: &Ink, profile: &[Pos2], top_fill: Option<Color32>) {
    let n = profile.len();
    if n < 3 {
        return;
    }
    let centre = profile.iter().fold(Vec2::ZERO, |a, p| a + p.to_vec2()) / n as f32;
    for i in 0..n {
        let (a, b) = (profile[i], profile[(i + 1) % n]);
        let along = b - a;
        let mut normal = vec2(along.y, -along.x);
        if normal.dot(a.to_vec2() - centre) < 0.0 {
            normal = -normal;
        }
        if normal.dot(DEPTH) <= 0.0 {
            continue;
        }
        let looks_up = normal.y < -normal.x.abs() * 0.3;
        let fill = if looks_up { top_fill.unwrap_or(ink.top) } else { ink.side };
        out.push(Shape::convex_polygon(vec![a, b, b + DEPTH, a + DEPTH], fill, ink.edge));
    }
    out.push(Shape::convex_polygon(profile.to_vec(), ink.front, ink.edge));
}

/// A rectangle profile from its bottom-left corner.
fn rect_profile(bottom_left: Pos2, w: f32, h: f32) -> Vec<Pos2> {
    let o = bottom_left;
    vec![o, pos2(o.x, o.y - h), pos2(o.x + w, o.y - h), pos2(o.x + w, o.y)]
}

/// A block from its bottom-left front corner.
fn block(out: &mut Vec<Shape>, ink: &Ink, bottom_left: Pos2, w: f32, h: f32) {
    prism(out, ink, &rect_profile(bottom_left, w, h), None);
}

/// The top face of a block (as [`block`] draws it): its four corners.
fn top_face(bottom_left: Pos2, w: f32, h: f32) -> [Pos2; 4] {
    let a = pos2(bottom_left.x, bottom_left.y - h);
    let b = pos2(a.x + w, a.y);
    [a, b, b + DEPTH, a + DEPTH]
}

fn arrow(out: &mut Vec<Shape>, from: Pos2, to: Pos2, stroke: Stroke) {
    out.push(Shape::line_segment([from, to], stroke));
    let dir = (to - from).normalized();
    let side = vec2(-dir.y, dir.x) * 4.0;
    out.push(Shape::convex_polygon(vec![to + dir * 2.0, to - dir * 6.0 + side, to - dir * 6.0 - side], stroke.color, Stroke::NONE));
}

/// The picture of `command` at progress `p` (0 to 1), drawn from `origin` (the top-left of
/// [`SIZE`]).
pub fn frame(command: &str, p: f32, origin: Pos2, t: &Tokens) -> Vec<Shape> {
    let ink = Ink::new(t);
    let mut out = Vec::new();
    let o = origin.to_vec2();
    let at = |x: f32, y: f32| pos2(x, y) + o;
    let base = at(70.0, 82.0);
    match command {
        "solid.extrude" => {
            let h = 4.0 + 44.0 * p;
            block(&mut out, &ink, base, 70.0, h);
            let top = top_face(base, 70.0, h);
            out.push(Shape::closed_line(top.to_vec(), ink.accent));
            let mid = pos2((top[0].x + top[2].x) / 2.0, (top[0].y + top[2].y) / 2.0);
            arrow(&mut out, mid, mid - vec2(0.0, 22.0), ink.accent);
        }
        "solid.press_pull" | "solid.offset_face" => {
            let h = 30.0 + 18.0 * p;
            block(&mut out, &ink, base, 70.0, h);
            let top = top_face(base, 70.0, h);
            out.push(Shape::convex_polygon(top.to_vec(), ink.accent_fill, ink.accent));
            let mid = pos2((top[0].x + top[2].x) / 2.0, (top[0].y + top[2].y) / 2.0);
            arrow(&mut out, mid, mid - vec2(0.0, 18.0), ink.accent);
        }
        "solid.fillet" | "solid.chamfer" => {
            let r = 22.0 * p;
            let (x0, y0, w, h) = (base.x, base.y, 70.0, 48.0);
            let mut profile = vec![pos2(x0, y0), pos2(x0, y0 - h)];
            let corner = pos2(x0 + w, y0 - h);
            if r < 0.5 {
                profile.push(corner);
            } else if command == "solid.chamfer" {
                profile.extend([pos2(corner.x - r, corner.y), pos2(corner.x, corner.y + r)]);
            } else {
                let centre = pos2(corner.x - r, corner.y + r);
                for k in 0..=8 {
                    let a = std::f32::consts::FRAC_PI_2 * (1.0 - k as f32 / 8.0);
                    profile.push(centre + vec2(a.cos(), -a.sin()) * r);
                }
            }
            profile.push(pos2(x0 + w, y0));
            prism(&mut out, &ink, &profile, None);
            // The worked edge: the round (or cut) along the depth.
            let tip = if r < 0.5 { corner } else { pos2(corner.x - r * 0.3, corner.y + r * 0.3) };
            out.push(Shape::line_segment([tip, tip + DEPTH], ink.accent));
        }
        "solid.shell" => {
            block(&mut out, &ink, base, 70.0, 46.0);
            let top = top_face(base, 70.0, 46.0);
            let wall = 7.0 * (1.0 - p) + 5.0;
            let opening = p.max(0.05);
            let c = pos2((top[0].x + top[2].x) / 2.0, (top[0].y + top[2].y) / 2.0);
            let inner: Vec<Pos2> = top
                .iter()
                .map(|q| {
                    let d = *q - c;
                    c + d * opening * (1.0 - wall / 40.0)
                })
                .collect();
            out.push(Shape::closed_line(top.to_vec(), ink.accent));
            out.push(Shape::convex_polygon(inner, ink.hole, ink.edge));
        }
        "solid.hole" => {
            block(&mut out, &ink, base, 70.0, 40.0);
            let top = top_face(base, 70.0, 40.0);
            let c = pos2((top[0].x + top[2].x) / 2.0, (top[0].y + top[2].y) / 2.0);
            let r = 3.0 + 11.0 * p;
            let ring: Vec<Pos2> = (0..20)
                .map(|k| {
                    let a = std::f32::consts::TAU * k as f32 / 20.0;
                    c + vec2(a.cos() * r, a.sin() * r * 0.45)
                })
                .collect();
            out.push(Shape::convex_polygon(ring, ink.hole, ink.accent));
        }
        "solid.draft" => {
            let lean = 14.0 * p;
            let profile = vec![
                pos2(base.x, base.y),
                pos2(base.x + lean, base.y - 48.0),
                pos2(base.x + 70.0 - lean, base.y - 48.0),
                pos2(base.x + 70.0, base.y),
            ];
            prism(&mut out, &ink, &profile, None);
            out.push(Shape::line_segment([profile[0], profile[1]], ink.accent));
            out.push(Shape::line_segment([profile[2], profile[3]], ink.accent));
        }
        "solid.move" => {
            let from = at(30.0, 82.0);
            out.push(Shape::closed_line(rect_profile(from, 50.0, 36.0), ink.ghost));
            let now = from + vec2(110.0 * p, -10.0 * p);
            block(&mut out, &ink, now, 50.0, 36.0);
            arrow(&mut out, from + vec2(25.0, -18.0), now + vec2(25.0, -18.0), ink.accent);
        }
        "solid.mirror" => {
            let plane = at(110.0, 0.0);
            block(&mut out, &ink, at(40.0, 82.0), 44.0, 40.0);
            out.extend(Shape::dashed_line(&[plane + vec2(0.0, 8.0), plane + vec2(0.0, 90.0)], ink.accent, 4.0, 3.0));
            if p > 0.05 {
                let mut copy = Vec::new();
                block(&mut copy, &ink, at(136.0, 82.0), 44.0, 40.0);
                let fade = p;
                out.extend(copy.into_iter().map(|s| fade_shape(s, fade)));
            }
        }
        "solid.pattern.rectangular" => {
            let shown = 1 + (p * 5.99) as usize;
            for k in 0..6usize.min(shown) {
                let (i, j) = (k % 3, k / 3);
                block(&mut out, &ink, at(28.0 + i as f32 * 52.0 + j as f32 * 14.0, 88.0 - j as f32 * 34.0), 28.0, 18.0);
            }
            out.push(Shape::line_segment([at(42.0, 79.0), at(146.0, 79.0)], ink.accent));
        }
        "solid.pattern.circular" => {
            let c = at(110.0, 50.0);
            out.push(Shape::circle_stroke(c, 3.0, ink.accent));
            let shown = 1 + (p * 7.99) as usize;
            for k in 0..8usize.min(shown) {
                let a = std::f32::consts::TAU * k as f32 / 8.0;
                let q = c + vec2(a.cos() * 62.0, a.sin() * 26.0);
                block(&mut out, &ink, q + vec2(-8.0, 6.0), 16.0, 12.0);
            }
        }
        "solid.revolve" => {
            let axis = at(110.0, 0.0);
            out.extend(Shape::dashed_line(&[axis + vec2(0.0, 6.0), axis + vec2(0.0, 92.0)], ink.accent, 4.0, 3.0));
            let sweep = std::f32::consts::TAU * p;
            for (y, r) in [(22.0, 40.0), (80.0, 40.0)] {
                let pts: Vec<Pos2> = (0..=32)
                    .map(|k| {
                        let a = sweep * k as f32 / 32.0;
                        at(110.0, y) + vec2(a.cos() * r, a.sin() * r * 0.3)
                    })
                    .collect();
                out.push(Shape::line(pts, ink.edge));
            }
            let a = sweep;
            let off = vec2(a.cos(), a.sin() * 0.3);
            let profile =
                vec![at(110.0, 80.0) + off * 18.0, at(110.0, 22.0) + off * 18.0, at(110.0, 22.0) + off * 40.0, at(110.0, 80.0) + off * 40.0];
            out.push(Shape::convex_polygon(profile, ink.accent_fill, ink.accent));
        }
        "solid.combine" => {
            let gap = 30.0 * (1.0 - p);
            block(&mut out, &ink, at(46.0 - gap, 82.0), 60.0, 40.0);
            block(&mut out, &ink, at(84.0 + gap, 82.0), 60.0, 40.0);
            if p > 0.95 {
                out.push(Shape::closed_line(rect_profile(at(46.0, 82.0), 98.0, 40.0), ink.accent));
            }
        }
        _ => {}
    }
    out
}

/// `shape` drawn at `alpha` (0 to 1) of its colours.
fn fade_shape(shape: Shape, alpha: f32) -> Shape {
    match shape {
        Shape::Path(mut path) => {
            path.fill = path.fill.gamma_multiply(alpha);
            if let egui::epaint::ColorMode::Solid(c) = path.stroke.color {
                path.stroke.color = egui::epaint::ColorMode::Solid(c.gamma_multiply(alpha));
            }
            Shape::Path(path)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_animated_tool_is_a_documented_command_and_draws_at_every_step() {
        let t = Tokens::get();
        for id in ANIMATED {
            assert!(crate::command_help::DOCUMENTED.contains(id), "{id} has a picture but no help");
            for step in 0..=10 {
                let shapes = frame(id, step as f32 / 10.0, pos2(0.0, 0.0), &t);
                assert!(!shapes.is_empty(), "{id} at {step}");
                for shape in &shapes {
                    let r = shape.visual_bounding_rect();
                    assert!(r.min.x.is_finite() && r.max.y.is_finite(), "{id} at {step}");
                }
            }
        }
        assert!(frame("sketch.line", 0.5, pos2(0.0, 0.0), &t).is_empty());
        let mut sorted = ANIMATED.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, ANIMATED, "kept sorted");
    }

    #[test]
    fn the_change_plays_then_holds_and_loops() {
        assert_eq!(progress(0.0), 0.0);
        assert!((progress(LOOP_S * 0.7) - 1.0).abs() < 1e-4);
        assert_eq!(progress(LOOP_S * 0.9), 1.0, "held at the end");
        assert!(progress(LOOP_S * 1.1) < 0.2, "and starts again");
        assert!(progress(LOOP_S * 0.2) < progress(LOOP_S * 0.4));
    }
}
