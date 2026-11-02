//! Relative edits in value fields: typing `/2`, `*3`, `+=5 mm` or `-=1 in` into a field changes
//! the value the field held when its edit began, instead of replacing it.
//!
//! Syntax (documented in `docs/nuclear/expressions.md`):
//! - `/x` and `*x` divide or multiply the starting value by `x`;
//! - `+=x` and `-=x` add or subtract `x`. A plain leading `+` or `-` stays a sign (`-5` is minus
//!   five), so it never edits relatively;
//! - `x` is any expression the field takes (`2`, `(3 + 1)`, `5 mm`, `width / 4`).
//!
//! The starting value is the field's text when it got the keyboard. The edit is applied once,
//! when the field commits (Enter, Tab or a click elsewhere): the text is rewritten to the result,
//! so a commit that follows (Enter, then the focus leaving) finds an ordinary value and changes
//! nothing again. Typing and previews never divide anything: until it commits, `/2` is not a value.
//! A literal start (`50 mm`) gives a literal result in its unit (`25 mm`); a start with parameter
//! names keeps them, `(width) / 2`, so the value still follows the parameter. A result that can't
//! be a plain number (division by zero, a length times a length) is left as the full expression,
//! which the field then refuses with its usual inline message and the model keeps its last value.

use solidcraft_engine::doc::expr::{self, Kind};

/// The relative operator and its operand, or `None` for an ordinary value.
fn split(text: &str) -> Option<(char, &str)> {
    let t = text.trim();
    let (op, rest) = if let Some(r) = t.strip_prefix("+=") {
        ('+', r)
    } else if let Some(r) = t.strip_prefix("-=") {
        ('-', r)
    } else if let Some(r) = t.strip_prefix('*') {
        ('*', r)
    } else {
        ('/', t.strip_prefix('/')?)
    };
    let rest = rest.trim();
    (!rest.is_empty()).then_some((op, rest))
}

/// Does `text` ask for a relative edit?
pub(crate) fn is_relative(text: &str) -> bool {
    split(text).is_some()
}

/// A literal's unit (`mm` in `50 mm`, `in` in `2in`), if it has one.
fn literal_unit(text: &str) -> Option<&str> {
    let t = text.trim();
    if !expr::is_literal(t) {
        return None;
    }
    let start = t.rfind(|c: char| c.is_ascii_digit() || c == '.' || c == ',' || c.is_whitespace()).map_or(0, |i| i + 1);
    let unit = t.get(start..)?.trim();
    (!unit.is_empty() && expr::unit_info(unit).is_some()).then_some(unit)
}

/// A number without needless digits: 25, 12.5, 0.333333333.
fn number(v: f64) -> String {
    let s = format!("{v:.9}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// Read a literal with a decimal comma as one with a point: `2,5 mm` is 2.5 mm in every language.
fn point(text: &str) -> String {
    if expr::is_literal(text) { text.replace(',', ".") } else { text.to_string() }
}

/// The value `relative` makes of `origin`: a literal when both are literals and the result has
/// `origin`'s kind, otherwise the expression `(origin) op (operand)`. `None` when `relative` is
/// not a relative edit or there is no starting value.
pub(crate) fn apply(origin: &str, relative: &str) -> Option<String> {
    let (op, rest) = split(relative)?;
    let origin = origin.trim();
    if origin.is_empty() || is_relative(origin) {
        return None;
    }
    let operand = if expr::is_literal(rest) { point(rest) } else { format!("({rest})") };
    let start = if expr::is_literal(origin) { point(origin) } else { format!("({origin})") };
    let joined = format!("{start} {op} {operand}");
    if !(expr::is_literal(origin) && expr::references(rest).iter().all(|name| expr::unit_info(name).is_some())) {
        return Some(joined);
    }
    let Ok(v) = expr::eval_with(&joined, &|name| Err(solidcraft_engine::doc::DocError::Expr(format!("unknown name `{name}`")))) else {
        return Some(joined);
    };
    let wanted = match literal_unit(origin) {
        Some(unit) => Kind::from_unit(unit),
        None => Kind::Unitless,
    };
    if v.kind() != Some(wanted) || !v.v.is_finite() {
        return Some(joined);
    }
    Some(match literal_unit(origin) {
        Some(unit) => format!("{} {unit}", number(expr::value_in_unit(v, unit))),
        None => number(v.v),
    })
}

fn origin_id(resp: &egui::Response) -> egui::Id {
    resp.id.with("relative_edit_origin")
}

/// Keep the field's starting value while it has the keyboard, and turn a relative entry into
/// its result once, when the field commits. Called by every expression field through
/// `params_dialog::complete`, after completion and stepping had their turn.
/// `completed`: completion or stepping changed the text this frame; the starting value is still
/// kept (a completion popup can be open the whole time the field has the keyboard), but nothing
/// is committed on that frame.
pub(crate) fn track(ui: &egui::Ui, resp: &egui::Response, text: &mut String, completed: bool) {
    let id = origin_id(resp);
    // The keyboard is the field's even while the window itself is not focused (`has_focus`
    // also asks the window, and a field typed into by a script or an assistive tool must
    // still keep its starting value).
    let focused = ui.ctx().memory(|m| m.has_focus(resp.id));
    let enter = focused && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if focused && !enter {
        if ui.data(|d| d.get_temp::<String>(id)).is_none() && !is_relative(text) {
            let start = text.clone();
            ui.data_mut(|d| d.insert_temp(id, start));
        }
        return;
    }
    let committing = enter || resp.lost_focus();
    if !committing || completed {
        return;
    }
    let origin = ui.data(|d| d.get_temp::<String>(id));
    if let Some(result) = origin.as_deref().and_then(|o| apply(o, text)) {
        *text = result;
    }
    if resp.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
    } else {
        // Enter in a field that keeps the keyboard: the next edit starts from this result.
        let start = text.clone();
        ui.data_mut(|d| d.insert_temp(id, start));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_edits_change_the_starting_value() {
        assert_eq!(apply("50 mm", "/2").as_deref(), Some("25 mm"));
        assert_eq!(apply("50 mm", " / 2 ").as_deref(), Some("25 mm"));
        assert_eq!(apply("50", "/2").as_deref(), Some("25"));
        assert_eq!(apply("50 mm", "*3").as_deref(), Some("150 mm"));
        assert_eq!(apply("50 mm", "+=5 mm").as_deref(), Some("55 mm"));
        assert_eq!(apply("50 mm", "-=1 in").as_deref(), Some("24.6 mm"));
        assert_eq!(apply("2 in", "/2").as_deref(), Some("1 in"));
        assert_eq!(apply("90 deg", "/(1 + 2)").as_deref(), Some("30 deg"));
        assert_eq!(apply("2,5 mm", "*2").as_deref(), Some("5 mm"), "decimal comma");
        assert_eq!(apply("10 mm", "/2,5").as_deref(), Some("4 mm"), "decimal comma operand");
        assert_eq!(apply("10 mm", "/3").as_deref(), Some("3.333333333 mm"));
    }

    #[test]
    fn parameters_stay_live_and_bad_results_stay_expressions() {
        assert_eq!(apply("width", "/2").as_deref(), Some("(width) / 2"));
        assert_eq!(apply("50 mm", "/ width").as_deref(), Some("50 mm / (width)"));
        // Division by zero and a length times a length are left for the field to refuse.
        assert_eq!(apply("50 mm", "/0").as_deref(), Some("50 mm / 0"));
        assert!(expr::eval_with("50 mm / 0", &|_| Err(solidcraft_engine::doc::DocError::Expr("x".into()))).is_err());
        assert_eq!(apply("50 mm", "*2 mm").as_deref(), Some("50 mm * 2 mm"));
    }

    #[test]
    fn signs_and_plain_values_are_not_relative() {
        for t in ["-5", "+5", "-5 mm", "50 / 2", "(20 + 10) / 3", "", "/", "*", "+="] {
            assert!(!is_relative(t), "{t}");
            assert_eq!(apply("50 mm", t), None, "{t}");
        }
        assert_eq!(apply("", "/2"), None, "no starting value");
    }

    #[test]
    fn absolute_expressions_keep_their_units() {
        let none = |name: &str| Err(solidcraft_engine::doc::DocError::Expr(format!("unknown `{name}`")));
        let mm = |s: &str| expr::eval_with(s, &none).and_then(|v| v.to_kind(Kind::Length)).unwrap();
        assert!((mm("50 / 2") - 25.0).abs() < 1e-12);
        assert!((mm("50 mm / 2") - 25.0).abs() < 1e-12);
        assert!((mm("1 in + 5 mm") - 30.4).abs() < 1e-12);
        let n = expr::eval_with("(20 + 10) / 3", &none).unwrap();
        assert!((n.v - 10.0).abs() < 1e-12);
        // A length is never an angle, and malformed input is refused.
        assert!(expr::eval_with("10 mm", &none).unwrap().to_kind(Kind::Angle).is_err());
        assert!(expr::eval_with("2 *", &none).is_err());
        assert!(expr::eval_with("(2 + 3", &none).is_err());
    }
}

#[cfg(test)]
mod field_tests {
    use crate::dialogs::Kind;
    use crate::scenario::Harness;
    use serde_json::json;

    fn length(h: &Harness) -> String {
        match &h.app.dialog.as_ref().unwrap().kind {
            Kind::Primitive { fields, .. } => fields.iter().find(|(k, _)| *k == "length").map(|(_, v)| v.clone()).unwrap(),
            k => panic!("{k:?}"),
        }
    }

    fn type_into(h: &mut Harness, field: &str, text: &str) {
        h.step(&json!({"click":{"handle":format!("dialog:{field}")}})).unwrap();
        h.step(&json!({"key":"A","cmd":true})).unwrap();
        h.step(&json!({"text":text})).unwrap();
        h.frames(2);
    }

    /// A 50 mm value edited to "/2" becomes exactly 25 mm, once: Enter and the focus leaving
    /// afterwards do not divide it again, and typing alone changes nothing.
    #[test]
    fn slash_two_halves_the_value_once() {
        let mut h = Harness::new();
        h.app.home.open = false;
        h.frames(2);
        h.step(&json!({"start":"solid.box"})).unwrap();
        h.frames(3);
        type_into(&mut h, "ui.length", "50 mm");
        h.step(&json!({"click":{"handle":"dialog:ui.width"}})).unwrap();
        h.frames(2);
        assert_eq!(length(&h), "50 mm");
        type_into(&mut h, "ui.length", "/2");
        assert_eq!(length(&h), "/2", "typing does not divide");
        // Focus leaves the field: the edit commits once.
        h.step(&json!({"click":{"handle":"dialog:ui.width"}})).unwrap();
        h.frames(3);
        assert_eq!(length(&h), "25 mm");
        h.step(&json!({"click":{"handle":"dialog:ui.height"}})).unwrap();
        h.frames(3);
        assert_eq!(length(&h), "25 mm", "a second focus change does not divide again");
        // Enter commits and applies: the box is 25 * 2 = 50 mm long, not 100.
        type_into(&mut h, "ui.length", "*2");
        h.step(&json!({"key":"Enter"})).unwrap();
        h.frames(4);
        if let Some(d) = h.app.dialog.as_ref() {
            assert!(matches!(&d.kind, Kind::Primitive { fields, .. } if fields.iter().any(|(k, v)| *k == "length" && v == "50 mm")));
        } else {
            let st = h.app.session.model.state();
            let b = st.bodies.first().expect("the box was made");
            let v = b.mesh().measure().volume;
            assert!((v - 50.0 * 20.0 * 20.0).abs() < 1e-6, "{v}");
        }
    }

    /// Division by zero is refused: the field keeps the expression and OK makes nothing.
    #[test]
    fn a_bad_relative_edit_changes_nothing() {
        let mut h = Harness::new();
        h.app.home.open = false;
        h.frames(2);
        h.step(&json!({"start":"solid.box"})).unwrap();
        h.frames(3);
        let before = h.app.session.doc.to_json();
        type_into(&mut h, "ui.length", "/0");
        h.step(&json!({"click":{"handle":"dialog:ui.width"}})).unwrap();
        h.frames(3);
        assert!(length(&h).contains("/ 0"), "{}", length(&h));
        h.step(&json!({"click":{"handle":"dialog:OK"}})).unwrap();
        h.frames(3);
        assert!(h.app.session.model.state().bodies.is_empty());
        assert_eq!(h.app.session.doc.to_json(), before);
    }
}
