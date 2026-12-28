//! Floating tool tips (Nuclear): while a tool is open, a small card in the view's bottom-left
//! corner says how to use it, gives a tip, says how to avoid the problems people usually meet
//! with it, and where the tool stops. The toasts keep the bottom-right corner.
//!
//! - The text lives in `assets/tips/<language>.json`, one entry per command id with four pages
//!   (how to use, tip, avoid problems, limits). A key ending in `.*` covers every command under
//!   it that has no entry of its own (`sketch.rectangle.*`), and `_sketch` is the card of an open
//!   sketch with no tool running. A language without an entry falls back to English.
//! - The card opens unfolded the first [`OPEN_UNTIL`] times a tool is used, then starts folded
//!   to its title row, one click from the text. Folding it by hand folds it from then on.
//!   Closing it hides it until the tool is opened again; Settings › Interface › Show tool tips
//!   turns the cards off (preference `tool_tips`, on by default).
//! - The card never takes the keyboard and never blocks a pick outside itself.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit::{Container, Surface};

/// Message ids of the four pages' headings, in page order.
pub(crate) const PAGES: [&str; 4] = ["tool_tips.how", "tool_tips.tip", "tool_tips.avoid", "tool_tips.limit"];
/// The card opens unfolded this many times for each tool, then starts folded.
pub(crate) const OPEN_UNTIL: u32 = 5;
/// The card's text width in points: narrow enough not to cover the model.
const TEXT_WIDTH: f32 = 290.0;
/// The key of an open sketch with no tool running.
pub(crate) const SKETCH: &str = "_sketch";

/// The languages that have their own tips, English first.
pub(crate) const LANGUAGES: &[(&str, &str)] = &[
    ("en", include_str!("../../../assets/tips/en.json")),
    ("pt-BR", include_str!("../../../assets/tips/pt-BR.json")),
    ("ru", include_str!("../../../assets/tips/ru.json")),
];

/// Commands that open the same window as another and share its tips.
const SAME_AS: &[(&str, &str)] = &[("parts.insert", "parts.fastener"), ("sketch.spline.control_point_5", "sketch.spline.*")];

/// One language's tips: command id (or `prefix.*`) to the four pages.
pub(crate) type Table = BTreeMap<String, [String; 4]>;

/// Every language's table, read once. A table that does not read is empty (the tests check
/// that each one reads), so a broken file shows no tips instead of failing.
pub(crate) fn tables() -> &'static [(&'static str, Table)] {
    static TABLES: OnceLock<Vec<(&'static str, Table)>> = OnceLock::new();
    TABLES.get_or_init(|| LANGUAGES.iter().map(|(id, text)| (*id, serde_json::from_str(text).unwrap_or_default())).collect())
}

/// The key in `table` that covers `id`: its own entry, else the nearest `prefix.*` above it.
pub(crate) fn key_in(table: &Table, id: &str) -> Option<String> {
    let id = SAME_AS.iter().find(|(from, _)| *from == id).map_or(id, |(_, to)| to);
    if table.contains_key(id) {
        return Some(id.to_string());
    }
    let mut rest = id.trim_end_matches(".*");
    while let Some((head, _)) = rest.rsplit_once('.') {
        let key = format!("{head}.*");
        if table.contains_key(&key) {
            return Some(key);
        }
        rest = head;
    }
    None
}

/// The tips for `id` in `language` (English where that language has none).
pub(crate) fn tips(language: &str, id: &str) -> Option<&'static [String; 4]> {
    let tables = tables();
    let find = |lang: &str| tables.iter().find(|(l, _)| *l == lang).and_then(|(_, table)| key_in(table, id).and_then(|key| table.get(&key)));
    find(language).or_else(|| find("en"))
}

/// The tool in use now, by command id: the open dialog's, else the sketch tool's, else one of
/// Nuclear's tool windows, else [`SKETCH`] while a sketch is open. None on Home.
pub(crate) fn current(app: &SolveApp) -> Option<String> {
    if app.home.open {
        return None;
    }
    if let Some(d) = &app.dialog {
        return d.command().filter(|c| !c.is_empty()).map(str::to_string);
    }
    if let Some(t) = &app.tool {
        return Some(t.cmd.to_string());
    }
    let tools = &app.tools;
    let window = [
        (tools.print.is_some(), "inspect.print_check"),
        (tools.drawing.is_some(), "file.export_drawing"),
        (tools.cam.is_some(), "cam.toolpath"),
        (tools.stress.is_some(), "inspect.stress"),
        (tools.perf.is_some(), "timeline.timings"),
    ];
    if let Some((_, id)) = window.iter().find(|(open, _)| *open) {
        return Some((*id).to_string());
    }
    app.session.active_sketch.is_some().then(|| SKETCH.to_string())
}

/// The card's state for the tool it is showing.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Card {
    pub tool: String,
    pub page: usize,
    pub folded: bool,
    pub closed: bool,
}

fn card_id() -> egui::Id {
    egui::Id::new("sc_tool_tips")
}

/// The card's state this frame (for tests and screenshots).
pub(crate) fn card(ctx: &egui::Context) -> Option<Card> {
    ctx.data(|d| d.get_temp::<Card>(card_id()))
}

/// Count an opening of `tool` and decide whether its card starts folded.
fn opened(app: &mut SolveApp, tool: &str) -> Card {
    let seen = app.preferences.tool_tips_seen.entry(tool.to_string()).or_insert(0);
    *seen = seen.saturating_add(1).min(1000);
    Card { tool: tool.to_string(), page: 0, folded: *seen > OPEN_UNTIL, closed: false }
}

/// The card's title: the tool's name as the toolbar shows it.
fn title(id: &str) -> String {
    if id == SKETCH { crate::i18n::tr("tool_tips.sketch").to_string() } else { crate::i18n::tr_label(crate::command_label(id)).to_string() }
}

/// Draw the card for the tool in use, if it has tips. Called once per frame.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let tool = current(app).filter(|_| app.preferences.tool_tips);
    let Some(tool) = tool else {
        ctx.data_mut(|d| d.remove::<Card>(card_id()));
        return;
    };
    let mut state = match card(ctx) {
        Some(c) if c.tool == tool => c,
        _ => opened(app, &tool),
    };
    let (Some(view), Some(pages)) = (app.viewport.rect, tips(crate::i18n::language(), &tool)) else {
        ctx.data_mut(|d| d.insert_temp(card_id(), state));
        return;
    };
    if state.closed || !view.is_finite() || view.width() < TEXT_WIDTH * 1.5 || view.height() < TEXT_WIDTH {
        ctx.data_mut(|d| d.insert_temp(card_id(), state));
        return;
    }
    let before = state.clone();
    let t = Tokens::get();
    let at = egui::pos2(view.left() + t.space_12, view.bottom() - t.space_12);
    let container = Container::new(ctx, Surface::Toast);
    let shown =
        container.area(card_id()).order(egui::Order::Middle).pivot(egui::Align2::LEFT_BOTTOM).fixed_pos(at).constrain_to(view).show(ctx, |ui| {
            let frame =
                container.frame(ctx, t.panel, crate::frame::Side::Left).inner_margin(egui::Margin::symmetric(t.space_10 as i8, t.space_8 as i8));
            container.show_frame(ui, frame, view, |ui| body(ui, &mut state, &title(&tool), pages)).inner
        });
    crate::scenario::publish_rect("tool_tips:card", shown.response.rect);
    if state.folded && !before.folded {
        // Folded by hand: it stays folded the next times this tool opens.
        let seen = app.preferences.tool_tips_seen.entry(tool.clone()).or_insert(0);
        *seen = (*seen).max(OPEN_UNTIL);
    }
    ctx.data_mut(|d| d.insert_temp(card_id(), state));
}

/// A small icon button of the card's title row.
fn icon(ui: &mut egui::Ui, icon: &str, label: &str, name: &str) -> bool {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(t.space_16 + t.space_4, t.space_16 + t.space_4), egui::Sense::hover());
    crate::scenario::publish_target(name, rect);
    crate::ui_kit::quiet_icon_button_at(ui, rect, icon, label).clicked()
}

/// A step arrow ("back" or "forward"), drawn like the History bar's step buttons.
fn step(ui: &mut egui::Ui, way: &str, label: &str, name: &str) -> bool {
    let t = Tokens::get();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(t.space_16 + t.space_4, t.space_16 + t.space_4), egui::Sense::click());
    crate::scenario::publish_target(name, rect);
    let ink = if response.hovered() { t.text } else { t.text_dim };
    crate::icons::glyphs::transport_glyph(ui.painter(), rect.center(), way, ink);
    response.on_hover_text(label).clicked()
}

fn body(ui: &mut egui::Ui, state: &mut Card, title: &str, pages: &[String; 4]) {
    let t = Tokens::get();
    let tr = crate::i18n::tr;
    ui.set_max_width(TEXT_WIDTH);
    ui.horizontal(|ui| {
        let (mark, _) = ui.allocate_exact_size(egui::vec2(t.space_12, t.space_12), egui::Sense::hover());
        crate::icons::paint_ink(ui.painter(), mark, "help", t.accent);
        let heading = egui::RichText::new(title).font(crate::fonts::semibold(t.font_label)).color(t.text);
        let name = ui.add(egui::Label::new(heading).truncate().sense(egui::Sense::click()));
        crate::scenario::publish_target("tool_tips:title", name.rect);
        if name.clicked() {
            state.folded = !state.folded;
        }
        if state.folded {
            ui.label(egui::RichText::new(tr("tool_tips.title")).font(crate::fonts::medium(t.font_small)).color(t.text_dim));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon(ui, "close", tr("tool_tips.close"), "tool_tips:close") {
                state.closed = true;
            }
            let label = tr(if state.folded { "tool_tips.unfold" } else { "tool_tips.fold" });
            let (rect, _) = ui.allocate_exact_size(egui::vec2(t.space_16 + t.space_4, t.space_16 + t.space_4), egui::Sense::hover());
            crate::scenario::publish_target("tool_tips:fold", rect);
            if crate::ui_kit::disclosure_button_at(ui, rect, !state.folded, label).clicked() {
                state.folded = !state.folded;
            }
        });
    });
    if state.folded {
        return;
    }
    let page = state.page.min(PAGES.len() - 1);
    ui.add_space(t.space_4);
    let heading = format!("{} · {}/{}", tr(PAGES[page]), page + 1, PAGES.len());
    ui.label(egui::RichText::new(heading).font(crate::fonts::semibold(t.font_small)).color(t.accent));
    ui.add_space(t.space_2);
    let text = ui.add(egui::Label::new(egui::RichText::new(pages[page].as_str()).font(crate::fonts::medium(t.font_body)).color(t.text_dim)).wrap());
    crate::scenario::publish_rect("tool_tips:text", text.rect);
    ui.add_space(t.space_4);
    ui.horizontal(|ui| {
        if step(ui, "back", tr("tool_tips.previous"), "tool_tips:previous") {
            state.page = (page + PAGES.len() - 1) % PAGES.len();
        }
        for (i, name) in PAGES.iter().enumerate() {
            let (dot, response) = ui.allocate_exact_size(egui::vec2(t.space_10, t.space_10), egui::Sense::click());
            let colour = if i == page { t.accent } else { t.text_dim.gamma_multiply(0.45) };
            ui.painter().circle_filled(dot.center(), t.space_3, colour);
            if response.on_hover_text(tr(name)).clicked() {
                state.page = i;
            }
        }
        if step(ui, "forward", tr("tool_tips.next"), "tool_tips:next") {
            state.page = (page + 1) % PAGES.len();
        }
    });
}

#[cfg(test)]
#[path = "tool_tips_tests.rs"]
mod tests;
