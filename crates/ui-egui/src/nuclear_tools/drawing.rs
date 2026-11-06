//! The 2D Drawing window: a preview of the sheet `file.export_drawing` makes (front, top and
//! side views with hidden edges dashed, an isometric view, the overall dimensions and a title
//! block in the interface language), its options, and Save as PDF, SVG or DXF.

use egui::{Color32, FontId, Sense, Stroke, pos2, vec2};
use serde_json::{Value, json};

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

const SHEETS: [&str; 5] = ["auto", "A4", "A3", "A2", "A1"];
const SCALES: [&str; 9] = ["auto", "1:1", "1:2", "1:5", "1:10", "1:20", "2:1", "5:1", "10:1"];

pub struct Drawing {
    pub sheet: usize,
    pub scale: usize,
    pub third_angle: bool,
    pub hidden: bool,
    pub dimensions: bool,
    pub title: String,
    pub drawn: String,
    pub material: String,
    cache: Option<(u64, String, Result<Value, String>)>,
}

impl Drawing {
    pub(crate) fn new(app: &SolveApp) -> Drawing {
        Drawing {
            sheet: 0,
            scale: 0,
            third_angle: false,
            hidden: true,
            dimensions: true,
            title: app.session.doc.name.clone(),
            drawn: String::new(),
            material: String::new(),
            cache: None,
        }
    }

    pub(crate) fn params(&self) -> Value {
        let labels: serde_json::Map<String, Value> =
            ["title", "scale", "units", "sheet", "drawn", "material", "projection", "date", "first_angle", "third_angle"]
                .iter()
                .map(|k| ((*k).to_string(), json!(crate::i18n::tr(&format!("tools.drawing.label.{k}")))))
                .collect();
        let mut labels = Value::Object(labels);
        labels["date_value"] = json!(today());
        let mut p = json!({
            "projection": if self.third_angle { "third" } else { "first" },
            "hidden": if self.hidden { "dashed" } else { "omit" },
            "dimensions": self.dimensions,
            "title": self.title.chars().take(120).collect::<String>(),
            "drawn": self.drawn.chars().take(120).collect::<String>(),
            "material": self.material.chars().take(120).collect::<String>(),
            "labels": labels,
        });
        if self.sheet > 0 {
            p["sheet"] = json!(SHEETS[self.sheet.min(4)]);
        }
        if self.scale > 0 {
            p["scale"] = json!(SCALES[self.scale.min(8)]);
        }
        p
    }

    fn sheet(&mut self, app: &mut SolveApp) -> Result<Value, String> {
        let params = self.params();
        let key = params.to_string();
        let revision = app.session.revision;
        if let Some((r, k, v)) = &self.cache
            && *r == revision
            && *k == key
        {
            return v.clone();
        }
        let v = app.session.execute("file.export_drawing", &params).map_err(|e| e.to_string());
        self.cache = Some((revision, key, v.clone()));
        v
    }
}

/// Today's date, `YYYY-MM-DD` (UTC).
fn today() -> String {
    let secs = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = (secs / 86_400) as i64;
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The sheet drawn into `rect`: white paper, black lines, the texts.
fn paint_sheet(ui: &mut egui::Ui, sheet: &Value, width: f32) {
    let w = sheet["sheet"][0].as_f64().unwrap_or(297.0) as f32;
    let h = sheet["sheet"][1].as_f64().unwrap_or(210.0) as f32;
    let k = width / w.max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, h * k), Sense::hover());
    crate::scenario::publish_target("drawing:preview", rect);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, Color32::WHITE);
    let at = |x: f64, y: f64| pos2(rect.left() + x as f32 * k, rect.bottom() - y as f32 * k);
    let ink = Color32::from_gray(20);
    let thin = Color32::from_gray(90);
    for l in sheet["lines"].as_array().into_iter().flatten() {
        let (Some(x1), Some(y1), Some(x2), Some(y2)) = (l[0].as_f64(), l[1].as_f64(), l[2].as_f64(), l[3].as_f64()) else { continue };
        let (a, b) = (at(x1, y1), at(x2, y2));
        match l[4].as_str() {
            Some("hidden") => {
                painter.extend(egui::Shape::dashed_line(&[a, b], Stroke::new(0.6, thin), 3.0, 2.0));
            }
            Some("thin") => {
                painter.line_segment([a, b], Stroke::new(0.5, thin));
            }
            Some("frame") => {
                painter.line_segment([a, b], Stroke::new(1.2, ink));
            }
            _ => {
                painter.line_segment([a, b], Stroke::new(1.0, ink));
            }
        }
    }
    for t in sheet["texts"].as_array().into_iter().flatten() {
        let (Some(x), Some(y)) = (t["at"][0].as_f64(), t["at"][1].as_f64()) else { continue };
        let size = (t["size"].as_f64().unwrap_or(3.5) as f32 / 0.72 * k).max(5.0);
        let text = t["text"].as_str().unwrap_or_default();
        let angle = t["angle"].as_f64().unwrap_or(0.0) as f32;
        let galley = painter.layout_no_wrap(text.to_string(), FontId::proportional(size), ink);
        let centred = t["anchor"] == "middle";
        let p = at(x, y);
        let (sin, cos) = (-angle.to_radians()).sin_cos();
        // The text's baseline point; egui places a galley by its top-left corner.
        let dx = if centred { -galley.size().x / 2.0 } else { 0.0 };
        let dy = -galley.size().y * 0.8;
        let offset = vec2(dx * cos - dy * sin, dx * sin + dy * cos);
        let shape = egui::epaint::TextShape::new(p + offset, galley, ink).with_angle(-angle.to_radians());
        painter.add(shape);
    }
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.tools.drawing.take() else { return };
    let sheet = d.sheet(app);
    let t = Tokens::get();
    let mut save = None;
    let title = crate::i18n::tr("tools.drawing.title").to_string();
    let closed = ui_kit::Window::new(egui::Id::new("sc_drawing"), "export", &title).cards(2.6).show_body(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = t.space_6;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(t.form_card_width);
                let auto = crate::i18n::tr("tools.drawing.auto").to_string();
                let sheets: Vec<&str> = SHEETS.iter().enumerate().map(|(i, s)| if i == 0 { auto.as_str() } else { *s }).collect();
                let scales: Vec<&str> = SCALES.iter().enumerate().map(|(i, s)| if i == 0 { auto.as_str() } else { *s }).collect();
                ui_kit::choice_row(ui, crate::i18n::tr("tools.drawing.sheet"), "drawing_sheet", &mut d.sheet, &sheets);
                ui_kit::choice_row(ui, crate::i18n::tr("tools.drawing.scale"), "drawing_scale", &mut d.scale, &scales);
                let angles = [crate::i18n::tr("tools.drawing.label.first_angle"), crate::i18n::tr("tools.drawing.label.third_angle")];
                let mut angle = usize::from(d.third_angle);
                ui_kit::choice_row(ui, crate::i18n::tr("tools.drawing.label.projection"), "drawing_projection", &mut angle, &angles);
                d.third_angle = angle == 1;
                ui_kit::checkbox(ui, crate::i18n::tr("tools.drawing.hidden"), &mut d.hidden);
                ui_kit::checkbox(ui, crate::i18n::tr("tools.drawing.dimensions"), &mut d.dimensions);
                ui_kit::text_row(ui, crate::i18n::tr("tools.drawing.label.title"), &mut d.title, "");
                ui_kit::text_row(ui, crate::i18n::tr("tools.drawing.label.drawn"), &mut d.drawn, "");
                ui_kit::text_row(ui, crate::i18n::tr("tools.drawing.label.material"), &mut d.material, "");
                ui.add_space(t.space_8);
                for (label, ext) in [("tools.drawing.save_pdf", "pdf"), ("tools.drawing.save_svg", "svg"), ("tools.drawing.save_dxf", "dxf")] {
                    let b = ui_kit::icon_label_button(ui, crate::i18n::tr(label), "export", sheet.is_ok(), false);
                    crate::scenario::publish_handle(&format!("drawing:save:{ext}"), b.rect.center());
                    if b.clicked() {
                        save = Some(ext);
                    }
                }
            });
            ui.vertical(|ui| match &sheet {
                Ok(s) => {
                    let width = ui.available_width().max(200.0);
                    paint_sheet(ui, s, width);
                    let text = crate::i18n::format(
                        "tools.drawing.summary",
                        &[("sheet", s["sheet_name"].as_str().unwrap_or_default()), ("scale", s["scale"].as_str().unwrap_or_default())],
                    );
                    ui_kit::text(ui, &text, ui_kit::Text::Hint("drawing:summary"));
                }
                Err(e) => {
                    ui_kit::text(ui, &crate::i18n::tr_diagnostic(e), ui_kit::Text::Error("drawing:error"));
                }
            });
        });
    });
    if let Some(ext) = save {
        let name = format!("{}.{ext}", app.session.doc.name.replace(['/', '\\', ':'], "_"));
        app.pick_save_command(&name, &[ext], "file.export_drawing", d.params());
    }
    if !closed {
        app.tools.drawing = Some(d);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn today_is_a_date() {
        let d = super::today();
        assert_eq!(d.len(), 10, "{d}");
        assert!(d.starts_with("20"), "{d}");
    }
}
