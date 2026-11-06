use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    match s.execute(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

fn advice(r: &Value) -> Vec<&str> {
    r["advice"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
}

/// A plain block prints as it is: no overhang, closed, fits, no thin wall.
#[test]
fn a_block_is_ready_to_print() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 20, "width": 20, "height": 10, "corner": [0, 0, 0]}));
    let r = run(&mut s, "inspect.print_check", json!({}));
    assert_eq!(r["overhang_mm2"].as_f64(), Some(0.0), "{r}");
    assert_eq!(r["closed"], true, "{r}");
    assert_eq!(r["fits"], true, "{r}");
    assert_eq!(r["thin_count"], 0, "{r}");
    assert!((r["thinnest_mm"].as_f64().unwrap_or(0.0) - 10.0).abs() < 1e-6, "{}", r["thinnest_mm"]);
    assert_eq!(advice(&r), ["ready"], "{r}");
    let size: Vec<f64> = r["size_mm"].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
    assert!((size[2] - 10.0).abs() < 1e-9, "{r}");
    assert!((r["volume_mm3"].as_f64().unwrap() - 4000.0).abs() < 1e-3, "{r}");
}

/// A wide plate on a narrow post overhangs by the plate's underside; upside down it needs none,
/// so the check says to turn it over.
#[test]
fn a_mushroom_overhangs_and_prints_better_upside_down() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "corner": [10, 10, 0]}));
    run(&mut s, "solid.box", json!({"length": 30, "width": 30, "height": 2, "corner": [0, 0, 10], "operation": "join"}));
    let r = run(&mut s, "inspect.print_check", json!({}));
    let area = r["overhang_mm2"].as_f64().unwrap();
    assert!((area - 800.0).abs() < 1e-6, "{r}");
    assert!(!r["overhang_points"].as_array().unwrap().is_empty(), "{r}");
    let best = &r["orientations"][0];
    assert_eq!(best["up"], json!([0.0, 0.0, -1.0]), "{r}");
    assert_eq!(best["overhang_mm2"].as_f64(), Some(0.0), "{r}");
    assert_eq!(advice(&r), ["rotate", "supports"], "{r}");
    // Printed upside down, nothing overhangs.
    let flipped = run(&mut s, "inspect.print_check", json!({"up": [0, 0, -1]}));
    assert_eq!(flipped["overhang_mm2"].as_f64(), Some(0.0), "{flipped}");
}

/// A half-millimetre sheet is thinner than two nozzle lines.
#[test]
fn a_thin_sheet_has_thin_walls() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 0.5, "corner": [0, 0, 0]}));
    let r = run(&mut s, "inspect.print_check", json!({}));
    assert!(r["thin_count"].as_u64().unwrap() > 0, "{r}");
    assert!((r["thinnest_mm"].as_f64().unwrap() - 0.5).abs() < 1e-6, "{} {}", r["thinnest_mm"], r["thin_count"]);
    assert!(!r["thin_points"].as_array().unwrap().is_empty(), "{r}");
    assert_eq!(advice(&r), ["thin_walls"], "{r}");
    let thin_ok = run(&mut s, "inspect.print_check", json!({"min_wall": 0.4}));
    assert_eq!(thin_ok["thin_count"], 0, "{thin_ok}");
}

/// A bar longer than the bed does not fit; a bigger build volume takes it.
#[test]
fn too_big_for_the_printer() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 300, "width": 10, "height": 10}));
    let r = run(&mut s, "inspect.print_check", json!({}));
    assert_eq!(r["fits"], false, "{r}");
    assert_eq!(advice(&r)[0], "too_big", "{r}");
    let big = run(&mut s, "inspect.print_check", json!({"build_volume": [350, 350, 350]}));
    assert_eq!(big["fits"], true, "{big}");
}

#[test]
fn hostile_parameters_are_refused() {
    let mut s = Session::default();
    assert!(s.execute("inspect.print_check", &json!({})).is_err(), "no body");
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10}));
    for p in [
        json!({"up": [0, 0, 0]}),
        json!({"up": "z"}),
        json!({"overhang_angle": 90}),
        json!({"overhang_angle": "steep"}),
        json!({"min_wall": -1}),
        json!({"build_volume": [0, 1, 1]}),
        json!({"build_volume": [1e300, 1, 1]}),
        json!({"body": "nope"}),
        json!({"body": 3}),
        json!({"bogus": 1}),
    ] {
        assert!(s.execute("inspect.print_check", &p).is_err(), "{p}");
    }
}
