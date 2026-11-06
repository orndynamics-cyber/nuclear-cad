//! The 3D Print Check window: `inspect.print_check`'s report on the visible bodies (fits the
//! printer, closed, overhangs, thin walls, best orientation) with what to do, the overhangs
//! shaded by Draft Analysis along the build direction, and the thin places ringed in the view.

use serde_json::{Value, json};

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

/// Build directions offered, with their labels' keys.
const DIRECTIONS: [([f64; 3], &str); 6] = [
    ([0.0, 0.0, 1.0], "tools.print.up_z"),
    ([0.0, 0.0, -1.0], "tools.print.up_minus_z"),
    ([1.0, 0.0, 0.0], "tools.print.up_x"),
    ([-1.0, 0.0, 0.0], "tools.print.up_minus_x"),
    ([0.0, 1.0, 0.0], "tools.print.up_y"),
    ([0.0, -1.0, 0.0], "tools.print.up_minus_y"),
];

pub struct PrintCheck {
    pub direction: usize,
    pub angle: f64,
    pub min_wall: f64,
    pub volume: [f64; 3],
    pub show_overhangs: bool,
    pub show_thin: bool,
    /// The report for (revision, settings).
    cache: Option<(u64, String, Result<Value, String>)>,
}

impl Default for PrintCheck {
    fn default() -> Self {
        PrintCheck { direction: 0, angle: 45.0, min_wall: 0.8, volume: [220.0, 220.0, 250.0], show_overhangs: false, show_thin: true, cache: None }
    }
}

impl PrintCheck {
    fn params(&self) -> Value {
        json!({"up": DIRECTIONS[self.direction.min(5)].0, "overhang_angle": self.angle, "min_wall": self.min_wall, "build_volume": self.volume})
    }

    /// The report for the design and settings as they are now.
    pub(crate) fn report(&mut self, app: &mut SolveApp) -> Result<Value, String> {
        let key = self.params().to_string();
        let revision = app.session.revision;
        if let Some((r, k, v)) = &self.cache
            && *r == revision
            && *k == key
        {
            return v.clone();
        }
        let v = app.session.execute("inspect.print_check", &self.params()).map_err(|e| e.to_string());
        self.cache = Some((revision, key, v.clone()));
        v
    }
}

fn mark(ok: bool) -> &'static str {
    if ok { "✓" } else { "⚠" }
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.tools.print.take() else { return };
    let report = d.report(app);
    let t = Tokens::get();
    let mut overhangs = None;
    let mut slicer = false;
    let mut turn = None;
    let title = crate::i18n::tr("tools.print.title").to_string();
    let closed = ui_kit::Window::new(egui::Id::new("sc_print_check"), "draft_analysis", &title).cards(1.6).show_body(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = t.space_6;
        let names: Vec<String> = DIRECTIONS.iter().map(|(_, k)| crate::i18n::tr(k).to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        ui_kit::choice_row(ui, crate::i18n::tr("tools.print.direction"), "print_direction", &mut d.direction, &names);
        ui_kit::row(ui, crate::i18n::tr("tools.print.angle"), |ui| ui_kit::number_field(ui, &mut d.angle, 10.0..=80.0, 1.0, "°"));
        ui_kit::row(ui, crate::i18n::tr("tools.print.min_wall"), |ui| ui_kit::number_field(ui, &mut d.min_wall, 0.05..=20.0, 0.05, " mm"));
        ui_kit::row(ui, crate::i18n::tr("tools.print.volume"), |ui| ui_kit::vector3_field(ui, &mut d.volume, 1.0..=10_000.0, ""));
        ui.separator();
        match &report {
            Err(e) => {
                ui_kit::text(ui, &crate::i18n::tr_diagnostic(e), ui_kit::Text::Error("print:error"));
            }
            Ok(r) => {
                let size: Vec<f64> = r["size_mm"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
                let size = size.iter().map(|v| super::num(*v, 1)).collect::<Vec<_>>().join(" × ");
                let fits = r["fits"].as_bool().unwrap_or(false);
                let closed_ok = r["closed"].as_bool().unwrap_or(false);
                let over = r["overhang_mm2"].as_f64().unwrap_or(0.0);
                let thin = r["thin_count"].as_u64().unwrap_or(0);
                let thinnest = r["thinnest_mm"].as_f64();
                let lines = [
                    (
                        "print:fits",
                        fits,
                        crate::i18n::format(if fits { "tools.print.fits" } else { "tools.print.too_big" }, &[("size", &format!("{size} mm"))]),
                    ),
                    ("print:closed", closed_ok, crate::i18n::tr(if closed_ok { "tools.print.closed" } else { "tools.print.open" }).to_string()),
                    (
                        "print:overhang",
                        over <= 1.0,
                        if over <= 1.0 {
                            crate::i18n::tr("tools.print.no_overhang").to_string()
                        } else {
                            crate::i18n::format(
                                "tools.print.overhang",
                                &[
                                    ("area", &super::num(over / 100.0, 1)),
                                    ("share", &format!("{:.0}", r["overhang_share"].as_f64().unwrap_or(0.0) * 100.0)),
                                ],
                            )
                        },
                    ),
                    (
                        "print:walls",
                        thin == 0,
                        match thinnest {
                            Some(w) if thin > 0 => crate::i18n::format(
                                "tools.print.thin",
                                &[("count", &thin.to_string()), ("min", &super::num(d.min_wall, 2)), ("thinnest", &super::num(w, 2))],
                            ),
                            Some(w) => crate::i18n::format("tools.print.walls_ok", &[("thinnest", &super::num(w, 2))]),
                            None => crate::i18n::tr("tools.print.walls_unknown").to_string(),
                        },
                    ),
                ];
                for (key, ok, text) in lines {
                    ui_kit::text(ui, &format!("{}  {text}", mark(ok)), ui_kit::Text::Report(key, !ok));
                }
                // The best flat-down orientation, when it beats this one.
                if let Some(best) = r["orientations"].as_array().and_then(|o| o.first()) {
                    let best_area = best["overhang_mm2"].as_f64().unwrap_or(0.0);
                    let up: Vec<f64> = best["up"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
                    let index = DIRECTIONS.iter().position(|(d, _)| d.iter().zip(&up).all(|(a, b)| (a - b).abs() < 1e-9));
                    if let Some(index) = index.filter(|i| *i != d.direction && best_area < over * 0.75) {
                        let text = crate::i18n::format(
                            "tools.print.better",
                            &[("direction", crate::i18n::tr(DIRECTIONS[index].1)), ("area", &super::num(best_area / 100.0, 1))],
                        );
                        ui_kit::text(ui, &text, ui_kit::Text::Note("print:better"));
                        let b = ui_kit::icon_label_button(ui, crate::i18n::tr("tools.print.use_direction"), "inspect", true, false);
                        crate::scenario::publish_handle("print:use_direction", b.rect.center());
                        if b.clicked() {
                            turn = Some(index);
                        }
                    }
                }
                for advice in r["advice"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    ui_kit::text(ui, crate::i18n::tr(&format!("tools.print.advice.{advice}")), ui_kit::Text::Hint(&format!("print:advice:{advice}")));
                }
                ui.horizontal_wrapped(|ui| {
                    let mut shown = d.show_overhangs;
                    if ui_kit::checkbox(ui, crate::i18n::tr("tools.print.show_overhangs"), &mut shown).changed() {
                        overhangs = Some(shown);
                    }
                    ui_kit::checkbox(ui, crate::i18n::tr("tools.print.show_thin"), &mut d.show_thin);
                });
                let send = ui_kit::icon_label_button(ui, crate::i18n::tr("tools.print.send"), "export", true, false);
                crate::scenario::publish_handle("print:send", send.rect.center());
                slicer = send.clicked();
            }
        }
    });
    if let Some(index) = turn {
        d.direction = index;
        if d.show_overhangs {
            overhangs = Some(true);
        }
    }
    if let Some(on) = overhangs {
        d.show_overhangs = on;
        let params = if on { json!({"pull": DIRECTIONS[d.direction.min(5)].0, "angle": d.angle}) } else { json!({"clear": true}) };
        if let Err(e) = app.run("inspect.draft", params) {
            app.set_status(e, true);
        }
    }
    if slicer {
        app.start("file.send_to_slicer");
    }
    if closed {
        if d.show_overhangs {
            let _ = app.run("inspect.draft", json!({"clear": true}));
        }
    } else {
        app.tools.print = Some(d);
    }
}

/// The thin places, ringed.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, to_screen: &impl Fn(solidcraft_engine::geom::Vec3) -> Option<egui::Pos2>) {
    let Some(d) = &app.tools.print else { return };
    if !d.show_thin {
        return;
    }
    let Some((_, _, Ok(r))) = &d.cache else { return };
    let t = Tokens::get();
    for p in r["thin_points"].as_array().into_iter().flatten().filter_map(super::point) {
        if let Some(s) = to_screen(p) {
            super::ring(painter, s, t.error);
        }
    }
}
