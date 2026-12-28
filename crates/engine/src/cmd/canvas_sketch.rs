//! Canvas to Sketch: traces a canvas image into a sketch lying exactly on it.
//!
//! The image is reduced to a working resolution (`detail`, 512 pixels on the long side by
//! default) and read one of four ways (`trace`): filled shapes, a line drawing's centre lines,
//! a photo's edges, or shapes under uneven light; Auto tells filled shapes from line drawings.
//! The result is written as lines (straight runs, with sharp corners rebuilt) and cubic Bézier
//! splines (curved runs). Holes stay holes.
//!
//! A canvas is capped by file size, not by pixel count, so the image's declared width × height
//! is checked before anything is decoded (a small, highly compressible PNG can declare a huge
//! size), and the decoder itself runs under the same limit.

pub mod trace;

use serde_json::{Value, json};
use solidcraft_doc::canvas::{Canvas, base64_decode, image_info};
use solidcraft_geom::Vec2;
use solidcraft_io::Geom2;

pub use trace::{Curve, Method, Prepared, Seg, TraceOptions, Traced};

use super::CommandSpec;
use crate::params::{bad, str_};
use crate::{Result, Session};

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("canvas.to_sketch", "Canvas to Sketch", to_sketch).icon("canvas").params(concat!(
    "canvas?: id or name (default: the last canvas); name?: the new sketch's name; ",
    "method?: auto (default) | outline (filled shapes) | centerline (line drawing: one curve per stroke) | edges (photo: where brightness changes) | adaptive (uneven light); ",
    "sensitivity?: 0…1, higher finds fainter drawing (default: chosen from the picture); smoothing?: 0…4 (default 1); ",
    "min_size?: leave out spots smaller than this share of the picture (0…0.05, default 0.0004); invert?: light drawing on dark (default: from the border); ",
    "detail?: working resolution, pixels on the long side (128…2048, default 512). ",
    "Traces the canvas image into a new sketch on the canvas plane, lying exactly on the image: lines, splines and holes"
))];

/// The largest image traced, in pixels (decoded as RGBA: 160 MB).
const MAX_PIXELS: u64 = 40_000_000;

/// A canvas's picture, decoded and reduced for tracing. The declared size is checked before
/// decoding, and the decoder runs under the same limit.
pub fn prepare(canvas: &Canvas, detail: u32) -> std::result::Result<Prepared, String> {
    let bytes = base64_decode(&canvas.data).ok_or("the canvas image is damaged")?;
    let (_, [iw, ih]) = image_info(&bytes).ok_or("only PNG and JPEG canvases can be traced")?;
    if u64::from(iw) * u64::from(ih) > MAX_PIXELS {
        return Err(format!("the canvas image is {iw} x {ih} pixels; tracing reads at most 40 megapixels, so scale the picture down first"));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().map_err(|_| "the canvas image cannot be read")?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 4 + (1 << 20));
    reader.limits(limits);
    let img = reader.decode().map_err(|_| "the canvas image cannot be read")?.to_rgba8();
    Prepared::from_rgba(&img, detail).ok_or_else(|| "the canvas image is empty".to_string())
}

/// Image pixels (at the trace's working size) to the canvas plane: as wide as the canvas,
/// centred, turned and mirrored like it.
pub fn to_plane(canvas: &Canvas, size: [usize; 2]) -> impl Fn(Vec2) -> Vec2 + use<> {
    let [w, h] = size;
    let sc = canvas.width / w.max(1) as f64;
    let (half_w, half_h) = (w as f64 * sc / 2.0, h as f64 * sc / 2.0);
    let (sin, cos) = canvas.angle.sin_cos();
    let (center, flip) = (canvas.center, canvas.flip);
    move |q: Vec2| -> Vec2 {
        let mut u = q.x * sc - half_w;
        let v = half_h - q.y * sc;
        if flip {
            u = -u;
        }
        Vec2::new(center.x + u * cos - v * sin, center.y + u * sin + v * cos)
    }
}

/// The trace as polylines on the canvas plane, for a preview: (points, closed).
pub fn preview_lines(canvas: &Canvas, traced: &Traced) -> Vec<(Vec<Vec2>, bool)> {
    let tf = to_plane(canvas, traced.size);
    traced.curves.iter().map(|c| (c.polyline(6).into_iter().map(&tf).collect(), c.closed)).collect()
}

fn to_sketch(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "canvas.to_sketch";
    if s.active_sketch.is_some() {
        return Err(bad(cmd, "finish the sketch being edited first"));
    }
    let canvas = pick(s, p, cmd)?;
    let opts = TraceOptions::from_params(p).map_err(|e| bad(cmd, e))?;
    let prep = prepare(&canvas, opts.detail).map_err(|e| bad(cmd, e))?;
    let traced = trace::trace(&prep, &opts);
    if traced.curves.is_empty() {
        return Err(bad(
            cmd,
            "no outline found in the image (it needs a drawing that stands out from its background: raise the sensitivity or try another method)",
        ));
    }
    let tf = to_plane(&canvas, traced.size);
    let mut geom = Vec::new();
    for c in &traced.curves {
        let mut cur = c.start;
        for seg in &c.segs {
            match *seg {
                Seg::Line(b) => geom.push(Geom2::Line(tf(cur), tf(b))),
                Seg::Cubic(c1, c2, b) => geom.push(Geom2::Spline { pts: vec![tf(cur), tf(c1), tf(c2), tf(b)], control: true, degree: 3 }),
            }
            cur = seg.end();
        }
    }
    let name = str_(p, "name").map(str::to_string).unwrap_or_else(|| format!("{} sketch", canvas.name));
    let r = super::sketch::create_sketch_with_plane(s, &json!({ "name": name }), canvas.plane.clone(), None)?;
    let id = r.get("sketch").and_then(Value::as_u64);
    let sc = canvas.width / traced.size[0].max(1) as f64;
    let tol = (sc * 0.01).max(1e-6);
    let made = super::sketch::edit(s, &json!({}), cmd, false, |sk, _| {
        let (cs, _) = super::sketch_import::add_geometry(sk, &geom, &|q| q, 1.0, tol)?;
        Ok(cs.len())
    });
    let finish = super::find_command("sketch.finish").ok_or_else(|| bad(cmd, "sketch.finish"))?.run;
    let (curves, info) = match made {
        Ok(v) => v,
        Err(e) => {
            let _ = finish(s, &json!({}));
            return Err(e);
        }
    };
    finish(s, &json!({}))?;
    Ok(json!({
        "sketch": id, "name": name, "canvas": canvas.id, "curves": curves,
        "outlines": traced.outlines(), "holes": traced.holes(), "open": traced.open(),
        "method": traced.method.name(), "sensitivity": (traced.sensitivity * 1000.0).round() / 1000.0, "inverted": traced.inverted,
        "info": info
    }))
}

fn pick(s: &Session, p: &Value, cmd: &str) -> Result<Canvas> {
    let all = &s.doc.canvases;
    let found = match p.get("canvas") {
        None | Some(Value::Null) => all.last(),
        Some(Value::Number(n)) => all.iter().find(|c| c.id.to_string() == n.to_string()),
        Some(Value::String(x)) => all.iter().find(|c| c.id.to_string() == *x || c.name == *x),
        _ => return Err(bad(cmd, "`canvas` must be an id or a name")),
    };
    found.cloned().ok_or_else(|| {
        bad(cmd, if all.is_empty() { "the design has no canvas (Insert > Canvas first)".to_string() } else { "no such canvas".to_string() })
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use solidcraft_doc::canvas::base64_encode;

    use crate::Session;

    /// A white 200x100 PNG with a black ring (outer r 40, inner r 15) and a black square.
    fn picture() -> String {
        let mut img = image::RgbaImage::from_pixel(200, 100, image::Rgba([255, 255, 255, 255]));
        for (x, y, px) in img.enumerate_pixels_mut() {
            let d = ((x as f64 - 50.0).powi(2) + (y as f64 - 50.0).powi(2)).sqrt();
            if (15.0..40.0).contains(&d) || ((120..180).contains(&x) && (20..80).contains(&y)) {
                *px = image::Rgba([0, 0, 0, 255]);
            }
        }
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        base64_encode(&out.into_inner())
    }

    #[test]
    fn canvas_becomes_a_sketch_on_it() {
        let mut s = Session::default();
        s.execute("canvas.insert", &json!({"data": picture(), "plane": "XY", "width": 100, "center": [10, 5], "name": "Pic"})).unwrap();
        let r = s.execute("canvas.to_sketch", &json!({})).unwrap();
        assert_eq!(r["outlines"], 2, "{r}");
        assert_eq!(r["holes"], 1, "{r}");
        assert!(s.active_sketch.is_none());
        let id = r["sketch"].as_u64().unwrap();
        let ss = s.model.state().sketch(id).unwrap().clone();
        // Ring (40, 15 px at 0.5 mm/px) and the 60x60 px square (30x30 mm, from x 60 to 90).
        let mut areas: Vec<f64> = ss.profiles.iter().map(|p| p.area).collect();
        areas.sort_by(|a, b| a.total_cmp(b));
        let ring = std::f64::consts::PI * (20.0f64.powi(2) - 7.5f64.powi(2));
        assert!(areas.iter().any(|a| (a - ring).abs() < ring * 0.03), "{areas:?}");
        assert!(areas.iter().any(|a| (a - 900.0).abs() < 900.0 * 0.03), "{areas:?}");
        // One undo step removes it again.
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc.find_feature("Pic sketch").is_none());
        assert!(s.execute("canvas.to_sketch", &json!({"canvas": "nope"})).is_err());
    }

    /// A PNG header declaring a 100 000 x 100 000 image (no pixel data) is refused from its
    /// declared size, before any decoding.
    #[test]
    fn huge_declared_images_are_refused_before_decoding() {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(100_000u32.to_be_bytes());
        b.extend(100_000u32.to_be_bytes());
        b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut s = Session::default();
        s.execute("canvas.insert", &json!({"data": base64_encode(&b), "width": 100})).unwrap();
        let e = s.execute("canvas.to_sketch", &json!({})).unwrap_err().to_string();
        assert!(e.contains("40 megapixels"), "{e}");
        assert!(s.doc.features.is_empty(), "nothing is added");
    }

    fn png(img: &image::RgbaImage) -> String {
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        base64_encode(&out.into_inner())
    }

    /// A pen drawing: a 3 px rectangle outline and a 3 px diagonal stroke on white.
    fn line_drawing() -> image::RgbaImage {
        let mut img = image::RgbaImage::from_pixel(300, 200, image::Rgba([255, 255, 255, 255]));
        for (x, y, px) in img.enumerate_pixels_mut() {
            let (xf, yf) = (x as f64, y as f64);
            let in_box = (40..=260).contains(&x) && (40..=160).contains(&y);
            let edge =
                in_box && ((x as i64 - 40).abs() <= 1 || (x as i64 - 260).abs() <= 1 || (y as i64 - 40).abs() <= 1 || (y as i64 - 160).abs() <= 1);
            let diag = (60.0..=240.0).contains(&xf) && ((yf - 60.0) - (xf - 60.0) * (80.0 / 180.0)).abs() <= 1.5;
            if edge || diag {
                *px = image::Rgba([20, 20, 20, 255]);
            }
        }
        img
    }

    fn sketch_lengths(s: &Session, id: u64) -> (usize, f64) {
        let ss = s.model.state().sketch(id).unwrap().clone();
        let n = ss.sketch.curves.len();
        (n, ss.profiles.iter().map(|p| p.area).fold(0.0, f64::max))
    }

    /// A line drawing becomes one curve per stroke: the rectangle is one closed outline (220 x
    /// 120 px at 0.5 mm/px = 110 x 60 mm), not the two sides of a 3 px band.
    #[test]
    fn a_line_drawing_traces_its_centre_lines() {
        let mut s = Session::default();
        s.execute("canvas.insert", &json!({"data": png(&line_drawing()), "plane": "XY", "width": 150})).unwrap();
        let r = s.execute("canvas.to_sketch", &json!({})).unwrap();
        assert_eq!(r["method"], "centerline", "Auto sees thin strokes: {r}");
        let (_, biggest) = sketch_lengths(&s, r["sketch"].as_u64().unwrap());
        // The rectangle is one profile of about 110 x 60 mm.
        assert!(biggest > 1500.0 && biggest < 110.0 * 60.0 * 1.03, "{biggest} {r}");
        // Filled shapes read the same picture as bands: thin rings of tiny area.
        s.execute("edit.undo", &json!({})).unwrap();
        let r = s.execute("canvas.to_sketch", &json!({"method": "outline"})).unwrap();
        assert_eq!(r["method"], "outline");
        assert!(r["holes"].as_u64().unwrap() >= 1, "{r}");
    }

    /// A pen drawing photographed under uneven light (the left side in shadow, at half the
    /// brightness): the light is evened out first, so it still reads as the same line drawing
    /// rather than the shadow becoming one big shape.
    #[test]
    fn uneven_light_is_evened_out_before_tracing() {
        let mut img = line_drawing();
        for (x, _, px) in img.enumerate_pixels_mut() {
            let f = 0.5 + 0.5 * x as f64 / 300.0;
            for c in px.0.iter_mut().take(3) {
                *c = (*c as f64 * f) as u8;
            }
        }
        let mut s = Session::default();
        s.execute("canvas.insert", &json!({"data": png(&img), "plane": "XY", "width": 150})).unwrap();
        let r = s.execute("canvas.to_sketch", &json!({})).unwrap();
        assert_eq!(r["method"], "centerline", "{r}");
        let (_, biggest) = sketch_lengths(&s, r["sketch"].as_u64().unwrap());
        assert!((biggest - 110.0 * 60.0).abs() < 110.0 * 60.0 * 0.04, "the rectangle, not the shadow: {biggest} {r}");
    }

    /// Sensitivity decides what counts as drawing: a light grey square is found when the
    /// sensitivity is high and left out when it is low.
    #[test]
    fn sensitivity_finds_fainter_drawing() {
        let mut img = image::RgbaImage::from_pixel(200, 200, image::Rgba([255, 255, 255, 255]));
        for (x, y, px) in img.enumerate_pixels_mut() {
            if (20..80).contains(&x) && (20..80).contains(&y) {
                *px = image::Rgba([0, 0, 0, 255]);
            } else if (120..180).contains(&x) && (120..180).contains(&y) {
                *px = image::Rgba([200, 200, 200, 255]);
            }
        }
        let mut s = Session::default();
        s.execute("canvas.insert", &json!({"data": png(&img), "width": 100})).unwrap();
        let low = s.execute("canvas.to_sketch", &json!({"method": "outline", "sensitivity": 0.3})).unwrap();
        assert_eq!(low["outlines"], 1, "{low}");
        s.execute("edit.undo", &json!({})).unwrap();
        let high = s.execute("canvas.to_sketch", &json!({"method": "outline", "sensitivity": 85})).unwrap();
        assert_eq!(high["outlines"], 2, "a percentage reads as 0.85: {high}");
        assert!(s.execute("canvas.to_sketch", &json!({"method": "magic"})).is_err());
    }

    /// Edges find a shape in a photo-like picture with no black or white: a soft grey disc on a
    /// gradient, outlined once around its rim.
    #[test]
    fn edges_outline_a_photo_like_picture() {
        let mut img = image::RgbaImage::new(240, 160);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let bg = 150.0 + 60.0 * x as f64 / 240.0;
            let d = ((x as f64 - 120.0).powi(2) + (y as f64 - 80.0).powi(2)).sqrt();
            let v = if d < 50.0 { 95.0 } else { bg };
            *px = image::Rgba([v as u8, v as u8, v as u8, 255]);
        }
        let mut s = Session::default();
        s.execute("canvas.insert", &json!({"data": png(&img), "width": 240})).unwrap();
        let r = s.execute("canvas.to_sketch", &json!({"method": "edges"})).unwrap();
        let id = r["sketch"].as_u64().unwrap();
        let (_, biggest) = sketch_lengths(&s, id);
        let disc = std::f64::consts::PI * 50.0f64.powi(2);
        assert!((biggest - disc).abs() < disc * 0.12, "{biggest} vs {disc}: {r}");
        // Uneven light: the same picture as shapes against their surroundings.
        s.execute("edit.undo", &json!({})).unwrap();
        let r = s.execute("canvas.to_sketch", &json!({"method": "adaptive"})).unwrap();
        assert!(r["curves"].as_u64().unwrap() > 0, "{r}");
    }

    /// The preview is the same trace the command makes, on the canvas plane.
    #[test]
    fn preview_matches_the_trace() {
        let mut s = Session::default();
        s.execute("canvas.insert", &json!({"data": picture(), "plane": "XY", "width": 100, "center": [10, 5]})).unwrap();
        let c = s.doc.canvases[0].clone();
        let prep = super::prepare(&c, 512).unwrap();
        let t = super::trace::trace(&prep, &super::TraceOptions::default());
        assert_eq!((t.outlines(), t.holes()), (2, 1));
        let lines = super::preview_lines(&c, &t);
        assert_eq!(lines.len(), 3);
        // On the image: x from -40 to 60, y from -20 to 30.
        assert!(lines.iter().flat_map(|(p, _)| p).all(|q| q.x > -41.0 && q.x < 61.0 && q.y > -21.0 && q.y < 31.0));
    }
}
