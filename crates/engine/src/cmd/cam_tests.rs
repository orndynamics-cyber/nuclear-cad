use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    match s.execute(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

/// A 60 x 40 x 20 block with a 30 x 20 pocket 8 deep in its top.
fn pocketed() -> Session {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0]}));
    run(&mut s, "solid.box", json!({"length": 30, "width": 20, "height": 8, "corner": [15, 10, 12], "operation": "cut"}));
    s
}

fn cut_points(r: &Value) -> Vec<[f64; 3]> {
    r["paths"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["cut"] == true)
        .flat_map(|p| p["points"].as_array().unwrap().iter().map(|q| [q[0].as_f64().unwrap(), q[1].as_f64().unwrap(), q[2].as_f64().unwrap()]))
        .collect()
}

/// The pocket is cleared from the top down to its floor in three levels, every cut a tool
/// radius inside its walls.
#[test]
fn a_pocket_is_cleared_inside_its_walls() {
    let mut s = pocketed();
    let r = run(&mut s, "cam.toolpath", json!({"face": [30, 20, 12], "tool_diameter": 6, "stepdown": 3}));
    assert_eq!(r["operation"], "pocket");
    assert_eq!(r["levels"], 3, "17, 14 and the floor at 12");
    let pts = cut_points(&r);
    assert!(!pts.is_empty());
    for [x, y, z] in &pts {
        assert!((18.0 - 1e-6..=42.0 + 1e-6).contains(x) && (13.0 - 1e-6..=27.0 + 1e-6).contains(y), "{x},{y}");
        assert!((12.0 - 1e-9..=17.0 + 1e-9).contains(z), "{z}");
    }
    assert!(pts.iter().any(|p| (p[2] - 12.0).abs() < 1e-9), "it reaches the floor");
    // The finishing pass runs right along the walls.
    assert!(pts.iter().any(|p| (p[0] - 18.0).abs() < 1e-6) && pts.iter().any(|p| (p[0] - 42.0).abs() < 1e-6));
    let gcode = r["gcode"].as_str().unwrap();
    assert!(gcode.contains("G21 G90 G17") && gcode.contains("M3 S12000") && gcode.ends_with("M5\nM30\n"));
    assert!(r["length_mm"].as_f64().unwrap() > 0.0 && r["minutes"].as_f64().unwrap() > 0.0);
}

/// A profile runs round the outside of the top face's outline, a tool radius out, down
/// through the block.
#[test]
fn a_profile_cuts_round_the_outside() {
    let mut s = pocketed();
    let r = run(&mut s, "cam.toolpath", json!({"face": [5, 5, 20], "operation": "profile", "tool_diameter": 6, "stepdown": 5}));
    assert_eq!(r["levels"], 4, "15, 10, 5, 0");
    let pts = cut_points(&r);
    let (lo_x, hi_x) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    assert!((lo_x + 3.0).abs() < 1e-6 && (hi_x - 63.0).abs() < 1e-6, "{lo_x} {hi_x}");
    assert!(pts.iter().any(|p| p[2].abs() < 1e-9), "through to the bottom");
}

/// Engraving follows the face's outline half a millimetre deep; the file is written.
#[test]
fn engrave_and_write_the_file() {
    let mut s = pocketed();
    let path = std::env::temp_dir().join(format!("nuclear-cam-{}.nc", std::process::id()));
    let path = path.to_string_lossy().to_string();
    let r = run(&mut s, "cam.toolpath", json!({"face": [30, 20, 12], "operation": "engrave", "tool_diameter": 1, "path": path}));
    assert_eq!(r["levels"], 1);
    assert!(cut_points(&r).iter().all(|p| (p[2] - 11.5).abs() < 1e-9));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("G1 Z11.500"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn hostile_parameters_are_refused() {
    let mut s = pocketed();
    for p in [
        json!({}),
        json!({"face": "top"}),
        json!({"face": [500, 500, 500]}),
        json!({"face": [0, 20, 10]}),
        json!({"face": [5, 5, 20]}),
        json!({"face": [30, 20, 12], "operation": "drill"}),
        json!({"face": [30, 20, 12], "tool_diameter": 0}),
        json!({"face": [30, 20, 12], "tool_diameter": 50}),
        json!({"face": [30, 20, 12], "stepover": 2}),
        json!({"face": [30, 20, 12], "feed": 1e12}),
        json!({"face": [30, 20, 12], "path": "out.txt"}),
        json!({"face": [30, 20, 12], "bogus": 1}),
    ] {
        assert!(s.execute("cam.toolpath", &p).is_err(), "{p}");
    }
}
