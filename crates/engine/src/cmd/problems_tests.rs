use serde_json::{Value, json};

use super::classify;
use crate::Session;
use crate::schema::problems::ProblemKind;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    match s.execute(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

fn volume(s: &mut Session) -> f64 {
    run(s, "inspect.measure", json!({}))["total"]["volume_mm3"].as_f64().unwrap_or(f64::NAN)
}

/// A 40 x 20 x 10 block with a 3 mm fillet (`Fillet1`) on its long top front edge, then the
/// block (`Box1`) made 2 mm thick: the round no longer fits and its largest size is 2 mm.
fn plate_with_big_fillet() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 20, "height": 10}));
    run(&mut s, "solid.fillet", json!({"edges": [[20, 0, 10]], "radius": 3}));
    run(&mut s, "timeline.edit", json!({"feature": "Box1", "set": {"height": "2 mm"}}));
    s
}

#[test]
fn messages_are_classified() {
    let cases = [
        ("it runs past the faces beside the edge into other geometry: the largest size that fits is 5 mm", ProblemKind::TooLarge),
        ("2 edge reference(s) no longer found and skipped", ProblemKind::LostReference),
        ("1 edge reference(s) re-found on the nearest edge", ProblemKind::MovedReference),
        ("none of the selected edges exist any more", ProblemKind::LostReference),
        ("lost face attachment: the sheet face `F1` no longer exists; reattach the sketch to a face", ProblemKind::LostReference),
        ("the cut removed nothing", ProblemKind::NoEffect),
        ("shell thickness leaves no barrel cavity", ProblemKind::Thickness),
        ("boolean Union: the operation failed: no result", ProblemKind::Boolean),
        ("something else entirely", ProblemKind::Other),
    ];
    for (message, kind) in cases {
        assert_eq!(classify(message), kind, "{message}");
    }
    assert_eq!(super::largest_size("…: the largest size that fits is 2.45 mm"), Some(2.45));
    assert_eq!(super::largest_size("the largest size that fits is 5 mm."), Some(5.0));
    assert_eq!(super::largest_size("no number here"), None);
}

/// A model with no failing feature has no problems.
#[test]
fn a_clean_model_has_no_problems() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10}));
    let r = run(&mut s, "timeline.problems", json!({}));
    assert_eq!(r["problems"], json!([]), "{r}");
    assert_eq!(r["errors"], 0);
}

/// A fillet too large for the plate is explained as too_large with the size that fits, marked
/// as the feature to fix first, located on its edge, and `use_size` builds it.
#[test]
fn a_fillet_too_large_is_explained_and_fixed_with_the_size_that_fits() {
    let mut s = plate_with_big_fillet();
    let r = run(&mut s, "timeline.problems", json!({}));
    let p = &r["problems"][0];
    assert_eq!(p["name"], "Fillet1", "{r}");
    assert_eq!(p["severity"], "error", "{r}");
    assert_eq!(p["kind"], "too_large", "{r}");
    assert_eq!(p["first"], true, "{r}");
    let size = p["size"].as_f64().unwrap_or_else(|| panic!("a size that fits: {r}"));
    assert!((size - 2.0).abs() < 1e-9, "{r}");
    assert_eq!(p["points"][0], json!([20.0, 0.0, 10.0]), "{r}");
    let fixes: Vec<&str> = p["fixes"].as_array().unwrap().iter().filter_map(|f| f["id"].as_str()).collect();
    assert_eq!(fixes, ["use_size", "fit_reduce", "suppress"], "{r}");

    let before = volume(&mut s);
    let fixed = run(&mut s, "timeline.fix", json!({"feature": "Fillet1", "fix": "use_size"}));
    assert_eq!(fixed["problem"], Value::Null, "{fixed}");
    assert!(volume(&mut s) < before, "the fillet now takes material off");
    assert_eq!(run(&mut s, "timeline.problems", json!({}))["errors"], 0);
    // One undo step puts the failing fillet back.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(run(&mut s, "timeline.problems", json!({}))["errors"], 1);
}

/// `fit_reduce` builds the fillet by shrinking it only where it does not fit.
#[test]
fn fit_reduce_builds_the_fillet() {
    let mut s = plate_with_big_fillet();
    let fixed = run(&mut s, "timeline.fix", json!({"feature": "Fillet1", "fix": "fit_reduce"}));
    assert!(fixed["problem"].is_null() || fixed["problem"]["severity"] == "warning", "{fixed}");
}

/// Suppress takes a failing feature out of the model; a fix the problem does not offer is refused.
#[test]
fn suppress_and_refused_fixes() {
    let mut s = plate_with_big_fillet();
    let e = s.execute("timeline.fix", &json!({"feature": "Fillet1", "fix": "nonsense"})).unwrap_err().to_string();
    assert!(e.contains("offered: use_size, fit_reduce, suppress"), "{e}");
    run(&mut s, "timeline.fix", json!({"feature": "Fillet1", "fix": "suppress"}));
    assert_eq!(run(&mut s, "timeline.problems", json!({}))["problems"], json!([]));
    let mut clean = Session::default();
    run(&mut clean, "solid.box", json!({"length": 10, "width": 10, "height": 10, "name": "B"}));
    assert!(clean.execute("timeline.fix", &json!({"feature": "B", "fix": "suppress"})).is_err());
}

/// A fillet on a boss's top edge, then the boss suppressed: the edge is gone, and the fillet is
/// reported as a lost reference located where the edge was, with suppress as its fix.
#[test]
fn a_fillet_whose_edge_is_gone_is_a_lost_reference() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10}));
    run(&mut s, "solid.cylinder", json!({"base": [20, 20, 10], "diameter": 10, "height": 10, "operation": "join"}));
    run(&mut s, "solid.fillet", json!({"edges": [[25, 20, 20]], "radius": 1}));
    assert_eq!(run(&mut s, "timeline.problems", json!({}))["problems"], json!([]));
    run(&mut s, "timeline.suppress", json!({"feature": "Cylinder1", "suppressed": true}));
    let r = run(&mut s, "timeline.problems", json!({}));
    let p = &r["problems"][0];
    assert_eq!(p["name"], "Fillet1", "{r}");
    assert_eq!(p["kind"], "lost_reference", "{r}");
    assert_eq!(p["points"][0], json!([25.0, 20.0, 20.0]), "{r}");
    assert_eq!(p["fixes"][0]["id"], "suppress", "{r}");
}

/// Hostile parameters are refused, never a panic.
#[test]
fn hostile_parameters() {
    let mut s = plate_with_big_fillet();
    for p in [json!({"feature": []}), json!({"feature": "nope"}), json!({"feature": 1e300})] {
        assert!(s.execute("timeline.problems", &p).is_err(), "{p}");
    }
    for p in [json!({}), json!({"feature": "Fillet1"}), json!({"feature": "Fillet1", "fix": 3}), json!({"feature": {}, "fix": "suppress"})] {
        assert!(s.execute("timeline.fix", &p).is_err(), "{p}");
    }
}

/// Timings list the features slowest first, with their share of the whole.
#[test]
fn timings_list_the_slowest_first() {
    let mut s = plate_with_big_fillet();
    let r = run(&mut s, "timeline.timings", json!({}));
    let rows = r["features"].as_array().unwrap();
    assert!(!rows.is_empty(), "{r}");
    let ms: Vec<f64> = rows.iter().filter_map(|x| x["ms"].as_f64()).collect();
    assert!(ms.windows(2).all(|w| w[0] >= w[1]), "{r}");
    let share: f64 = rows.iter().filter_map(|x| x["share"].as_f64()).sum();
    assert!(share <= 1.0 + 1e-9, "{r}");
    assert_eq!(run(&mut s, "timeline.timings", json!({"limit": 1}))["features"].as_array().unwrap().len(), 1);
    for p in [json!({"limit": 0}), json!({"limit": 1.5}), json!({"limit": "all"}), json!({"bogus": 1})] {
        assert!(s.execute("timeline.timings", &p).is_err(), "{p}");
    }
}
