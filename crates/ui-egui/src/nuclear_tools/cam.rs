//! The 2.5D Tool Path window: pick a flat face that faces up, choose pocket, profile or
//! engrave and the tool, and `cam.toolpath`'s path is traced over the view (cuts in the
//! accent colour, moves between them dim), with its levels, length and time; Save G-code writes
//! it for the machine.

use serde_json::{Value, json};
use solidcraft_engine::geom::Vec3;

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

const OPERATIONS: [&str; 3] = ["pocket", "profile", "engrave"];

pub struct Cam {
    pub face: Option<Vec3>,
    pub operation: usize,
    pub tool: f64,
    pub stepdown: f64,
    pub stepover: f64,
    pub feed: f64,
    pub spindle: f64,
    cache: Option<(u64, String, Result<Value, String>)>,
}

impl Cam {
    pub(crate) fn new(app: &SolveApp) -> Cam {
        Cam {
            face: super::selected_faces(app).first().copied(),
            operation: 0,
            tool: 6.0,
            stepdown: 2.0,
            stepover: 45.0,
            feed: 800.0,
            spindle: 12_000.0,
            cache: None,
        }
    }

    pub(crate) fn params(&self) -> Option<Value> {
        let f = self.face?;
        Some(json!({
            "face": [f.x, f.y, f.z],
            "operation": OPERATIONS[self.operation.min(2)],
            "tool_diameter": self.tool,
            "stepdown": self.stepdown,
            "stepover": self.stepover / 100.0,
            "feed": self.feed,
            "spindle": self.spindle,
        }))
    }

    fn path(&mut self, app: &mut SolveApp) -> Option<Result<Value, String>> {
        let params = self.params()?;
        let key = params.to_string();
        let revision = app.session.revision;
        if let Some((r, k, v)) = &self.cache
            && *r == revision
            && *k == key
        {
            return Some(v.clone());
        }
        let v = app.session.execute("cam.toolpath", &params).map_err(|e| e.to_string());
        self.cache = Some((revision, key, v.clone()));
        Some(v)
    }
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.tools.cam.take() else { return };
    // A face picked while the window is open is the one to machine.
    if let Some(f) = super::selected_faces(app).first().copied() {
        d.face = Some(f);
    }
    let path = d.path(app);
    let t = Tokens::get();
    let mut save = false;
    let title = crate::i18n::tr("tools.cam.title").to_string();
    let closed = ui_kit::Window::new(egui::Id::new("sc_cam"), "export", &title).cards(1.4).show_body(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = t.space_6;
        let face = if d.face.is_some() { crate::i18n::tr("tools.cam.face_picked") } else { crate::i18n::tr("tools.cam.pick_face") };
        ui_kit::text(ui, face, ui_kit::Text::Hint("cam:face"));
        let names: Vec<String> = OPERATIONS.iter().map(|o| crate::i18n::tr(&format!("tools.cam.op.{o}")).to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        ui_kit::segmented(ui, &mut d.operation, &names, Default::default());
        ui_kit::text(ui, crate::i18n::tr(&format!("tools.cam.op_hint.{}", OPERATIONS[d.operation.min(2)])), ui_kit::Text::Note("cam:op_hint"));
        ui_kit::row(ui, crate::i18n::tr("tools.cam.tool"), |ui| ui_kit::number_field(ui, &mut d.tool, 0.1..=50.0, 0.1, " mm"));
        ui_kit::row(ui, crate::i18n::tr("tools.cam.stepdown"), |ui| ui_kit::number_field(ui, &mut d.stepdown, 0.05..=50.0, 0.1, " mm"));
        ui_kit::row(ui, crate::i18n::tr("tools.cam.stepover"), |ui| ui_kit::number_field(ui, &mut d.stepover, 5.0..=95.0, 1.0, " %"));
        ui_kit::row(ui, crate::i18n::tr("tools.cam.feed"), |ui| ui_kit::number_field(ui, &mut d.feed, 1.0..=20_000.0, 10.0, " mm/min"));
        ui_kit::row(ui, crate::i18n::tr("tools.cam.spindle"), |ui| ui_kit::number_field(ui, &mut d.spindle, 0.0..=60_000.0, 100.0, " rpm"));
        ui.separator();
        match &path {
            None => {}
            Some(Err(e)) => {
                // The face picked is not a flat one facing up: say so in the user's language.
                let text =
                    if e.contains("faces straight up") { crate::i18n::tr("tools.cam.pick_face").to_string() } else { crate::i18n::tr_diagnostic(e) };
                ui_kit::text(ui, &text, ui_kit::Text::Error("cam:error"));
            }
            Some(Ok(r)) => {
                let text = crate::i18n::format(
                    "tools.cam.summary",
                    &[
                        ("levels", &r["levels"].as_u64().unwrap_or(0).to_string()),
                        ("length", &super::num(r["length_mm"].as_f64().unwrap_or(0.0) / 1000.0, 2)),
                        ("minutes", &super::num(r["minutes"].as_f64().unwrap_or(0.0), 1)),
                    ],
                );
                ui_kit::text(ui, &text, ui_kit::Text::Report("cam:summary", false));
                ui_kit::text(ui, crate::i18n::tr("tools.cam.check"), ui_kit::Text::Hint("cam:check"));
                let b = ui_kit::icon_label_button(ui, crate::i18n::tr("tools.cam.save"), "export", true, false);
                crate::scenario::publish_handle("cam:save", b.rect.center());
                save = b.clicked();
            }
        }
    });
    if save && let Some(params) = d.params() {
        let name = format!("{}.nc", app.session.doc.name.replace(['/', '\\', ':'], "_"));
        app.pick_save_command(&name, &["nc", "gcode", "ngc", "tap"], "cam.toolpath", params);
    }
    if !closed {
        app.tools.cam = Some(d);
    }
}

/// The path over the view: cuts in the accent colour, rapid moves thin and dim.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, to_screen: &impl Fn(Vec3) -> Option<egui::Pos2>) {
    let Some(d) = &app.tools.cam else { return };
    let Some((_, _, Ok(r))) = &d.cache else { return };
    let t = Tokens::get();
    let mut drawn = 0usize;
    for p in r["paths"].as_array().into_iter().flatten() {
        let cut = p["cut"].as_bool().unwrap_or(false);
        let pts: Vec<egui::Pos2> = p["points"].as_array().into_iter().flatten().filter_map(super::point).filter_map(to_screen).collect();
        drawn += pts.len();
        // A preview, not the file: a very long path is drawn in part.
        if drawn > 60_000 {
            break;
        }
        let stroke = if cut { egui::Stroke::new(1.5, t.accent) } else { egui::Stroke::new(1.0, t.text_dim) };
        if cut {
            painter.add(egui::Shape::line(pts, stroke));
        } else {
            painter.extend(egui::Shape::dashed_line(&pts, stroke, 4.0, 3.0));
        }
    }
}
