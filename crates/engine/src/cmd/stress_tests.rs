use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    match s.execute(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

/// A 100 x 10 x 10 aluminium cantilever held at one end with 100 N down on the other: beam
/// theory gives a tip deflection of F L³ / 3 E I = 0.58 mm and a root stress of M c / I =
/// 60 MPa. The cube model is a little stiff in bending; it lands within a third.
#[test]
fn a_cantilever_bends_as_beam_theory_says() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 100, "width": 10, "height": 10, "corner": [0, 0, 0]}));
    let r = run(
        &mut s,
        "inspect.stress",
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, -100], "material": "aluminum", "resolution": 40}),
    );
    assert_eq!(r["converged"], true, "{}", r["iterations"]);
    let d = r["max_displacement_mm"].as_f64().unwrap();
    assert!((0.39..=0.78).contains(&d), "deflection {d}");
    let sigma = r["max_von_mises_mpa"].as_f64().unwrap();
    assert!((40.0..=120.0).contains(&sigma), "stress {sigma}");
    let at = r["at"].as_array().unwrap()[0].as_f64().unwrap();
    assert!(at < 20.0, "the most stressed place is at the held end: {at}");
    let sf = r["safety_factor"].as_f64().unwrap();
    assert!((sf - 276.0 / sigma).abs() < 1e-9);
    assert!(!r["cells"].as_array().unwrap().is_empty());
    // Steel is about three times stiffer.
    let steel = run(
        &mut s,
        "inspect.stress",
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, -100], "material": "steel", "resolution": 40}),
    );
    let ds = steel["max_displacement_mm"].as_f64().unwrap();
    assert!((d / ds - 200.0 / 69.0).abs() < 0.3, "{d} {ds}");
}

#[test]
fn hostile_parameters_are_refused() {
    let mut s = Session::default();
    let ok = json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, -100]});
    assert!(s.execute("inspect.stress", &ok).is_err(), "no body");
    run(&mut s, "solid.box", json!({"length": 100, "width": 10, "height": 10, "corner": [0, 0, 0]}));
    for p in [
        json!({}),
        json!({"fixed": [], "load": [[100, 5, 5]], "force": [0, 0, -1]}),
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, 0]}),
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": "down"}),
        json!({"fixed": [[50, 50, 50]], "load": [[100, 5, 5]], "force": [0, 0, -1]}),
        json!({"fixed": [[0, 5, 5]], "load": [[0, 5, 5]], "force": [0, 0, -1], "resolution": 6}),
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, -1], "material": "cheese"}),
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, -1], "material": {"e_mpa": -1, "poisson": 0.3, "yield_mpa": 1}}),
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, -1], "resolution": 1000}),
        json!({"fixed": [[0, 5, 5]], "load": [[100, 5, 5]], "force": [0, 0, -1], "bogus": 1}),
    ] {
        assert!(s.execute("inspect.stress", &p).is_err(), "{p}");
    }
}
