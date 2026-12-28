//! The floating tool tips: every language's file reads and covers the same tools, every toolbar
//! tool that opens a window or a sketch tool has tips, and the card follows the tool in use,
//! pages, folds, closes and stays away when turned off.
use super::*;
use crate::scenario::Harness;
use serde_json::json;

/// Toolbar commands that open a window or a sketch tool but need no card: renaming, the
/// workspace's own helpers and windows that explain themselves.
const NO_CARD: &[&str] = &["timeline.rename", "view.getting_started"];

#[test]
fn every_language_reads_and_covers_the_english_tools() {
    let tables = tables();
    let english = &tables.iter().find(|(l, _)| *l == "en").expect("English tips").1;
    assert!(english.len() > 150, "{} English entries", english.len());
    for (language, text) in LANGUAGES {
        let table: Table = serde_json::from_str(text).unwrap_or_else(|e| panic!("{language}: {e}"));
        // serde keeps the last of two equal keys: count the keys as written.
        let written = text.lines().filter(|l| l.starts_with("  \"")).count();
        assert_eq!(written, table.len(), "{language} repeats a key");
        let missing: Vec<_> = english.keys().filter(|k| !table.contains_key(*k)).collect();
        let extra: Vec<_> = table.keys().filter(|k| !english.contains_key(*k)).collect();
        assert!(missing.is_empty() && extra.is_empty(), "{language}: missing {missing:?}, extra {extra:?}");
        for (key, pages) in &table {
            for page in pages {
                assert!(!page.trim().is_empty() && page.chars().count() <= 420, "{language} {key}: {page:?}");
            }
        }
    }
}

#[test]
fn keys_name_real_commands() {
    let english = &tables()[0].1;
    let ids: Vec<&str> = solidcraft_engine::command_specs().iter().map(|c| c.id).collect();
    for key in english.keys().filter(|k| *k != SKETCH) {
        let known = match key.strip_suffix(".*") {
            Some(prefix) => ids.iter().any(|id| id.starts_with(&format!("{prefix}."))),
            None => ids.contains(&key.as_str()),
        };
        assert!(known, "tips for `{key}`, which is no command");
    }
}

#[test]
fn a_tool_finds_its_own_tips_then_its_group_then_english() {
    let english = &tables()[0].1;
    assert_eq!(key_in(english, "solid.fillet").as_deref(), Some("solid.fillet"));
    assert_eq!(key_in(english, "sketch.rectangle.center").as_deref(), Some("sketch.rectangle.*"));
    assert_eq!(key_in(english, "construct.axis.edge").as_deref(), Some("construct.axis.*"));
    assert_eq!(key_in(english, "parts.insert").as_deref(), Some("parts.fastener"));
    assert_eq!(key_in(english, "no.such.tool"), None);
    let portuguese = tips("pt-BR", "solid.fillet").unwrap();
    assert!(portuguese[0].contains("arestas"), "{portuguese:?}");
    // A language with no tips of its own reads English.
    assert_eq!(tips("ja", "solid.fillet"), tips("en", "solid.fillet"));
}

#[test]
fn every_toolbar_window_and_sketch_tool_has_tips() {
    let mut h = Harness::new();
    h.app.run("solid.box", json!({"length": 20, "width": 20, "height": 20})).unwrap();
    let mut missing = Vec::new();
    for spec in solidcraft_engine::command_specs().iter().filter(|c| !c.tab.is_empty() && c.planned.is_none()) {
        let opens = crate::dialogs::Dialog::for_command(&h.app, spec.id).is_some()
            || crate::tools::Tool::for_command(spec.id).is_some()
            || crate::nuclear_tools::opens(spec.id);
        if opens && !NO_CARD.contains(&spec.id) && tips("en", spec.id).is_none() {
            missing.push(spec.id);
        }
    }
    assert!(missing.is_empty(), "tools with a window and no tips: {missing:?}");
}

fn start(h: &mut Harness, command: &str) {
    h.step(&json!({"call": "ui.start", "params": {"command": command}})).unwrap();
    h.frames(3);
}

#[test]
fn the_card_follows_the_tool_pages_folds_and_closes() {
    let mut h = Harness::new();
    h.app.preferences.tool_tips = true;
    h.app.run("solid.box", json!({"length": 20, "width": 20, "height": 20})).unwrap();
    h.frames(2);
    assert!(card(&h.ctx).is_none(), "no tool, no card");
    start(&mut h, "solid.fillet");
    let c = card(&h.ctx).expect("a card for Fillet");
    assert_eq!((c.tool.as_str(), c.page, c.folded), ("solid.fillet", 0, false));
    let rect = crate::scenario::rect_of("tool_tips:card").expect("the card is drawn");
    let view = h.app.viewport.rect.unwrap();
    assert!(view.contains_rect(rect) && rect.left() - view.left() < 40.0 && view.bottom() - rect.bottom() < 40.0, "{rect:?} in {view:?}");
    assert!(rect.width() < 360.0, "a small card: {rect:?}");
    assert!(h.widget(&tips("en", "solid.fillet").unwrap()[0]).is_some(), "the first page shows");
    h.step(&json!({"click": {"handle": "tool_tips:next"}})).unwrap();
    h.frames(2);
    assert_eq!(card(&h.ctx).unwrap().page, 1);
    assert!(h.widget(&tips("en", "solid.fillet").unwrap()[1]).is_some(), "the tip page shows");
    h.step(&json!({"click": {"handle": "tool_tips:previous"}})).unwrap();
    h.step(&json!({"click": {"handle": "tool_tips:previous"}})).unwrap();
    h.frames(2);
    assert_eq!(card(&h.ctx).unwrap().page, 3, "previous wraps round to the limits");
    h.step(&json!({"click": {"handle": "tool_tips:fold"}})).unwrap();
    h.frames(2);
    assert!(card(&h.ctx).unwrap().folded);
    assert!(crate::scenario::rect_of("tool_tips:card").unwrap().height() < rect.height() / 2.0, "folded to its title row");
    assert_eq!(h.app.preferences.tool_tips_seen.get("solid.fillet"), Some(&OPEN_UNTIL), "folded by hand stays folded");
    h.step(&json!({"click": {"handle": "tool_tips:close"}})).unwrap();
    h.frames(2);
    assert!(card(&h.ctx).unwrap().closed && h.app.dialog.is_some(), "closing the card leaves the tool open");
    crate::dialogs::cancel(&mut h.app);
    h.frames(2);
    assert!(card(&h.ctx).is_none());
    start(&mut h, "solid.fillet");
    let c = card(&h.ctx).unwrap();
    assert!(!c.closed && c.folded, "opened again: back, folded");
}

#[test]
fn the_card_unfolds_the_first_times_then_starts_folded() {
    let mut h = Harness::new();
    h.app.preferences.tool_tips = true;
    for time in 1..=OPEN_UNTIL + 1 {
        start(&mut h, "sketch.create");
        assert_eq!(card(&h.ctx).unwrap().folded, time > OPEN_UNTIL, "opening {time}");
        crate::dialogs::cancel(&mut h.app);
        h.frames(2);
    }
}

#[test]
fn a_sketch_shows_its_card_and_each_tool_its_own() {
    let mut h = Harness::new();
    h.app.preferences.tool_tips = true;
    h.app.run("sketch.create", json!({"plane": "XY"})).unwrap();
    h.frames(3);
    assert_eq!(card(&h.ctx).unwrap().tool, SKETCH);
    start(&mut h, "sketch.line");
    assert_eq!(card(&h.ctx).unwrap().tool, "sketch.line");
    start(&mut h, "sketch.rectangle.center");
    assert_eq!(card(&h.ctx).unwrap().tool, "sketch.rectangle.center");
    assert!(crate::scenario::rect_of("tool_tips:card").is_some(), "a group's tips show for its tools");
}

#[test]
fn turned_off_there_is_no_card() {
    let mut h = Harness::new();
    assert!(crate::prefs::Prefs::default().tool_tips, "on for new users");
    h.app.preferences.tool_tips = false;
    h.app.run("solid.box", json!({"length": 20, "width": 20, "height": 20})).unwrap();
    start(&mut h, "solid.fillet");
    assert!(card(&h.ctx).is_none() && h.app.dialog.is_some());
    assert!(h.app.preferences.tool_tips_seen.is_empty(), "nothing counted while off");
}

#[test]
fn portuguese_and_russian_cards_read_their_language() {
    for (language, word) in [("pt-BR", "arestas"), ("ru", "рёбра")] {
        let mut h = Harness::new();
        h.app.preferences.tool_tips = true;
        h.app.preferences.language = language.into();
        h.app.run("solid.box", json!({"length": 20, "width": 20, "height": 20})).unwrap();
        start(&mut h, "solid.fillet");
        let first = &tips(language, "solid.fillet").unwrap()[0];
        assert!(first.contains(word) && h.widget(first).is_some(), "{language}: {first}");
    }
}

#[test]
fn settings_turn_the_cards_off_and_unfold_them_again() {
    let mut h = Harness::new();
    h.app.preferences.tool_tips = true;
    h.app.preferences.tool_tips_seen.insert("solid.fillet".into(), OPEN_UNTIL + 3);
    h.call("ui.prefs", json!({"open": "Interface"}));
    h.frames(3);
    h.step(&json!({"click": {"handle": "prefs:tool_tips_again"}})).unwrap();
    h.frames(2);
    assert!(h.app.preferences.tool_tips_seen.is_empty(), "every card unfolds again");
    h.step(&json!({"click": {"handle": "prefs:tool_tips"}})).unwrap();
    h.frames(2);
    assert!(!h.app.preferences.tool_tips, "the check turns the cards off");
}
