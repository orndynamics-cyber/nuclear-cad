//! First steps and reassurance (R2, R3, R4, R9):
//! - the Getting Started card: five first steps (sketch, rectangle, extrude, round the edges,
//!   save), each with a Show Me button that starts its command. It opens once on the desktop
//!   app's first design and does not come back once finished or skipped
//!   (`Prefs::tour_done`); `view.getting_started` opens it again;
//! - the Start page's promises: works offline with the files on this computer, free with no
//!   subscription, exports without limits;
//! - how long ago the design was saved, or that it has unsaved changes.

use serde_json::json;

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

/// The steps (as `view.getting_started` lists them): their key and command.
const STEPS: [(&str, &str); 5] = [
    ("sketch", "sketch.create"),
    ("rectangle", "sketch.rectangle.two_point"),
    ("extrude", "solid.extrude"),
    ("fillet", "solid.fillet"),
    ("save", "file.save"),
];

#[derive(Default)]
pub struct Start {
    /// The card is open.
    pub open: bool,
    /// The steps whose Show Me was pressed.
    pub done: [bool; 5],
    /// The host asked for the card on the first design (the desktop app's normal launch; tests
    /// and automation runs never do).
    pub armed: bool,
    /// When the design was last seen saved (ms), and the document it was.
    saved: Option<(String, f64)>,
    /// The design had unsaved changes last frame.
    was_dirty: bool,
}

/// The desktop app's normal launch: the card opens on the first design, if never finished.
pub fn arm(app: &mut SolveApp) {
    app.tools.start.armed = !app.preferences.tour_done;
}

fn finish(app: &mut SolveApp) {
    app.tools.start.open = false;
    app.tools.start.armed = false;
    if !app.preferences.tour_done {
        let _ = crate::prefs::control(app, &json!({"tour_done": true}));
    }
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    track_saved(app);
    if app.tools.start.armed && !app.home.open {
        app.tools.start.armed = false;
        app.tools.start.open = true;
    }
    if !app.tools.start.open || app.home.open {
        return;
    }
    let t = Tokens::get();
    let mut run = None;
    let mut skip = false;
    let title = crate::i18n::tr("tools.start.title").to_string();
    let closed = ui_kit::Window::new(egui::Id::new("sc_getting_started"), "play", &title)
        .cards(1.2)
        .placed(egui::Align2::LEFT_BOTTOM, egui::pos2(ctx.content_rect().left() + 24.0, ctx.content_rect().bottom() - 140.0))
        .show_body(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = t.space_6;
            ui_kit::text(ui, crate::i18n::tr("tools.start.intro"), ui_kit::Text::Hint("start:intro"));
            for (i, (key, command)) in STEPS.iter().enumerate() {
                let done = app.tools.start.done[i];
                let text = format!("{} {}. {}", if done { "✓" } else { "○" }, i + 1, crate::i18n::tr(&format!("tools.start.step.{key}")));
                ui_kit::text(ui, &text, ui_kit::Text::Report(&format!("start:{key}"), false));
                ui_kit::text(ui, crate::i18n::tr(&format!("tools.start.how.{key}")), ui_kit::Text::Note(&format!("start:{key}:how")));
                let b = ui_kit::icon_label_button(ui, crate::i18n::tr("tools.start.show_me"), "play", true, false);
                crate::scenario::publish_handle(&format!("start:{key}:go"), b.rect.center());
                if b.clicked() {
                    run = Some((i, *command));
                }
            }
            ui.add_space(t.space_6);
            ui_kit::text(ui, crate::i18n::tr("tools.start.search"), ui_kit::Text::Hint("start:search"));
            let all_done = app.tools.start.done.iter().all(|d| *d);
            let b = ui_kit::button(ui, crate::i18n::tr(if all_done { "tools.start.finish" } else { "tools.start.skip" }), ui_kit::Button::Normal);
            crate::scenario::publish_handle("start:skip", b.rect.center());
            skip = b.clicked();
        });
    if let Some((i, command)) = run {
        app.tools.start.done[i] = true;
        app.start(command);
    }
    if skip || closed {
        finish(app);
    }
}

/// Remember when the design was last seen saved.
fn track_saved(app: &mut SolveApp) {
    let Some(path) = app.session.path.clone() else {
        app.tools.start.saved = None;
        return;
    };
    let dirty = app.session.is_dirty();
    let same = app.tools.start.saved.as_ref().is_some_and(|(p, _)| *p == path);
    if !dirty && !same {
        app.tools.start.saved = Some((path, crate::now_ms()));
    } else if dirty && !same {
        app.tools.start.saved = None;
    }
    if !dirty
        && let Some((_, at)) = &mut app.tools.start.saved
        && app.tools.start.was_dirty
    {
        *at = crate::now_ms();
    }
    app.tools.start.was_dirty = dirty;
}

/// "Saved 2 min ago", "Unsaved changes" or "Not saved yet" for the design in front.
pub(crate) fn saved_text(app: &SolveApp) -> Option<(String, bool)> {
    if crate::documents::active_is_blank(app) {
        return None;
    }
    if app.session.path.is_none() {
        return Some((crate::i18n::tr("tools.saved.never").to_string(), true));
    }
    if app.session.is_dirty() {
        return Some((crate::i18n::tr("tools.saved.unsaved").to_string(), true));
    }
    let at = app.tools.start.saved.as_ref().map(|(_, at)| *at)?;
    let minutes = ((crate::now_ms() - at) / 60_000.0).floor().max(0.0) as u64;
    Some((
        if minutes == 0 {
            crate::i18n::tr("tools.saved.now").to_string()
        } else {
            crate::i18n::format("tools.saved.ago", &[("minutes", &minutes.to_string())])
        },
        false,
    ))
}

/// The Start page's three promises, as a row of small notes.
pub(crate) fn promises(ui: &mut egui::Ui) {
    let t = Tokens::get();
    ui.horizontal_wrapped(|ui| {
        for key in ["offline", "free", "export"] {
            let text = format!("●  {}", crate::i18n::tr(&format!("tools.promise.{key}")));
            let galley = ui.painter().layout_no_wrap(text.clone(), egui::FontId::proportional(t.font_label), t.text_dim);
            let (rect, response) = ui.allocate_exact_size(galley.size() + egui::vec2(t.space_12, t.space_4 * 2.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, t.radius_sm, t.hover);
            ui.painter().galley(rect.min + egui::vec2(t.space_6, t.space_4), galley, t.text_dim);
            response.on_hover_text(crate::i18n::tr(&format!("tools.promise.{key}_tip")));
            crate::scenario::publish_target(&format!("home:promise:{key}"), rect);
            ui.add_space(t.space_6);
        }
    });
}
