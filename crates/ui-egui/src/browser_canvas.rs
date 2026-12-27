//! The canvas card the Browser opens for a reference image:
//! - Edit Canvas: position, size, angle, opacity and flip (live, one undo step per opening);
//!   the viewport shows arrows to move it, a ring to turn it and arrows at its centre to scale
//!   it (`canvas_handles`), and the arrow keys nudge it.
//! - Calibrate: click two points on the image, then type their true distance.
//! - Canvas to Sketch: choose how the picture is read (method, sensitivity, smoothing, spots,
//!   detail, background) while the viewport previews the trace on the image.

use std::cell::RefCell;

use serde_json::{Value, json};
use solidcraft_engine::cmd::canvas_sketch::{self as trace, Method, TraceOptions, Traced};
use solidcraft_engine::doc::canvas::Canvas;
use solidcraft_engine::geom::Vec2;

use crate::SolveApp;
use crate::browser::panel_pos;
use crate::ui_kit;

/// Canvas to Sketch's choices, as the card shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceChoices {
    /// Index into [`Method::ALL`].
    pub method: usize,
    /// Sensitivity chosen from the picture.
    pub auto_sensitivity: bool,
    /// 0…100 %.
    pub sensitivity: f64,
    /// Blur radius, 0…4.
    pub smoothing: usize,
    /// Spots under this share of the picture are left out, 0…2 %.
    pub spots: f64,
    /// Index into [`DETAILS`].
    pub detail: usize,
    /// 0 from the picture, 1 light background, 2 dark background.
    pub background: usize,
}

impl Default for TraceChoices {
    fn default() -> Self {
        TraceChoices { method: 0, auto_sensitivity: true, sensitivity: 50.0, smoothing: 1, spots: 0.04, detail: 1, background: 0 }
    }
}

/// Working resolutions offered (pixels on the long side).
pub const DETAILS: [u32; 4] = [256, 512, 1024, 2048];

impl TraceChoices {
    pub fn options(&self) -> TraceOptions {
        TraceOptions {
            method: Method::ALL.get(self.method).copied().unwrap_or(Method::Auto),
            sensitivity: (!self.auto_sensitivity).then_some((self.sensitivity / 100.0).clamp(0.0, 1.0)),
            smoothing: self.smoothing.min(4),
            min_size: (self.spots / 100.0).clamp(0.0, 0.05),
            invert: match self.background {
                1 => Some(false),
                2 => Some(true),
                _ => None,
            },
            detail: DETAILS.get(self.detail).copied().unwrap_or(512),
        }
    }

    /// `canvas.to_sketch`'s parameters for these choices.
    pub fn params(&self, canvas: u64) -> Value {
        let o = self.options();
        let mut p = json!({
            "canvas": canvas, "method": o.method.name(), "smoothing": o.smoothing, "min_size": o.min_size, "detail": o.detail
        });
        if let Some(obj) = p.as_object_mut() {
            if let Some(s) = o.sensitivity {
                obj.insert("sensitivity".into(), json!(s));
            }
            if let Some(i) = o.invert {
                obj.insert("invert".into(), json!(i));
            }
        }
        p
    }
}

fn method_label(m: Method) -> &'static str {
    match m {
        Method::Auto => crate::i18n::tr("canvas.trace_auto"),
        Method::Outline => crate::i18n::tr("canvas.trace_outline"),
        Method::Centerline => crate::i18n::tr("canvas.trace_centerline"),
        Method::Edges => crate::i18n::tr("canvas.trace_edges"),
        Method::Adaptive => crate::i18n::tr("canvas.trace_adaptive"),
    }
}

fn method_tip(m: Method) -> &'static str {
    match m {
        Method::Auto => crate::i18n::tr("canvas.trace_auto_tip"),
        Method::Outline => crate::i18n::tr("canvas.trace_outline_tip"),
        Method::Centerline => crate::i18n::tr("canvas.trace_centerline_tip"),
        Method::Edges => crate::i18n::tr("canvas.trace_edges_tip"),
        Method::Adaptive => crate::i18n::tr("canvas.trace_adaptive_tip"),
    }
}

// --- The trace preview ------------------------------------------------------------------------

/// A finished preview: the trace and its lines on the canvas plane, or why there is none.
pub type PreviewResult = Result<(Traced, Vec<(Vec<Vec2>, bool)>), String>;

#[derive(Default)]
struct Preview {
    /// The key of what `done` shows.
    done: Option<(String, u64, PreviewResult)>,
    #[cfg(not(target_arch = "wasm32"))]
    running: Option<(String, std::sync::mpsc::Receiver<PreviewResult>)>,
}

thread_local! {
    static PREVIEW: RefCell<Preview> = RefCell::new(Preview::default());
}

fn compute(canvas: &Canvas, o: &TraceOptions) -> PreviewResult {
    let prep = trace::prepare(canvas, o.detail)?;
    let t = trace::trace::trace(&prep, o);
    let lines = trace::preview_lines(canvas, &t);
    Ok((t, lines))
}

fn key(c: &Canvas, o: &TraceOptions) -> String {
    format!("{}:{}:{:?}:{:?}:{}:{}:{}:{o:?}", c.id, c.data.len(), c.center, c.width, c.angle, c.flip, c.pixels[0])
}

/// Keep the preview of `c` with options `o` current: start it when it is out of date (off the
/// window thread where there are threads), collect it when done. True while one runs.
pub(crate) fn refresh_preview(ctx: &egui::Context, c: &Canvas, o: &TraceOptions) -> bool {
    let k = key(c, o);
    PREVIEW.with(|p| {
        let mut p = p.borrow_mut();
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some((rk, rx)) = &p.running {
                match rx.try_recv() {
                    Ok(r) => {
                        let rk = rk.clone();
                        p.done = Some((rk, c.id, r));
                        p.running = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => p.running = None,
                }
            }
        }
        if p.done.as_ref().is_some_and(|(dk, ..)| *dk == k) {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if p.running.as_ref().is_some_and(|(rk, _)| *rk == k) {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
                return true;
            }
            if !cfg!(test) && p.running.is_none() {
                let (tx, rx) = std::sync::mpsc::channel();
                let (canvas, opts) = (c.clone(), *o);
                let spawned = std::thread::Builder::new().name("canvas-trace".into()).spawn(move || {
                    let _ = tx.send(compute(&canvas, &opts));
                });
                if spawned.is_ok() {
                    p.running = Some((k, rx));
                    ctx.request_repaint_after(std::time::Duration::from_millis(30));
                    return true;
                }
            } else if p.running.is_some() {
                // An older choice is still tracing: this one starts when it is done.
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
                return true;
            }
        }
        let _ = ctx;
        p.done = Some((k, c.id, compute(c, o)));
        false
    })
}

/// The latest preview of canvas `id` (perhaps for choices just changed), for the viewport.
pub(crate) fn with_preview<R>(id: u64, f: impl FnOnce(&PreviewResult) -> R) -> Option<R> {
    PREVIEW.with(|p| p.borrow().done.as_ref().filter(|(_, c, _)| *c == id).map(|(_, _, r)| f(r)))
}

/// Forget the preview (the card closed).
pub(crate) fn clear_preview() {
    PREVIEW.with(|p| p.borrow_mut().done = None);
}

// --- The card ---------------------------------------------------------------------------------

/// A live edit of the canvas: one undo step for the whole opening of the card.
pub(crate) fn edit_live(app: &mut SolveApp, depth: usize, params: Value) -> bool {
    if app.run("canvas.edit", params).is_err() {
        return false;
    }
    if app.session.undo.len() > depth + 1 {
        let keep = app.session.undo.get(depth).cloned();
        app.session.undo.truncate(depth);
        app.session.undo.extend(keep);
    }
    true
}

/// A length in the design's units, with its unit.
pub(crate) fn length_text(app: &SolveApp, mm: f64) -> String {
    let (_, unit) = crate::prefs::unit_scale(&app.session.doc.units);
    format!("{} {unit}", crate::prefs::length_number(mm, unit, app.preferences.length_decimals))
}

pub(crate) fn panel(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(m) = app.tree.canvas_panel.clone() else {
        clear_preview();
        return;
    };
    let Some(c) = app.session.doc.canvases.iter().find(|c| c.id == m.canvas).cloned() else {
        app.tree.canvas_panel = None;
        return;
    };
    if m.trace.is_some() {
        trace_card(app, ctx, m, &c);
    } else if m.calibrate {
        calibrate_card(app, ctx, m, &c);
    } else {
        edit_card(app, ctx, m, &c);
    }
}

fn edit_card(app: &mut SolveApp, ctx: &egui::Context, m: crate::browser::CanvasPanel, c: &Canvas) {
    let mut edit: Option<Value> = None;
    let (units, decimals) = (app.session.doc.units.clone(), app.preferences.length_decimals);
    let title = crate::i18n::format("browser.edit_canvas_title", &[("name", &c.name)]);
    let (closed, action) = ui_kit::Window::new(egui::Id::new("sc_canvas_panel"), "canvas", &title)
        .placed(egui::Align2::LEFT_TOP, panel_pos(app))
        .fields()
        .actions("", crate::i18n::tr("ui.close"), None)
        .show(ctx, true, |ui| {
            let (mut x, mut y, mut w, mut ang, mut op, mut flip) = (c.center.x, c.center.y, c.width, c.angle.to_degrees(), c.opacity, c.flip);
            let mut changed = false;
            changed |= ui_kit::row(ui, crate::i18n::tr_label("Center X"), |ui| ui_kit::length_field(ui, &mut x, &units, decimals)).changed();
            changed |= ui_kit::row(ui, crate::i18n::tr_label("Center Y"), |ui| ui_kit::length_field(ui, &mut y, &units, decimals)).changed();
            changed |= ui_kit::row(ui, crate::i18n::tr_label("Width"), |ui| ui_kit::length_field(ui, &mut w, &units, decimals)).changed();
            changed |= ui_kit::row(ui, crate::i18n::tr_label("Angle"), |ui| ui_kit::angle_field(ui, &mut ang)).changed();
            changed |= ui_kit::row(ui, crate::i18n::tr_label("Opacity"), |ui| ui_kit::slider(ui, &mut op, 0.0..=1.0, Default::default())).changed();
            if ui_kit::checkbox_row(ui, "flip", crate::i18n::tr_label("Flip"), flip) {
                flip = !flip;
                changed = true;
            }
            ui_kit::status_line(ui, crate::i18n::tr("canvas.edit_hint"), ui_kit::StatusTone::Dim);
            if changed {
                edit = Some(json!({ "canvas": c.id, "center": [x, y], "width": w.clamp(0.01, 1e6), "angle": ang, "opacity": op, "flip": flip }));
            }
        });
    if let Some(p) = edit {
        edit_live(app, m.depth, p);
    }
    // A drag on the arrows may have changed the panel meanwhile: keep its state.
    if closed || action == ui_kit::Action::Cancel {
        app.tree.canvas_panel = None;
    }
}

fn calibrate_card(app: &mut SolveApp, ctx: &egui::Context, mut m: crate::browser::CanvasPanel, c: &Canvas) {
    let (units, decimals) = (app.session.doc.units.clone(), app.preferences.length_decimals);
    let title = crate::i18n::format("browser.calibrate_title", &[("name", &c.name)]);
    let measured = m.a.zip(m.b).map(|(a, b)| Vec2::from(a).dist(Vec2::from(b)));
    let measured_text = measured.map(|d| length_text(app, d));
    let ready = measured.is_some_and(|d| d > 1e-9);
    let mut again = false;
    let (closed, action) = ui_kit::Window::new(egui::Id::new("sc_canvas_panel"), "canvas", &title)
        .placed(egui::Align2::LEFT_TOP, panel_pos(app))
        .fields()
        .actions(crate::i18n::tr_label("Calibrate"), crate::i18n::tr("ui.cancel"), None)
        .show(ctx, ready, |ui| {
            let step = match (m.a, m.b) {
                (None, _) => "canvas.calibrate_pick_a",
                (Some(_), None) => "canvas.calibrate_pick_b",
                _ => "canvas.calibrate_type",
            };
            ui_kit::status_line(ui, crate::i18n::tr(step), ui_kit::StatusTone::Dim);
            if let Some(text) = &measured_text {
                ui_kit::row(ui, crate::i18n::tr("canvas.calibrate_measured"), |ui| ui.label(text.as_str()));
                let r = ui_kit::row(ui, crate::i18n::tr_label("Distance"), |ui| ui_kit::length_field(ui, &mut m.distance, &units, decimals));
                // The distance takes the keyboard once the second point is in.
                if std::mem::take(&mut m.focus) {
                    r.request_focus();
                }
                m.distance = m.distance.clamp(0.001, 1e6);
            }
            if m.a.is_some() && ui_kit::text_button(ui, crate::i18n::tr("canvas.calibrate_again"), true).clicked() {
                again = true;
            }
        });
    if again {
        m.a = None;
        m.b = None;
    }
    if action == ui_kit::Action::Ok
        && let (Some(a), Some(b)) = (m.a, m.b)
    {
        if app.run("canvas.calibrate", json!({ "canvas": c.id, "a": a, "b": b, "distance": m.distance })).is_ok() {
            app.tree.canvas_panel = None;
        }
        return;
    }
    // The viewport may have picked a point this frame: keep its picks.
    app.tree.canvas_panel = if closed || action == ui_kit::Action::Cancel {
        None
    } else {
        let latest = app.tree.canvas_panel.take();
        Some(match latest {
            Some(l) if !again => crate::browser::CanvasPanel { distance: m.distance, focus: m.focus, ..l },
            _ => m,
        })
    };
}

fn trace_card(app: &mut SolveApp, ctx: &egui::Context, mut m: crate::browser::CanvasPanel, c: &Canvas) {
    let Some(mut ch) = m.trace.clone() else { return };
    let opts = ch.options();
    let running = refresh_preview(ctx, c, &opts);
    let found = with_preview(c.id, |r| r.as_ref().map(|(t, _)| (t.outlines(), t.holes(), t.open(), t.method, t.sensitivity)).map_err(Clone::clone));
    let title = crate::i18n::format("canvas.trace_title", &[("name", &c.name)]);
    let labels: Vec<&str> = Method::ALL.iter().map(|m| method_label(*m)).collect();
    let details: Vec<String> = DETAILS.iter().map(|d| format!("{d} px")).collect();
    let details: Vec<&str> = details.iter().map(String::as_str).collect();
    let backgrounds = [crate::i18n::tr("canvas.trace_bg_auto"), crate::i18n::tr("canvas.trace_bg_light"), crate::i18n::tr("canvas.trace_bg_dark")];
    let has_curves = matches!(&found, Some(Ok((o, h, l, ..))) if o + h + l > 0);
    let (closed, action) = ui_kit::Window::new(egui::Id::new("sc_canvas_panel"), "canvas", &title)
        .placed(egui::Align2::LEFT_TOP, panel_pos(app))
        .fields()
        .actions(crate::i18n::tr("canvas.trace_ok"), crate::i18n::tr("ui.cancel"), None)
        .show(ctx, has_curves, |ui| {
            ui_kit::row(ui, crate::i18n::tr("canvas.trace_method"), |ui| ui_kit::dropdown(ui, "sc_canvas_trace_method", &mut ch.method, &labels));
            let method = Method::ALL.get(ch.method).copied().unwrap_or(Method::Auto);
            ui_kit::status_line(ui, method_tip(method), ui_kit::StatusTone::Dim);
            if ui_kit::checkbox_row(ui, "auto_sensitivity", crate::i18n::tr("canvas.trace_auto_sensitivity"), ch.auto_sensitivity) {
                ch.auto_sensitivity = !ch.auto_sensitivity;
            }
            // While automatic, the slider shows the sensitivity the picture chose.
            let mut shown = match (&found, ch.auto_sensitivity) {
                (Some(Ok((.., s))), true) => (s * 100.0).round(),
                _ => ch.sensitivity,
            };
            let pct = ui_kit::Slider { format: |v| format!("{v:.0} %"), step: Some(1.0), ..Default::default() };
            if ui_kit::row(ui, crate::i18n::tr("canvas.trace_sensitivity"), |ui| ui_kit::slider(ui, &mut shown, 0.0..=100.0, pct)).changed() {
                ch.sensitivity = shown;
                ch.auto_sensitivity = false;
            }
            let ints = ui_kit::Slider { format: |v| format!("{v:.0}"), step: Some(1.0), integer: true, ..Default::default() };
            ui_kit::row(ui, crate::i18n::tr("canvas.trace_smoothing"), |ui| ui_kit::slider(ui, &mut ch.smoothing, 0..=4, ints));
            let spots = ui_kit::Slider { format: |v| format!("{v:.2} %"), step: Some(0.01), ..Default::default() };
            ui_kit::row(ui, crate::i18n::tr("canvas.trace_spots"), |ui| ui_kit::slider(ui, &mut ch.spots, 0.0..=2.0, spots));
            ui_kit::row(ui, crate::i18n::tr("canvas.trace_detail"), |ui| ui_kit::dropdown(ui, "sc_canvas_trace_detail", &mut ch.detail, &details));
            ui_kit::row(ui, crate::i18n::tr("canvas.trace_background"), |ui| {
                ui_kit::dropdown(ui, "sc_canvas_trace_background", &mut ch.background, &backgrounds)
            });
            let (text, tone) = match &found {
                _ if running && found.is_none() => (crate::i18n::tr("canvas.trace_working").to_string(), ui_kit::StatusTone::Dim),
                Some(Ok((o, h, l, method, s))) if o + h + l > 0 => (
                    crate::i18n::format(
                        "canvas.trace_found",
                        &[
                            ("outlines", &o.to_string()),
                            ("holes", &h.to_string()),
                            ("open", &l.to_string()),
                            ("method", method_label(*method)),
                            ("sensitivity", &format!("{:.0}", s * 100.0)),
                        ],
                    ),
                    ui_kit::StatusTone::Dim,
                ),
                Some(Ok(_)) => (crate::i18n::tr("canvas.trace_nothing").to_string(), ui_kit::StatusTone::Warning),
                Some(Err(e)) => (e.clone(), ui_kit::StatusTone::Error),
                None => (crate::i18n::tr("canvas.trace_working").to_string(), ui_kit::StatusTone::Dim),
            };
            ui_kit::status_line(ui, &text, tone);
            ui_kit::status_line(ui, crate::i18n::tr("canvas.trace_preview_note"), ui_kit::StatusTone::Dim);
        });
    if action == ui_kit::Action::Ok {
        match app.run("canvas.to_sketch", ch.params(c.id)) {
            Ok(_) => {
                app.tree.canvas_panel = None;
                clear_preview();
            }
            Err(e) => app.set_status(e.to_string(), true),
        }
        return;
    }
    if closed || action == ui_kit::Action::Cancel {
        app.tree.canvas_panel = None;
        clear_preview();
        return;
    }
    m.trace = Some(ch);
    app.tree.canvas_panel = Some(m);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    fn canvas(h: &mut crate::scenario::Harness) -> u64 {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(400u32.to_be_bytes());
        png.extend(200u32.to_be_bytes());
        png.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let data = solidcraft_engine::doc::canvas::base64_encode(&png);
        h.app.run("canvas.insert", json!({"data": data, "plane": "XY", "width": 80})).unwrap()["canvas"].as_u64().unwrap()
    }

    /// A real picture: a black ring and a black square on white.
    fn picture(h: &mut crate::scenario::Harness) -> u64 {
        let mut img = image::RgbaImage::from_pixel(200, 100, image::Rgba([255, 255, 255, 255]));
        for (x, y, px) in img.enumerate_pixels_mut() {
            let d = ((x as f64 - 50.0).powi(2) + (y as f64 - 50.0).powi(2)).sqrt();
            if (15.0..40.0).contains(&d) || ((120..180).contains(&x) && (20..80).contains(&y)) {
                *px = image::Rgba([0, 0, 0, 255]);
            }
        }
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        let data = solidcraft_engine::doc::canvas::base64_encode(&out.into_inner());
        h.app.run("canvas.insert", json!({"data": data, "plane": "XY", "width": 80})).unwrap()["canvas"].as_u64().unwrap()
    }

    fn harness() -> crate::scenario::Harness {
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        h
    }

    fn at(p: egui::Pos2) -> serde_json::Value {
        json!([p.x, p.y])
    }

    #[test]
    fn edit_canvas_is_a_card_whose_close_keeps_the_live_edits() {
        let mut h = harness();
        let id = canvas(&mut h);
        h.app.tree.canvas_panel = Some(crate::browser::CanvasPanel::new(&h.app, id, false));
        h.frames(4);
        assert!(crate::scenario::handle_at("dialog:close").is_some() && h.widget("Close").is_some());
        assert!(h.widget("Calibrate").is_none(), "editing has no Calibrate action");
        for row in ["dialog:length:Center X", "dialog:angle:Angle", "dialog:slider:Opacity"] {
            assert!(crate::scenario::handle_at(row).is_some(), "{row}");
        }
        h.step(&json!({"widget": "Close"})).unwrap();
        h.frames(2);
        assert!(h.app.tree.canvas_panel.is_none());
        assert_eq!(h.app.session.doc.canvases.len(), 1);
    }

    /// The arrows on the image move it along its own X, the ring turns it and the arrows at
    /// its centre scale it about the centre; the whole opening is one undo step.
    #[test]
    fn arrows_on_the_canvas_move_turn_and_scale_it() {
        let mut h = harness();
        let id = canvas(&mut h);
        h.app.tree.canvas_panel = Some(crate::browser::CanvasPanel::new(&h.app, id, false));
        h.frames(4);
        let handle = |n: &str| crate::scenario::handle_at(n).unwrap_or_else(|| panic!("no {n}"));
        assert!(crate::scenario::handle_at("move_z").is_none(), "a canvas stays on its plane: no Z arrow");
        let (ball, x) = (handle("move_ball"), handle("move_x"));
        h.step(&json!({"drag": [at(x), at(x + (x - ball) * 0.5)], "alt": true})).unwrap();
        h.frames(2);
        let c = h.app.session.doc.canvases[0].clone();
        assert!(c.center.x > 5.0 && c.center.y.abs() < 1e-6, "moved along X: {:?}", c.center);
        let s = handle("move_scale");
        let ball = handle("move_ball");
        h.step(&json!({"drag": [at(s), at(s + (s - ball) * 1.0)]})).unwrap();
        h.frames(2);
        let c2 = h.app.session.doc.canvases[0].clone();
        assert!(c2.width > 120.0, "dragged out to twice as far: about twice as wide ({})", c2.width);
        assert!(c2.center.dist(c.center) < 1e-9, "scaled about its centre");
        let (r, ball) = (handle("move_rz"), handle("move_ball"));
        let v = r - ball;
        h.step(&json!({"drag": [at(r), at(ball + egui::vec2(-v.y, v.x))]})).unwrap();
        h.frames(2);
        let c3 = h.app.session.doc.canvases[0].clone();
        assert!(c3.angle.abs() > 0.3, "turned: {}", c3.angle);
        h.step(&json!({"widget": "Close"})).unwrap();
        h.frames(2);
        h.app.run("edit.undo", json!({})).unwrap();
        let back = &h.app.session.doc.canvases[0];
        assert!((back.width - 80.0).abs() < 1e-9 && back.center.x.abs() < 1e-9 && back.angle.abs() < 1e-9, "one undo: {back:?}");
    }

    /// With the card open and the pointer over the view, the arrow keys move the canvas a step.
    #[test]
    fn arrow_keys_nudge_the_canvas() {
        let mut h = harness();
        let id = canvas(&mut h);
        h.app.tree.canvas_panel = Some(crate::browser::CanvasPanel::new(&h.app, id, false));
        h.frames(4);
        let ball = crate::scenario::handle_at("move_ball").unwrap();
        h.step(&json!({"move": at(ball + egui::vec2(160.0, 120.0))})).unwrap();
        h.frames(2);
        h.step(&json!({"key": "ArrowRight"})).unwrap();
        h.step(&json!({"key": "ArrowUp", "shift": true})).unwrap();
        h.frames(2);
        let c = &h.app.session.doc.canvases[0];
        assert!(c.center.x > 0.0, "{:?}", c.center);
        assert!(c.center.y > 0.0 && (c.center.y / c.center.x - 10.0).abs() < 1e-6, "Shift takes ten steps: {:?}", c.center);
    }

    /// Calibrate: two clicks on the image, then the true distance.
    #[test]
    fn calibrate_picks_two_points_on_the_image() {
        let mut h = harness();
        let id = canvas(&mut h);
        let width = |h: &crate::scenario::Harness| h.app.session.doc.canvases[0].width;
        h.app.tree.canvas_panel = Some(crate::browser::CanvasPanel::new(&h.app, id, true));
        h.frames(4);
        h.step(&json!({"widget": "Cancel"})).unwrap();
        h.frames(2);
        assert!(h.app.tree.canvas_panel.is_none());
        assert!((width(&h) - 80.0).abs() < 1e-9);
        h.app.tree.canvas_panel = Some(crate::browser::CanvasPanel::new(&h.app, id, true));
        h.frames(4);
        h.step(&json!({"click": {"world": [-25.0, 3.0, 0.0]}})).unwrap();
        h.frames(2);
        h.step(&json!({"click": {"world": [15.0, 3.0, 0.0]}})).unwrap();
        h.frames(2);
        let p = h.app.tree.canvas_panel.clone().unwrap();
        let (a, b) = (p.a.unwrap(), p.b.unwrap());
        assert!((a[0] + 25.0).abs() < 0.3 && (b[0] - 15.0).abs() < 0.3, "{a:?} {b:?}");
        assert!((p.distance - 40.0).abs() < 0.5, "starts from the measured distance: {}", p.distance);
        assert!(crate::scenario::handle_at("canvas:a").is_some() && crate::scenario::handle_at("canvas:b").is_some());
        let mut p = p;
        p.distance = 20.0;
        h.app.tree.canvas_panel = Some(p);
        h.frames(2);
        h.step(&json!({"widget": "Calibrate"})).unwrap();
        h.frames(2);
        assert!(h.app.tree.canvas_panel.is_none());
        let k = 20.0 / (b[0] - a[0]).hypot(b[1] - a[1]);
        assert!((width(&h) - 80.0 * k).abs() < 1e-6, "calibrating to half the distance halves the image: {}", width(&h));
    }

    /// Canvas to Sketch opens a card that previews the trace and makes the sketch on OK.
    #[test]
    fn canvas_to_sketch_previews_then_makes_the_sketch() {
        let mut h = harness();
        let id = picture(&mut h);
        h.app.tree.canvas_panel = Some(crate::browser::CanvasPanel::tracing(&h.app, id));
        h.frames(4);
        let counts = super::with_preview(id, |r| r.as_ref().map(|(t, l)| (t.outlines(), t.holes(), l.len())).ok()).flatten();
        assert_eq!(counts, Some((2, 1, 3)), "the ring (two outlines, one a hole) and the square");
        // Lower sensitivity: the black stays black.
        if let Some(p) = h.app.tree.canvas_panel.as_mut().and_then(|p| p.trace.as_mut()) {
            p.method = 1;
            p.auto_sensitivity = false;
            p.sensitivity = 30.0;
        }
        h.frames(3);
        let t = super::with_preview(id, |r| r.as_ref().map(|(t, _)| (t.method, t.outlines())).ok()).flatten();
        assert_eq!(t, Some((solidcraft_engine::cmd::canvas_sketch::Method::Outline, 2)));
        h.step(&json!({"widget": crate::i18n::tr("canvas.trace_ok")})).unwrap();
        h.frames(2);
        assert!(h.app.tree.canvas_panel.is_none());
        assert!(h.app.session.doc.find_feature("Canvas1 sketch").is_some());
    }
}
