//! A 2D drawing sheet (`file.export_drawing`): the visible bodies in front, top and side views
//! with their hidden edges dashed, an isometric view, the overall dimensions, a border and a
//! title block, laid out on an ISO A-size sheet at a standard scale, in first-angle (ISO, ABNT)
//! or third-angle projection. Written as PDF, SVG or DXF, or returned as the sheet's lines and
//! texts for a preview. Read-only: the design does not change.

use serde_json::{Value, json};
use solidcraft_geom::Vec2;
use solidcraft_io::{DxfEntity, DxfLayer, DxfLinetype, DxfShape};
use solidcraft_render::{Camera, StandardView};

use super::{meshes, projection, sketch};
use crate::cmd::CommandSpec;
use crate::params::bad;
use crate::{EngineError, Result, Session};

const CMD: &str = "file.export_drawing";

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "2D Drawing", export).at("SOLID", "INSPECT").icon("export").noundo().params(
    "path?: .pdf, .svg or .dxf file (else returns the sheet: {sheet: [w,h], scale, views, lines: [[x1,y1,x2,y2,kind]], texts: \
     [{at, size, angle, text, anchor}]}, mm, y up; kind: visible|hidden|thin|frame); sheet?: A4|A3|A2|A1 landscape (default: the \
     smallest the views fit at 1:1, else A3); scale?: 'auto' or '1:2', '2:1'…; projection?: first|third (default first, ISO); \
     hidden?: dashed|omit (default dashed); dimensions?: bool (default true); labels?: {title, scale, units, date, projection, \
     sheet, drawn, material} texts for the title block (default English); title?: the drawing's title (default the design's \
     name); drawn?: who drew it; material?",
)];

/// Sheet sizes, landscape (mm).
const SHEETS: [(&str, f64, f64); 4] = [("A4", 297.0, 210.0), ("A3", 420.0, 297.0), ("A2", 594.0, 420.0), ("A1", 841.0, 594.0)];
/// Standard scales (paper : model), largest first.
const SCALES: [(f64, &str); 16] = [
    (10.0, "10:1"),
    (5.0, "5:1"),
    (2.0, "2:1"),
    (1.0, "1:1"),
    (0.5, "1:2"),
    (0.4, "1:2.5"),
    (0.2, "1:5"),
    (0.1, "1:10"),
    (0.05, "1:20"),
    (0.04, "1:25"),
    (0.02, "1:50"),
    (0.01, "1:100"),
    (0.005, "1:200"),
    (0.002, "1:500"),
    (0.001, "1:1000"),
    (0.0005, "1:2000"),
];
/// Room around each view for its dimensions (paper mm).
const GAP: f64 = 16.0;
const TITLE_W: f64 = 170.0;
const TITLE_H: f64 = 30.0;
/// Text heights (paper mm).
const TEXT: f64 = 3.5;
const SMALL: f64 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    Visible,
    Hidden,
    Thin,
    Frame,
}

impl Kind {
    fn id(self) -> &'static str {
        match self {
            Kind::Visible => "visible",
            Kind::Hidden => "hidden",
            Kind::Thin => "thin",
            Kind::Frame => "frame",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Text {
    at: Vec2,
    size: f64,
    angle: f64,
    text: String,
    /// Centred on `at` (else starting there).
    centred: bool,
}

#[derive(Default)]
pub(crate) struct Sheet {
    w: f64,
    h: f64,
    lines: Vec<(Vec2, Vec2, Kind)>,
    arrows: Vec<[Vec2; 3]>,
    texts: Vec<Text>,
    views: Vec<Value>,
    scale: String,
    sheet_name: &'static str,
}

impl Sheet {
    fn line(&mut self, a: Vec2, b: Vec2, kind: Kind) {
        self.lines.push((a, b, kind));
    }
    fn rect(&mut self, lo: Vec2, hi: Vec2, kind: Kind) {
        self.line(lo, Vec2::new(hi.x, lo.y), kind);
        self.line(Vec2::new(hi.x, lo.y), hi, kind);
        self.line(hi, Vec2::new(lo.x, hi.y), kind);
        self.line(Vec2::new(lo.x, hi.y), lo, kind);
    }
    fn text(&mut self, at: Vec2, size: f64, angle: f64, text: impl Into<String>, centred: bool) {
        self.texts.push(Text { at, size, angle, text: text.into(), centred });
    }
    /// A dimension between `a` and `b` (on the part), its line `offset` away on the side of
    /// `towards` (a unit vector square to a→b), labelled `value`.
    fn dimension(&mut self, a: Vec2, b: Vec2, towards: Vec2, offset: f64, value: &str) {
        let (da, db) = (a + towards * offset, b + towards * offset);
        // Extension lines: from just off the part to just past the dimension line.
        self.line(a + towards * 1.5, da + towards * 2.0, Kind::Thin);
        self.line(b + towards * 1.5, db + towards * 2.0, Kind::Thin);
        self.line(da, db, Kind::Thin);
        let Some(dir) = (db - da).normalized() else { return };
        let side = dir.perp() * 0.9;
        for (tip, back) in [(da, dir), (db, -dir)] {
            let base = tip + back * 3.0;
            self.arrows.push([tip, base + side, base - side]);
        }
        let mid = (da + db) * 0.5 + towards * 1.6;
        let mut angle = dir.y.atan2(dir.x).to_degrees();
        if angle > 90.0 + 1e-9 || angle <= -90.0 + 1e-9 {
            angle += 180.0;
        }
        let angle = if angle > 180.0 { angle - 360.0 } else { angle };
        self.text(mid, TEXT, angle, value, true);
    }
}

/// A number in mm as a dimension shows it: whole millimetres without decimals, else up to two.
fn mm(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if (r - r.round()).abs() < 1e-9 {
        format!("{}", r.round() as i64)
    } else {
        format!("{r}").trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

struct View {
    name: &'static str,
    lines: Vec<(Vec2, Vec2, bool)>,
    lo: Vec2,
    hi: Vec2,
}

impl View {
    fn size(&self) -> Vec2 {
        self.hi - self.lo
    }
}

fn label<'a>(labels: Option<&'a Value>, key: &str, default: &'a str) -> String {
    labels.and_then(|l| l.get(key)).and_then(Value::as_str).filter(|s| s.chars().count() <= 60).unwrap_or(default).to_string()
}

fn text_param(p: &Value, key: &str) -> Result<Option<String>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.chars().count() <= 120 => Ok(Some(s.clone())),
        Some(_) => Err(bad(CMD, format!("`{key}` must be a text of at most 120 characters"))),
    }
}

/// Project the scene along a standard view (orthographic), with the drawing's lines.
fn view(scene: &meshes::Scene, parts: &[sketch::Part], name: &'static str, which: StandardView, hidden: bool) -> Result<View> {
    let (yaw, pitch) = which.angles();
    let cam = Camera { yaw, pitch, fov: 0.0, distance: 1000.0, ..Camera::default() };
    let d = projection::drawing(scene, parts, &cam).map_err(|e| bad(CMD, e))?;
    let mut lines: Vec<(Vec2, Vec2, bool)> = d.lines.into_iter().filter(|l| hidden || !l.hidden).map(|l| (l.a, l.b, l.hidden)).collect();
    for path in d.sketch.into_iter().filter(|p| hidden || !p.hidden) {
        for w in path.points.windows(2) {
            lines.push((w[0], w[1], path.hidden));
        }
    }
    let mut lo = Vec2::new(f64::INFINITY, f64::INFINITY);
    let mut hi = Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (a, b, _) in &lines {
        for p in [a, b] {
            lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
    }
    if !(lo.is_finite() && hi.is_finite()) {
        lo = Vec2::new(0.0, 0.0);
        hi = lo;
    }
    Ok(View { name, lines, lo, hi })
}

/// Lay the views out on a sheet. `first`: first-angle (top view below the front, the right
/// view on its left); else third-angle (top above, right view on the right).
fn layout(views: &[View; 4], first: bool, sheet: (&str, f64, f64), scale: Option<(f64, String)>) -> Option<(f64, String, Vec<Vec2>)> {
    let [front, top, right, iso] = views;
    let (fx, fz) = (front.size().x, front.size().y);
    let fy = top.size().y;
    let (iw, ih) = (iso.size().x, iso.size().y);
    let avail_w = sheet.1 - 30.0;
    let avail_h = sheet.2 - 20.0 - TITLE_H - 4.0;
    // Paper size of the arrangement at scale s: the views plus a gap round each.
    let need = |s: f64| -> (f64, f64) {
        let w = (s * (right.size().x + fx + iw) + 4.0 * GAP).max(s * (fx + top.size().x.max(iw)) + 3.0 * GAP);
        let h = s * (fz.max(ih) + fy) + 3.0 * GAP;
        (w, h)
    };
    let (s, name) = match scale {
        Some(given) => {
            let (w, h) = need(given.0);
            if w > avail_w || h > avail_h {
                return None;
            }
            given
        }
        None => {
            let (s, n) = SCALES.iter().find(|(s, _)| {
                let (w, h) = need(*s);
                w <= avail_w && h <= avail_h
            })?;
            (*s, (*n).to_string())
        }
    };
    let (w, h) = need(s);
    // Centred in the drawing area above the title block.
    let left = 20.0 + (avail_w - w).max(0.0) / 2.0 + GAP;
    let bottom = 10.0 + TITLE_H + 4.0 + (avail_h - h).max(0.0) / 2.0 + GAP;
    let rw = s * right.size().x;
    let origins = if first {
        // Row 1: right | front | iso. Row 2: top under the front.
        let row1 = bottom + s * fy + GAP;
        let front_x = left + rw + GAP;
        vec![
            Vec2::new(front_x, row1),
            Vec2::new(front_x, bottom),
            Vec2::new(left, row1),
            Vec2::new(front_x + s * fx + GAP, row1 + s * (fz - ih).max(0.0)),
        ]
    } else {
        // Row 1: front | right. Row 2: top above the front | iso.
        let row2 = bottom + s * fz + GAP;
        vec![Vec2::new(left, bottom), Vec2::new(left, row2), Vec2::new(left + s * fx + GAP, bottom), Vec2::new(left + s * fx + GAP, row2)]
    };
    Some((s, name, origins))
}

fn parse_scale(v: &Value) -> Result<Option<(f64, String)>> {
    match v {
        Value::Null => Ok(None),
        Value::String(t) if t == "auto" => Ok(None),
        Value::String(t) => {
            let (a, b) = t.split_once(':').ok_or_else(|| bad(CMD, "`scale` must be 'auto' or like '1:2'"))?;
            let (a, b) = (a.trim().parse::<f64>().ok(), b.trim().parse::<f64>().ok());
            match (a, b) {
                (Some(a), Some(b)) if a.is_finite() && b.is_finite() && a > 0.0 && b > 0.0 && (1e-4..=1e3).contains(&(a / b)) => {
                    Ok(Some((a / b, t.trim().to_string())))
                }
                _ => Err(bad(CMD, "`scale` must be 'auto' or like '1:2'")),
            }
        }
        _ => Err(bad(CMD, "`scale` must be 'auto' or like '1:2'")),
    }
}

pub(crate) fn build(s: &Session, p: &Value) -> Result<Sheet> {
    let first = match p.get("projection").and_then(Value::as_str) {
        None => true,
        Some("first") => true,
        Some("third") => false,
        Some(_) => return Err(bad(CMD, "`projection` must be first or third")),
    };
    if p.get("projection").is_some_and(|v| !v.is_null() && !v.is_string()) {
        return Err(bad(CMD, "`projection` must be first or third"));
    }
    let hidden = match p.get("hidden") {
        None | Some(Value::Null) => true,
        Some(Value::String(v)) if v == "dashed" => true,
        Some(Value::String(v)) if v == "omit" => false,
        _ => return Err(bad(CMD, "`hidden` must be dashed or omit")),
    };
    let dims = match p.get("dimensions") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        _ => return Err(bad(CMD, "`dimensions` must be true or false")),
    };
    let scale = parse_scale(p.get("scale").unwrap_or(&Value::Null))?;
    let sheet_name = match p.get("sheet") {
        None | Some(Value::Null) => None,
        Some(Value::String(n)) => {
            Some(SHEETS.iter().find(|(id, _, _)| id.eq_ignore_ascii_case(n)).copied().ok_or_else(|| bad(CMD, "`sheet` must be A4, A3, A2 or A1"))?)
        }
        Some(_) => return Err(bad(CMD, "`sheet` must be A4, A3, A2 or A1")),
    };
    let labels = p.get("labels").filter(|v| !v.is_null());
    if labels.is_some_and(|l| !l.is_object()) {
        return Err(bad(CMD, "`labels` must be an object of texts"));
    }
    let title = text_param(p, "title")?.unwrap_or_else(|| s.doc.name.clone());
    let drawn = text_param(p, "drawn")?.unwrap_or_default();
    let material = text_param(p, "material")?.unwrap_or_default();
    if !sketch::exportable(s) {
        return Err(bad(CMD, "no visible bodies or sketches to draw"));
    }
    let scene = meshes::prepare(s, 0.01)?;
    let parts = sketch::parts(s, 0.01).map_err(|e| bad(CMD, e))?;
    let views = [
        view(&scene, &parts, "front", StandardView::Front, hidden)?,
        view(&scene, &parts, "top", StandardView::Top, hidden)?,
        view(&scene, &parts, "right", StandardView::Right, hidden)?,
        view(&scene, &parts, "iso", StandardView::Iso, false)?,
    ];
    // The smallest sheet the views fit on at 1:1 or larger, unless one was named.
    let (sheet, (k, scale_name, origins)) = match sheet_name {
        Some(sh) => (sh, layout(&views, first, sh, scale.clone()).ok_or_else(|| bad(CMD, "the views do not fit this sheet"))?),
        None => {
            let pick = SHEETS.iter().find_map(|sh| layout(&views, first, *sh, scale.clone()).filter(|(k, _, _)| *k >= 1.0).map(|l| (*sh, l)));
            match pick {
                Some(found) => found,
                None => (SHEETS[1], layout(&views, first, SHEETS[1], scale).ok_or_else(|| bad(CMD, "the views do not fit an A3 sheet"))?),
            }
        }
    };
    let mut out = Sheet { w: sheet.1, h: sheet.2, ..Sheet::default() };
    // Border and title block.
    out.rect(Vec2::new(20.0, 10.0), Vec2::new(sheet.1 - 10.0, sheet.2 - 10.0), Kind::Frame);
    let tb_lo = Vec2::new(sheet.1 - 10.0 - TITLE_W, 10.0);
    let tb_hi = Vec2::new(sheet.1 - 10.0, 10.0 + TITLE_H);
    out.rect(tb_lo, tb_hi, Kind::Frame);
    let row = TITLE_H / 3.0;
    for i in 1..3 {
        let y = tb_lo.y + row * i as f64;
        out.line(Vec2::new(tb_lo.x, y), Vec2::new(tb_hi.x, y), Kind::Thin);
    }
    let cols = [tb_lo.x + 60.0, tb_lo.x + 105.0, tb_lo.x + 140.0];
    for x in cols {
        out.line(Vec2::new(x, tb_lo.y), Vec2::new(x, tb_lo.y + 2.0 * row), Kind::Thin);
    }
    let cell = |c: usize, r: usize| Vec2::new(if c == 0 { tb_lo.x } else { cols[c - 1] } + 2.0, tb_lo.y + row * r as f64);
    // Top row: the title.
    out.text(Vec2::new(tb_lo.x + 2.0, tb_lo.y + 2.0 * row + 6.5), SMALL, 0.0, label(labels, "title", "Title"), false);
    out.text(Vec2::new(tb_lo.x + 2.0, tb_lo.y + 2.0 * row + 1.8), 4.5, 0.0, title.chars().take(60).collect::<String>(), false);
    let projection_text = if first { label(labels, "first_angle", "First angle") } else { label(labels, "third_angle", "Third angle") };
    let date = label(labels, "date_value", "");
    let cells: [(usize, usize, String, String); 8] = [
        (0, 1, label(labels, "drawn", "Drawn by"), drawn),
        (1, 1, label(labels, "scale", "Scale"), scale_name.clone()),
        (2, 1, label(labels, "units", "Units"), "mm".into()),
        (3, 1, label(labels, "sheet", "Sheet"), sheet.0.to_string()),
        (0, 0, label(labels, "material", "Material"), material),
        (1, 0, label(labels, "projection", "Projection"), projection_text),
        (2, 0, label(labels, "date", "Date"), date),
        (3, 0, String::new(), "Nuclear".into()),
    ];
    for (c, r, head, value) in cells {
        let at = cell(c, r);
        if !head.is_empty() {
            out.text(at + Vec2::new(0.0, 6.5), SMALL, 0.0, head, false);
        }
        out.text(at + Vec2::new(0.0, 1.8), TEXT, 0.0, value.chars().take(40).collect::<String>(), false);
    }
    // The views.
    let mut placed = Vec::new();
    for (v, o) in views.iter().zip(&origins) {
        let map = |q: Vec2| *o + (q - v.lo) * k;
        for (a, b, hid) in &v.lines {
            out.line(map(*a), map(*b), if *hid { Kind::Hidden } else { Kind::Visible });
        }
        let lo = *o;
        let hi = *o + v.size() * k;
        placed.push(json!({"name": v.name, "rect": [lo.x, lo.y, hi.x, hi.y]}));
    }
    // Overall dimensions: width above the front view, height on its right, depth on the top
    // view's right.
    if dims {
        let (front, top) = (&views[0], &views[1]);
        let f_lo = origins[0];
        let f_hi = f_lo + front.size() * k;
        let t_lo = origins[1];
        let t_hi = t_lo + top.size() * k;
        let off = GAP * 0.55;
        if front.size().x > 1e-9 {
            out.dimension(Vec2::new(f_lo.x, f_hi.y), f_hi, Vec2::new(0.0, 1.0), off, &mm(front.size().x));
        }
        if front.size().y > 1e-9 {
            out.dimension(Vec2::new(f_hi.x, f_lo.y), f_hi, Vec2::new(1.0, 0.0), off, &mm(front.size().y));
        }
        if top.size().y > 1e-9 {
            out.dimension(Vec2::new(t_hi.x, t_lo.y), t_hi, Vec2::new(1.0, 0.0), off, &mm(top.size().y));
        }
    }
    out.views = placed;
    out.scale = scale_name;
    out.sheet_name = sheet.0;
    Ok(out)
}

impl Sheet {
    fn svg(&self) -> String {
        let mut o = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" viewBox=\"0 0 {w} {h}\">\n<rect width=\"{w}\" height=\"{h}\" fill=\"white\"/>\n",
            w = self.w,
            h = self.h
        );
        let y = |v: f64| self.h - v;
        for (a, b, kind) in &self.lines {
            let (width, dash) = match kind {
                Kind::Visible => (0.5, ""),
                Kind::Hidden => (0.25, " stroke-dasharray=\"2 1\""),
                Kind::Thin => (0.18, ""),
                Kind::Frame => (0.7, ""),
            };
            o += &format!(
                "<line x1=\"{:.3}\" y1=\"{:.3}\" x2=\"{:.3}\" y2=\"{:.3}\" stroke=\"black\" stroke-width=\"{width}\" stroke-linecap=\"round\"{dash}/>\n",
                a.x,
                y(a.y),
                b.x,
                y(b.y)
            );
        }
        for [a, b, c] in &self.arrows {
            o += &format!("<polygon points=\"{:.3},{:.3} {:.3},{:.3} {:.3},{:.3}\" fill=\"black\"/>\n", a.x, y(a.y), b.x, y(b.y), c.x, y(c.y));
        }
        for t in &self.texts {
            let anchor = if t.centred { "middle" } else { "start" };
            let text = t.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            o += &format!(
                "<text x=\"{:.3}\" y=\"{:.3}\" font-family=\"Helvetica, Arial, sans-serif\" font-size=\"{}\" text-anchor=\"{anchor}\" transform=\"rotate({:.3} {:.3} {:.3})\">{text}</text>\n",
                t.at.x,
                y(t.at.y),
                t.size / 0.72,
                -t.angle,
                t.at.x,
                y(t.at.y)
            );
        }
        o += "</svg>\n";
        o
    }

    fn dxf(&self) -> Result<String> {
        let layers = vec![
            DxfLayer::new("VISIBLE", 7),
            DxfLayer { linetype: DxfLinetype::Hidden, ..DxfLayer::new("HIDDEN", 8) },
            DxfLayer::new("DIMENSIONS", 3),
            DxfLayer::new("FRAME", 7),
        ];
        let layer = |k: Kind| match k {
            Kind::Visible => "VISIBLE",
            Kind::Hidden => "HIDDEN",
            Kind::Thin => "DIMENSIONS",
            Kind::Frame => "FRAME",
        };
        let mut e: Vec<DxfEntity> = self.lines.iter().map(|(a, b, k)| DxfEntity { layer: layer(*k).into(), shape: DxfShape::Line(*a, *b) }).collect();
        for [a, b, c] in &self.arrows {
            e.push(DxfEntity { layer: "DIMENSIONS".into(), shape: DxfShape::Polyline { points: vec![*b, *a, *c] } });
        }
        for t in &self.texts {
            if t.text.trim().is_empty() || t.text.chars().any(|c| c as u32 > 0xFFFF) {
                continue;
            }
            // DXF text sits on its baseline; a left-aligned text is centred half its width on.
            let at = if t.centred { t.at } else { t.at + Vec2::new(t.text.chars().count() as f64 * t.size * 0.3, 0.0) };
            e.push(DxfEntity { layer: "DIMENSIONS".into(), shape: DxfShape::Text { at, height: t.size, angle_deg: t.angle, text: t.text.clone() } });
        }
        solidcraft_io::write_dxf_drawing(&layers, &e).map_err(|e| EngineError::Other(e.to_string()))
    }

    /// A one-page PDF: lines, filled arrowheads and Helvetica text (Windows-1252; a letter
    /// outside it is written as `?`).
    fn pdf(&self) -> Vec<u8> {
        let k = 72.0 / 25.4;
        let mut c = String::from("1 J 1 j\n");
        for (a, b, kind) in &self.lines {
            let (width, dash) = match kind {
                Kind::Visible => (0.5, "[] 0 d"),
                Kind::Hidden => (0.25, "[5.67 2.83] 0 d"),
                Kind::Thin => (0.18, "[] 0 d"),
                Kind::Frame => (0.7, "[] 0 d"),
            };
            c += &format!("{:.3} w {dash} {:.3} {:.3} m {:.3} {:.3} l S\n", width * k, a.x * k, a.y * k, b.x * k, b.y * k);
        }
        c += "[] 0 d\n";
        for [a, b, d] in &self.arrows {
            c += &format!("{:.3} {:.3} m {:.3} {:.3} l {:.3} {:.3} l f\n", a.x * k, a.y * k, b.x * k, b.y * k, d.x * k, d.y * k);
        }
        let mut content: Vec<u8> = c.into_bytes();
        for t in &self.texts {
            let bytes = cp1252(&t.text);
            if bytes.is_empty() {
                continue;
            }
            // Helvetica averages about half the text height per letter.
            let width = bytes.len() as f64 * t.size / 0.72 * 0.5;
            let (sin, cos) = t.angle.to_radians().sin_cos();
            let shift = if t.centred { width / 2.0 } else { 0.0 };
            let x = t.at.x - cos * shift;
            let y = t.at.y - sin * shift;
            content.extend_from_slice(
                format!("BT /F1 {:.3} Tf {cos:.5} {sin:.5} {:.5} {cos:.5} {:.3} {:.3} Tm (", t.size * k / 0.72, -sin, x * k, y * k).as_bytes(),
            );
            for b in bytes {
                match b {
                    b'(' | b')' | b'\\' => content.extend_from_slice(&[b'\\', b]),
                    32..=126 => content.push(b),
                    _ => content.extend_from_slice(format!("\\{b:03o}").as_bytes()),
                }
            }
            content.extend_from_slice(b") Tj ET\n");
        }
        let (w, h) = (self.w * k, self.h * k);
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.3} {h:.3}] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>")
                .into_bytes(),
            {
                let mut s = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
                s.extend_from_slice(&content);
                s.extend_from_slice(b"\nendstream");
                s
            },
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
            b"<< /Producer (Nuclear) >>".to_vec(),
        ];
        let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(obj);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
        out
    }

    fn preview(&self) -> Value {
        let lines: Vec<Value> = self
            .lines
            .iter()
            .map(|(a, b, k)| json!([a.x, a.y, b.x, b.y, k.id()]))
            .chain(self.arrows.iter().flat_map(|[a, b, c]| [json!([b.x, b.y, a.x, a.y, "thin"]), json!([a.x, a.y, c.x, c.y, "thin"])]))
            .collect();
        let texts: Vec<Value> =
            self.texts.iter().map(|t| json!({"at": [t.at.x, t.at.y], "size": t.size, "angle": t.angle, "text": t.text, "anchor": if t.centred {"middle"} else {"start"}})).collect();
        json!({"sheet": [self.w, self.h], "sheet_name": self.sheet_name, "scale": self.scale, "views": self.views, "lines": lines, "texts": texts})
    }
}

/// Text in Windows-1252, the PDF's font encoding; letters it lacks become `?`.
fn cp1252(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c as u32 {
            0x20..=0x7E | 0xA0..=0xFF => c as u32 as u8,
            0x20AC => 0x80,
            0x2013 => 0x96,
            0x2014 => 0x97,
            0x2018 => 0x91,
            0x2019 => 0x92,
            0x201C => 0x93,
            0x201D => 0x94,
            0x2022 => 0x95,
            _ => b'?',
        })
        .collect()
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(o) = p.as_object()
        && let Some(k) = o.keys().find(|k| {
            !matches!(k.as_str(), "path" | "sheet" | "scale" | "projection" | "hidden" | "dimensions" | "labels" | "title" | "drawn" | "material")
        })
    {
        return Err(bad(CMD, format!("unknown parameter `{k}`")));
    }
    let path = match p.get("path") {
        None | Some(Value::Null) => None,
        Some(Value::String(v)) if !v.trim().is_empty() && v.len() < 4096 => Some(v.clone()),
        Some(_) => return Err(bad(CMD, "invalid path")),
    };
    let ext = path.as_deref().map(|p| p.rsplit('.').next().unwrap_or("").to_ascii_lowercase());
    if let Some(ext) = &ext
        && !matches!(ext.as_str(), "pdf" | "svg" | "dxf")
    {
        return Err(bad(CMD, "the path must end in .pdf, .svg or .dxf"));
    }
    if let Some(path) = &path {
        solidcraft_io::vfs::check(path).map_err(|e| EngineError::Other(e.to_string()))?;
    }
    let sheet = build(s, p)?;
    let mut result = sheet.preview();
    if let (Some(path), Some(ext)) = (path, ext) {
        let bytes = match ext.as_str() {
            "pdf" => sheet.pdf(),
            "svg" => sheet.svg().into_bytes(),
            _ => sheet.dxf()?.into_bytes(),
        };
        solidcraft_io::write_atomic(std::path::Path::new(&path), &bytes, false).map_err(|e| EngineError::Other(e.to_string()))?;
        result = json!({"path": path, "format": ext, "bytes": bytes.len(), "sheet": result["sheet"], "sheet_name": result["sheet_name"], "scale": result["scale"], "views": result["views"]});
    }
    Ok(result)
}

#[cfg(test)]
#[path = "drawing_sheet_tests.rs"]
mod tests;
