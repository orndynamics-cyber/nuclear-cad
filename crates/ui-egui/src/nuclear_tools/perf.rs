//! The What Is Slow window: how long each feature took the last time the model was built,
//! slowest first with its share of the whole, a click selecting it in the History; and the
//! light display, which draws the part with the coarse display mesh while it is heavy (the
//! exported geometry is unchanged) and puts the earlier quality back when turned off.

use serde_json::{Value, json};

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

#[derive(Default)]
pub struct Perf {
    cache: Option<(u64, usize, Value)>,
}

/// The display quality the light display replaced, while it is on.
pub(crate) fn light_on(app: &SolveApp) -> bool {
    app.preferences.display_quality == "coarse"
}

pub(crate) fn set_light(app: &mut SolveApp, on: bool) {
    let target = if on {
        app.tools.light_previous = Some(app.preferences.display_quality.clone());
        "coarse".to_string()
    } else {
        app.tools.light_previous.take().filter(|q| q != "coarse").unwrap_or_else(|| "normal".to_string())
    };
    if let Err(e) = crate::prefs::control(app, &json!({"display_quality": target})) {
        app.set_status(e, true);
    }
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.tools.perf.take() else { return };
    let key = (app.session.revision, app.session.model.results.len());
    if d.cache.as_ref().is_none_or(|(r, n, _)| (*r, *n) != key) {
        let v = app.session.execute("timeline.timings", &json!({"limit": 15})).unwrap_or_else(|_| json!({"features": [], "total_ms": 0}));
        d.cache = Some((key.0, key.1, v));
    }
    let v = d.cache.as_ref().map(|c| c.2.clone()).unwrap_or_default();
    let t = Tokens::get();
    let mut pick = None;
    let mut light = None;
    let title = crate::i18n::tr("tools.perf.title").to_string();
    let closed = ui_kit::Window::new(egui::Id::new("sc_perf"), "inspect", &title).cards(1.4).show_body(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = t.space_6;
        let total = v["total_ms"].as_f64().unwrap_or(0.0);
        let text = crate::i18n::format(
            "tools.perf.total",
            &[("seconds", &super::num(total / 1000.0, 2)), ("count", &v["count"].as_u64().unwrap_or(0).to_string())],
        );
        ui_kit::text(ui, &text, ui_kit::Text::Report("perf:total", false));
        let rows = v["features"].as_array().cloned().unwrap_or_default();
        if rows.is_empty() {
            ui_kit::empty_box(ui, "perf:none", crate::i18n::tr("tools.perf.none"));
        }
        let width = ui.available_width();
        for row in &rows {
            let name = row["name"].as_str().unwrap_or_default();
            let ms = row["ms"].as_f64().unwrap_or(0.0);
            let share = row["share"].as_f64().unwrap_or(0.0);
            let label = format!("{}   {} ms   {:.0}%", crate::i18n::tr_name(name), super::num(ms, if ms < 10.0 { 1 } else { 0 }), share * 100.0);
            let r = ui_kit::list_picker(ui, &format!("perf:{name}"), &label, false);
            // A bar under the row, as long as the feature's share.
            let bar = egui::Rect::from_min_size(egui::pos2(r.rect.left(), r.rect.bottom() - 2.0), egui::vec2((width * share as f32).max(1.0), 2.0));
            ui.painter().rect_filled(bar, 0.0, if share > 0.3 { t.warning } else { t.accent });
            if r.clicked() {
                pick = row["feature"].as_u64();
            }
        }
        ui.separator();
        let mut on = light_on(app);
        if ui_kit::checkbox(ui, crate::i18n::tr("tools.perf.light"), &mut on).changed() {
            light = Some(on);
        }
        ui_kit::text(ui, crate::i18n::tr("tools.perf.light_hint"), ui_kit::Text::Hint("perf:light_hint"));
        ui_kit::text(ui, crate::i18n::tr("tools.perf.cancel_hint"), ui_kit::Text::Hint("perf:cancel_hint"));
    });
    if let Some(id) = pick
        && let Ok(item) = serde_json::to_value(solidcraft_engine::Sel::Feature { id })
    {
        let _ = app.run("select.set", json!({"items": [item]}));
    }
    if let Some(on) = light {
        set_light(app, on);
    }
    if !closed {
        app.tools.perf = Some(d);
    }
}
