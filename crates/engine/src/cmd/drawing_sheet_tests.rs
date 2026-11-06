use serde_json::{Value, json};

use crate::Session;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    match s.execute(id, &p) {
        Ok(v) => v,
        Err(e) => panic!("{id} {p}: {e}"),
    }
}

fn rect(r: &Value, view: &str) -> [f64; 4] {
    let v = r["views"].as_array().unwrap().iter().find(|v| v["name"] == view).unwrap_or_else(|| panic!("{view}: {r}"));
    let a: Vec<f64> = v["rect"].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
    [a[0], a[1], a[2], a[3]]
}

fn texts(r: &Value) -> Vec<String> {
    r["texts"].as_array().unwrap().iter().filter_map(|t| t["text"].as_str().map(str::to_string)).collect()
}

/// A 40 x 20 x 10 block: the front view is 40 by 10 and the top view 40 by 20 at the sheet's
/// scale, lined up under each other (first angle), the side view on the front's left, and the
/// three overall sizes are dimensioned.
#[test]
fn a_block_is_drawn_in_three_views_with_its_sizes() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 20, "height": 10, "corner": [0, 0, 0]}));
    let r = run(&mut s, "file.export_drawing", json!({}));
    assert_eq!(r["sheet_name"], "A4", "{}", r["sheet"]);
    assert_eq!(r["scale"], "1:1", "the smallest sheet it fits at full size");
    let k = 1.0;
    let front = rect(&r, "front");
    let top = rect(&r, "top");
    let right = rect(&r, "right");
    assert!(((front[2] - front[0]) - 40.0 * k).abs() < 1e-6, "{front:?}");
    assert!(((front[3] - front[1]) - 10.0 * k).abs() < 1e-6, "{front:?}");
    assert!(((top[3] - top[1]) - 20.0 * k).abs() < 1e-6, "{top:?}");
    assert!(((right[2] - right[0]) - 20.0 * k).abs() < 1e-6, "{right:?}");
    assert!((front[0] - top[0]).abs() < 1e-6 && top[3] < front[1], "first angle: the top view sits under the front");
    assert!(right[2] < front[0] && (right[1] - front[1]).abs() < 1e-6, "first angle: the side view is on the front's left");
    let t = texts(&r);
    for size in ["40", "10", "20", "1:1", "First angle", "Untitled"] {
        assert!(t.iter().any(|x| x == size), "{size} in {t:?}");
    }
    // Every line lies on the sheet.
    let [w, h] = [r["sheet"][0].as_f64().unwrap(), r["sheet"][1].as_f64().unwrap()];
    for l in r["lines"].as_array().unwrap() {
        for i in [0, 2] {
            let (x, y) = (l[i].as_f64().unwrap(), l[i + 1].as_f64().unwrap());
            assert!((0.0..=w).contains(&x) && (0.0..=h).contains(&y), "{l}");
        }
    }
}

/// A hole through the block shows as hidden lines in the front view; omitting hidden lines
/// drops them.
#[test]
fn hidden_edges_are_dashed_or_left_out() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 40, "height": 10, "corner": [0, 0, 0]}));
    run(&mut s, "solid.cylinder", json!({"base": [20, 20, 0], "diameter": 10, "height": 10, "operation": "cut"}));
    let count = |r: &Value, kind: &str| r["lines"].as_array().unwrap().iter().filter(|l| l[4] == kind).count();
    let r = run(&mut s, "file.export_drawing", json!({}));
    assert!(count(&r, "hidden") > 0, "the hole is hidden in the front view");
    let r = run(&mut s, "file.export_drawing", json!({"hidden": "omit"}));
    assert_eq!(count(&r, "hidden"), 0);
}

/// Third angle puts the top view above the front and the side view on its right.
#[test]
fn third_angle_layout() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 20, "height": 10}));
    let r = run(&mut s, "file.export_drawing", json!({"projection": "third", "sheet": "A3", "scale": "1:1"}));
    assert_eq!(r["sheet_name"], "A3");
    assert_eq!(r["scale"], "1:1");
    let (front, top, right) = (rect(&r, "front"), rect(&r, "top"), rect(&r, "right"));
    assert!(top[1] > front[3], "{top:?} above {front:?}");
    assert!(right[0] > front[2], "{right:?} right of {front:?}");
}

/// PDF, SVG and DXF files are written; labels translate the title block.
#[test]
fn files_are_written_in_each_format() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 40, "width": 20, "height": 10}));
    let dir = std::env::temp_dir().join(format!("nuclear-drawing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for ext in ["pdf", "svg", "dxf"] {
        let path = dir.join(format!("part.{ext}"));
        let path = path.to_string_lossy().to_string();
        let r =
            run(&mut s, "file.export_drawing", json!({"path": path, "title": "Suporte", "labels": {"scale": "Escala", "first_angle": "1º diedro"}}));
        assert_eq!(r["format"], ext);
        let bytes = std::fs::read(&path).unwrap();
        match ext {
            "pdf" => {
                assert!(bytes.starts_with(b"%PDF-1.4") && bytes.ends_with(b"%%EOF\n"));
                let text = String::from_utf8_lossy(&bytes);
                assert!(text.contains("(Escala)") && text.contains("(Suporte)"), "the title block's texts are in the PDF");
                // "1º diedro": the º is Windows-1252 0xBA, written as an octal escape.
                assert!(text.contains("(1\\272 diedro)"));
            }
            "svg" => {
                let text = String::from_utf8(bytes).unwrap();
                assert!(text.starts_with("<?xml") && text.contains("<svg") && text.contains(">Escala</text>") && !text.contains("stroke-dasharray"));
            }
            _ => {
                let text = String::from_utf8(bytes).unwrap();
                assert!(text.contains("VISIBLE") && text.contains("DIMENSIONS") && text.contains("Suporte"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hostile_parameters_are_refused() {
    let mut s = Session::default();
    assert!(s.execute("file.export_drawing", &json!({})).is_err(), "nothing to draw");
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10}));
    for p in [
        json!({"sheet": "A9"}),
        json!({"sheet": 4}),
        json!({"scale": "1:0"}),
        json!({"scale": "x"}),
        json!({"scale": "1:1e9"}),
        json!({"projection": "second"}),
        json!({"projection": 1}),
        json!({"hidden": true}),
        json!({"dimensions": "yes"}),
        json!({"labels": "x"}),
        json!({"title": 5}),
        json!({"title": "x".repeat(500)}),
        json!({"path": "drawing.png"}),
        json!({"path": ""}),
        json!({"bogus": 1}),
        json!({"sheet": "A4", "scale": "1000:1"}),
    ] {
        assert!(s.execute("file.export_drawing", &p).is_err(), "{p}");
    }
}
