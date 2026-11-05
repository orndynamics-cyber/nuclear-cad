//! The Model Problems window: every feature that did not build, or built with a warning, in plain
//! words (what went wrong and what to do), the first one to fix marked, a Show button that rings
//! where the feature's picks are in the view, and the fixes `timeline.fix` can apply. A badge in
//! the view's top-left corner counts the problems and opens the window.

use egui::{FontId, Pos2, Rect, Sense, pos2, vec2};
use serde_json::json;
use solidcraft_engine::schema::problems::{Problem, ProblemKind};

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

#[derive(Default)]
pub struct ProblemsUi {
    pub open: bool,
    /// The feature shown in the view, and where its picks are.
    pub focus: Option<(u64, Vec<[f64; 3]>)>,
    /// The problems for the model at (document revision, results count).
    cache: Option<((u64, usize), Vec<Problem>)>,
}

/// The current model's problems (worked out again only when the model changed).
pub(crate) fn problems(app: &mut SolveApp) -> &[Problem] {
    let key = (app.session.revision, app.session.model.results.len());
    if app.problems.cache.as_ref().is_none_or(|(k, _)| *k != key) {
        let list = solidcraft_engine::model_problems(&app.session);
        app.problems.cache = Some((key, list));
    }
    app.problems.cache.as_ref().map(|(_, v)| v.as_slice()).unwrap_or_default()
}

fn kind_key(kind: ProblemKind) -> &'static str {
    match kind {
        ProblemKind::TooLarge => "too_large",
        ProblemKind::LostReference => "lost_reference",
        ProblemKind::MovedReference => "moved_reference",
        ProblemKind::NoEffect => "no_effect",
        ProblemKind::Thickness => "thickness",
        ProblemKind::Boolean => "boolean",
        ProblemKind::Other => "other",
    }
}

/// What the problem is, in a few words.
pub(crate) fn title(kind: ProblemKind) -> String {
    crate::i18n::tr(&format!("problems.kind.{}", kind_key(kind))).to_string()
}

/// What to do about it.
pub(crate) fn advice(kind: ProblemKind) -> String {
    crate::i18n::tr(&format!("problems.advice.{}", kind_key(kind))).to_string()
}

/// A fix's button label.
fn fix_label(app: &SolveApp, p: &Problem, fix: &str) -> String {
    match fix {
        "use_size" => {
            let size = p.size.map(|s| crate::prefs::show_mm(app, (s * 100.0).floor() / 100.0, 1)).unwrap_or_default();
            crate::i18n::format("problems.fix.use_size", &[("size", &size)])
        }
        "fit_reduce" => crate::i18n::tr("problems.fix.fit_reduce").to_string(),
        _ => crate::i18n::tr("problems.fix.suppress").to_string(),
    }
}

/// Open the window, showing feature `id` when it has a problem.
pub(crate) fn open(app: &mut SolveApp, id: Option<u64>) {
    app.problems.open = true;
    let rows = problems(app).len();
    if let Some(screen) = app.viewport.rect {
        cover(app, screen, rows);
    }
    if let Some(id) = id {
        show_feature(app, id);
    }
}

fn show_feature(app: &mut SolveApp, id: u64) {
    let points = problems(app).iter().find(|p| p.feature == id).map(|p| p.points.clone()).unwrap_or_default();
    // Frame the model and the picks together: a pick can sit where the model no longer is.
    let mut bounds = crate::viewport::view_bounds(app);
    let outside = points.iter().any(|p| {
        let v = solidcraft_engine::geom::Vec3::new(p[0], p[1], p[2]);
        bounds.is_empty()
            || v.x < bounds.min.x
            || v.y < bounds.min.y
            || v.z < bounds.min.z
            || v.x > bounds.max.x
            || v.y > bounds.max.y
            || v.z > bounds.max.z
    });
    if outside {
        for p in &points {
            bounds.add(solidcraft_engine::geom::Vec3::new(p[0], p[1], p[2]));
        }
        if !bounds.is_empty() {
            app.fit_bounds(bounds);
        }
    }
    app.problems.focus = Some((id, points));
    if let Ok(item) = serde_json::to_value(solidcraft_engine::Sel::Feature { id }) {
        let _ = app.run("select.set", json!({ "items": [item] }));
    }
}

const RIGHT_GAP: f32 = 24.0;
const TOP: f32 = 230.0;
const CARDS: f32 = 1.6;

/// Where the window starts: its right side beside the screen's right edge, below the ribbon.
/// Registered as a panel, so fitting the view (Show) keeps the model clear of it.
fn cover(app: &mut SolveApp, screen: Rect, rows: usize) {
    let t = Tokens::get();
    let width = t.form_card_width * CARDS;
    let height = (150.0 + 190.0 * rows.max(1) as f32).min(screen.height());
    let rect = Rect::from_min_size(pos2(screen.right() - RIGHT_GAP - width, screen.top() + TOP), vec2(width, height));
    crate::shell::register_panel(app, "problems", Some(rect), None);
}

enum Action {
    Show(u64),
    Edit(u64),
    Fix(u64, String),
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    if !app.problems.open {
        crate::shell::register_panel(app, "problems", None, None);
        return;
    }
    let list: Vec<Problem> = problems(app).to_vec();
    let mut action = None;
    let t = Tokens::get();
    let (closed, done) = ui_kit::Window::new(egui::Id::new("sc_model_problems"), "inspect", crate::i18n::tr("problems.title"))
        .cards(CARDS)
        // Beside the model, not over it: Show rings what the feature refers to.
        .placed(egui::Align2::RIGHT_TOP, pos2(ctx.content_rect().right() - RIGHT_GAP, ctx.content_rect().top() + TOP))
        .actions("", crate::i18n::tr("ui.close"), None)
        .show(ctx, true, |ui| {
            ui.spacing_mut().item_spacing.y = t.space_10;
            if list.is_empty() {
                ui_kit::empty_box(ui, "none", crate::i18n::tr("problems.none"));
                return;
            }
            ui_kit::text(ui, crate::i18n::tr("problems.intro"), ui_kit::Text::Hint("intro"));
            ui_kit::report_list(ui, "problems", t.control_height * 14.0, |ui| {
                let last = list.len().saturating_sub(1);
                for (index, p) in list.iter().enumerate() {
                    ui.push_id(p.feature, |ui| {
                        ui.spacing_mut().item_spacing.y = t.space_6;
                        ui.add_space(t.space_10);
                        let state = crate::i18n::tr(if p.severity == "error" { "problems.error" } else { "problems.warning" });
                        let mut heading = format!("{}  ·  {}", p.name, state);
                        if p.first {
                            heading = format!("{heading}  ·  {}", crate::i18n::tr("problems.start_here"));
                        }
                        let key = format!("problem:{}", p.feature);
                        ui_kit::text(ui, &heading, ui_kit::Text::Heading(&key));
                        ui_kit::text(ui, &title(p.kind), ui_kit::Text::Report(&format!("{key}:title"), p.severity == "error"));
                        ui_kit::text(ui, &advice(p.kind), ui_kit::Text::Note(&format!("{key}:advice")));
                        ui_kit::text(ui, &crate::i18n::tr_diagnostic(&p.message), ui_kit::Text::MonoNote(&format!("{key}:message")));
                        ui.horizontal_wrapped(|ui| {
                            let shown = ui_kit::icon_label_button(ui, crate::i18n::tr("problems.show"), "inspect", true, false);
                            crate::scenario::publish_handle(&format!("{key}:show"), shown.rect.center());
                            if shown.clicked() {
                                action = Some(Action::Show(p.feature));
                            }
                            for fix in &p.fixes {
                                let label = fix_label(app, p, &fix.id);
                                let b = ui_kit::icon_label_button(ui, &label, if fix.id == "suppress" { "suppress" } else { "edit" }, true, false);
                                crate::scenario::publish_handle(&format!("{key}:fix:{}", fix.id), b.rect.center());
                                if b.clicked() {
                                    action = Some(Action::Fix(p.feature, fix.id.clone()));
                                }
                            }
                            let edit = ui_kit::icon_label_button(ui, crate::i18n::tr("problems.edit"), "edit", true, false);
                            crate::scenario::publish_handle(&format!("{key}:edit"), edit.rect.center());
                            if edit.clicked() {
                                action = Some(Action::Edit(p.feature));
                            }
                        });
                        ui.add_space(t.space_6);
                        if index != last {
                            ui_kit::report_divider(ui, &format!("end:{}", p.feature));
                        }
                    });
                }
            });
        });
    match action {
        Some(Action::Show(id)) => show_feature(app, id),
        Some(Action::Edit(id)) => {
            app.problems.open = false;
            app.problems.focus = None;
            app.edit_feature(id);
        }
        Some(Action::Fix(id, fix)) => {
            if let Err(e) = app.run_heavy("timeline.fix", json!({"feature": id, "fix": fix})) {
                app.set_status(e, true);
            }
            app.problems.focus = None;
        }
        None => {}
    }
    if closed || !matches!(done, ui_kit::Action::None) {
        app.problems.open = false;
        app.problems.focus = None;
    }
    if app.problems.open {
        let rows = problems(app).len();
        cover(app, ctx.content_rect(), rows);
    } else {
        crate::shell::register_panel(app, "problems", None, None);
    }
}

/// The badge in the view's top-left corner: how many problems the model has; a click opens the
/// window. Nothing when there are none.
pub(crate) fn paint_badge(app: &mut SolveApp, ui: &egui::Ui, painter: &egui::Painter, view: Rect) {
    let (errors, warnings) = {
        let list = problems(app);
        let errors = list.iter().filter(|p| p.severity == "error").count();
        (errors, list.len() - errors)
    };
    // An open sketch shows its own state in this corner.
    if errors + warnings == 0 || app.session.active_sketch.is_some() {
        return;
    }
    let t = Tokens::get();
    let text = match (errors, warnings) {
        (1, 0) => crate::i18n::tr("problems.badge_one").to_string(),
        (e, 0) => crate::i18n::format("problems.badge", &[("count", &e.to_string())]),
        (0, w) => crate::i18n::format("problems.badge_warnings", &[("count", &w.to_string())]),
        (e, w) => crate::i18n::format("problems.badge_both", &[("count", &e.to_string()), ("warnings", &w.to_string())]),
    };
    let colour = if errors > 0 { t.error } else { t.warning };
    let font = FontId::proportional(t.font_caption);
    let galley = painter.layout_no_wrap(text, font, t.text);
    let dot = 8.0;
    let size = vec2(galley.size().x + dot + 3.0 * t.space_8, galley.size().y + t.space_8);
    let mut rect = Rect::from_min_size(pos2(view.left() + 12.0, view.top() + 12.0), size);
    // Right of any pane over the view's left side (the Browser, a dialog).
    let panes = crate::shell::covered_rects(app);
    for _ in 0..panes.len().min(8) {
        let Some(pane) = panes.iter().find(|p| p.is_finite() && p.is_positive() && p.intersects(rect)) else { break };
        rect = rect.translate(vec2(pane.right() + 12.0 - rect.left(), 0.0));
    }
    if !(rect.is_finite() && view.contains_rect(rect)) {
        return;
    }
    let response = ui.interact(rect, egui::Id::new("sc_problems_badge"), Sense::click()).on_hover_text(crate::i18n::tr("problems.badge_tip"));
    let fill = if response.hovered() { t.hover } else { t.overlay };
    painter.rect(rect, t.radius_sm, fill, t.control_border_stroke(colour), egui::StrokeKind::Inside);
    painter.circle_filled(pos2(rect.left() + t.space_8 + dot / 2.0, rect.center().y), dot / 2.0, colour);
    painter.galley(pos2(rect.left() + t.space_8 * 2.0 + dot, rect.center().y - galley.size().y / 2.0), galley, t.text);
    crate::scenario::publish_target("viewport:problems_badge", rect);
    if response.clicked() {
        let first = problems(app).first().map(|p| p.feature);
        open(app, first);
    }
}

/// Rings where the shown feature's picks are, the first labelled "was here".
pub(crate) fn paint_focus(app: &SolveApp, painter: &egui::Painter, to_screen: impl Fn(solidcraft_engine::geom::Vec3) -> Option<Pos2>) {
    let Some((_, points)) = &app.problems.focus else { return };
    let t = Tokens::get();
    let screen: Vec<Pos2> = points.iter().filter_map(|p| to_screen(solidcraft_engine::geom::Vec3::new(p[0], p[1], p[2]))).collect();
    for s in &screen {
        painter.circle_stroke(*s, 15.0, egui::Stroke::new(5.0, t.overlay));
        painter.circle_stroke(*s, 15.0, egui::Stroke::new(3.0, t.error));
        painter.circle_filled(*s, 4.0, t.error);
    }
    if let Some(s) = screen.first() {
        let galley = painter.layout_no_wrap(crate::i18n::tr("problems.here").to_string(), FontId::proportional(t.font_label), t.text);
        // Up and to the left: the window sits on the right.
        let at = *s - vec2(20.0 + galley.size().x, 20.0 + galley.size().y);
        let back = Rect::from_min_size(at, galley.size()).expand2(vec2(t.space_6, t.space_3));
        painter.rect(back, t.radius_sm, t.overlay, egui::Stroke::new(1.5, t.error), egui::StrokeKind::Inside);
        painter.galley(at, galley, t.text);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::scenario::Harness;
    use crate::test_support::click;

    /// A 40 x 20 x 10 block with a 3 mm fillet on a top edge, then made 2 mm thick: the fillet no
    /// longer fits.
    fn failing() -> (Harness, u64) {
        let mut h = Harness::new();
        h.app.run("solid.box", json!({"length": 40, "width": 20, "height": 10})).unwrap();
        let f = h.app.run("solid.fillet", json!({"edges": [[20, 0, 10]], "radius": 3})).unwrap();
        h.app.run("timeline.edit", json!({"feature": "Box1", "set": {"height": "2 mm"}})).unwrap();
        h.frames(3);
        (h, f["feature"].as_u64().unwrap())
    }

    #[test]
    fn no_badge_without_problems() {
        let mut h = Harness::new();
        h.app.run("solid.box", json!({"length": 10, "width": 10, "height": 10})).unwrap();
        h.frames(3);
        assert!(super::problems(&mut h.app).is_empty());
    }

    /// The window opens on the problem (as the badge's click does: the headless harness draws no
    /// view overlays), Show rings its edge, and the size fix builds the fillet.
    #[test]
    fn the_window_explains_and_the_size_fix_builds_the_fillet() {
        let (mut h, id) = failing();
        super::open(&mut h.app, Some(id));
        h.frames(2);
        assert!(h.app.problems.open);
        assert_eq!(h.app.problems.focus.as_ref().map(|(f, p)| (*f, p.len())), Some((id, 1)));
        let shown = h.widget(crate::i18n::tr("problems.kind.too_large"));
        assert!(shown.is_some(), "the window says what the problem is");
        click(&mut h, &format!("problem:{id}:fix:use_size"));
        h.frames(3);
        assert!(h.app.session.model.result(id).is_some_and(|r| r.error.is_none()), "the fillet builds");
        assert!(super::problems(&mut h.app).is_empty());
        // Undo puts the problem back.
        h.app.run("edit.undo", json!({})).unwrap();
        assert_eq!(super::problems(&mut h.app).len(), 1);
    }

    /// Edit closes the window and opens the feature's dialog.
    #[test]
    fn edit_opens_the_feature() {
        let (mut h, id) = failing();
        super::open(&mut h.app, Some(id));
        h.frames(2);
        click(&mut h, &format!("problem:{id}:edit"));
        assert!(!h.app.problems.open);
        assert!(h.app.problems.focus.is_none());
    }
}
