//! The selection info panel: a small read-out in the view's bottom-left corner that describes
//! what is selected, using the same measurement service as Inspect > Measure
//! (`Session::measure_items`), so both always agree.
//!
//! One edge: its kind, length and, when round, diameter and radius. One face: surface type, area,
//! boundary length, edge count and diameter where it is round. One closed sketch profile:
//! enclosed area (holes subtracted), perimeter and boundary entities. One body: volume, surface
//! area and its world-axis bounding box (labelled as such). Two items: each one, then the minimum
//! distance between the bounded entities, the separation of the supporting lines for parallel
//! straight edges, and the angle where both have a direction. More: how many of each, and totals
//! (a shared edge counts once); no pairwise distance is shown for the whole selection.
//!
//! It is painted, not a window: it never takes the keyboard. A click on its title folds it; the
//! `selection_info` preference turns it off (Preferences > Design).

use egui::{Align2, FontId, Rect, Sense, pos2, vec2};
use serde_json::Value;

use crate::SolveApp;
use crate::i18n::tr;
use crate::theme::Tokens;

const MARGIN: f32 = 12.0;
/// More than this many items: count them, without measuring each one on the window thread.
const MEASURE_AT_MOST: usize = 64;

/// The measurement of the current selection, measured again only when it or the design changes.
fn measured(app: &SolveApp, ctx: &egui::Context) -> Option<Value> {
    let sel = &app.session.selection;
    // A History feature selected is not geometry: nothing to measure (and no error to show).
    if sel.iter().all(|s| matches!(s, solidcraft_engine::Sel::Feature { .. })) {
        return None;
    }
    let key = (app.session.revision, serde_json::to_string(sel).unwrap_or_default());
    let id = egui::Id::new("sc_selection_info");
    if let Some((k, v)) = ctx.data(|d| d.get_temp::<((u64, String), Value)>(id))
        && k == key
    {
        return Some(v);
    }
    let v = if sel.len() > MEASURE_AT_MOST { serde_json::json!({ "count": sel.len(), "aggregate": true }) } else { app.session.measure_items(sel) };
    ctx.data_mut(|d| d.insert_temp(id, (key, v.clone())));
    Some(v)
}

fn curve_word(kind: &str) -> &'static str {
    match kind {
        "line" => "selinfo.line",
        "circle" => "selinfo.circle",
        "arc" => "selinfo.arc",
        _ => "selinfo.curve",
    }
}

/// The rows (label, value) for one measured item.
fn item_rows(app: &SolveApp, it: &Value, rows: &mut Vec<(String, String)>) {
    let mm = |k: &str| it.get(k).and_then(Value::as_f64).map(|v| crate::prefs::show_mm(app, v, 1));
    let mm2 = |k: &str| it.get(k).and_then(Value::as_f64).map(|v| crate::prefs::show_mm(app, v, 2));
    let mut push = |label: &str, value: Option<String>| {
        if let Some(value) = value {
            rows.push((tr(label).to_string(), value));
        }
    };
    let round = |push: &mut dyn FnMut(&str, Option<String>)| {
        push("selinfo.diameter", mm("diameter"));
        push("selinfo.radius", mm("radius"));
    };
    match it.get("type").and_then(Value::as_str) {
        Some("edge" | "sketch_curve") => {
            let kind = it.get("curve").and_then(Value::as_str).unwrap_or("curve");
            push("selinfo.type", Some(tr(curve_word(kind)).to_string()));
            push("selinfo.length", mm("length_mm"));
            round(&mut push);
        }
        Some("face") => {
            if let Some(kind) = it.get("surface").and_then(Value::as_str) {
                push("selinfo.type", Some(tr(&format!("measure.surface_{kind}")).to_string()));
            }
            push("selinfo.area", mm2("area_mm2"));
            push("selinfo.boundary", mm("boundary_length_mm"));
            push("selinfo.edges", it.get("edge_count").and_then(Value::as_u64).map(|n| n.to_string()));
            round(&mut push);
        }
        Some("profile") => {
            push("selinfo.type", Some(tr("selinfo.closed_profile").to_string()));
            push("selinfo.enclosed_area", mm2("area_mm2"));
            push("selinfo.perimeter", mm("perimeter_mm"));
            push("selinfo.boundary_entities", it.get("boundary_count").and_then(Value::as_u64).map(|n| n.to_string()));
            if let Some(holes) = it.get("holes").and_then(Value::as_u64).filter(|n| *n > 0) {
                push("selinfo.holes", Some(holes.to_string()));
            }
        }
        Some("body") => {
            push("selinfo.type", Some(tr("selinfo.body").to_string()));
            match it.get("volume_mm3").and_then(Value::as_f64) {
                Some(v) => push("selinfo.volume", Some(crate::prefs::show_mm(app, v, 3))),
                None => push("selinfo.volume", Some(tr("selinfo.open_body").to_string())),
            }
            push("selinfo.surface_area", mm2("area_mm2"));
            if let Some(b) = it.get("bounding_box_mm").and_then(Value::as_array) {
                let parts: Vec<String> = b.iter().filter_map(Value::as_f64).map(|v| crate::prefs::show_mm(app, v, 1)).collect();
                if parts.len() == 3 {
                    push("selinfo.bounding_box", Some(parts.join(" × ")));
                }
            }
        }
        Some("vertex" | "sketch_point") => {
            let p = &it["position"];
            let c = |i: usize| p.get(i).and_then(Value::as_f64).map(|v| crate::prefs::show_mm_bare(app, v)).unwrap_or_default();
            push("selinfo.position", Some(format!("{}, {}, {}", c(0), c(1), c(2))));
        }
        _ => {}
    }
}

/// The panel's title and rows for a measurement (see the module comment).
pub(crate) fn rows(app: &SolveApp, r: &Value) -> (String, Vec<(String, String)>) {
    let mut rows = Vec::new();
    if let Some(e) = r.get("error").and_then(Value::as_str) {
        return (tr("selinfo.title").to_string(), vec![(String::new(), e.to_string())]);
    }
    if r.get("aggregate").and_then(Value::as_bool) == Some(true) {
        let count = r.get("count").and_then(Value::as_u64).unwrap_or(0);
        let title = crate::i18n::format("selinfo.selected", &[("count", &count.to_string())]);
        for (label, key) in [("selinfo.edges", "edges"), ("selinfo.faces", "faces"), ("selinfo.bodies", "bodies")] {
            if let Some(n) = r.get(key).and_then(Value::as_u64).filter(|n| *n > 0) {
                rows.push((tr(label).to_string(), n.to_string()));
            }
        }
        let total = |key: &str, power: i32| r.get(key).and_then(Value::as_f64).map(|v| crate::prefs::show_mm(app, v, power));
        for (label, key, power) in [
            ("selinfo.total_length", "total_length_mm", 1),
            ("selinfo.total_area", "total_area_mm2", 2),
            ("selinfo.total_volume", "total_volume_mm3", 3),
        ] {
            if let Some(v) = total(key, power) {
                rows.push((tr(label).to_string(), v));
            }
        }
        return (title, rows);
    }
    let items = r.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    if let [one] = items.as_slice() {
        item_rows(app, one, &mut rows);
        return (tr("selinfo.title").to_string(), rows);
    }
    let title = crate::i18n::format("selinfo.selected", &[("count", &items.len().to_string())]);
    for (i, it) in items.iter().enumerate() {
        let mut one = Vec::new();
        item_rows(app, it, &mut one);
        // Each item in one line: its kind and its main size.
        let summary: Vec<String> = one.iter().take(2).map(|(_, v)| v.clone()).collect();
        rows.push((crate::i18n::format("measure.item", &[("number", &(i + 1).to_string())]), summary.join(" · ")));
    }
    if let Some(d) = r.get("distance_mm").and_then(Value::as_f64) {
        rows.push((tr("selinfo.min_distance").to_string(), crate::prefs::show_mm(app, d, 1)));
    }
    if let Some(d) = r.get("line_separation_mm").and_then(Value::as_f64) {
        rows.push((tr("selinfo.line_separation").to_string(), crate::prefs::show_mm(app, d, 1)));
    }
    if let Some(d) = r.get("center_distance").and_then(Value::as_f64) {
        rows.push((tr("selinfo.centre_distance").to_string(), crate::prefs::show_mm(app, d, 1)));
    }
    if let Some(a) = r.get("angle_deg").and_then(Value::as_f64) {
        let decimals = usize::from(app.preferences.angle_decimals);
        rows.push((tr("selinfo.angle").to_string(), format!("{a:.decimals$}°")));
    }
    (title, rows)
}

/// Paint the panel in the bottom-left corner of `view`, clear of panes over the view and of the
/// navigation bar.
pub(crate) fn paint(app: &mut SolveApp, ui: &egui::Ui, painter: &egui::Painter, view: Rect) {
    if !app.preferences.selection_info || app.session.selection.is_empty() {
        return;
    }
    let Some(r) = measured(app, ui.ctx()) else { return };
    let (title, rows) = rows(app, &r);
    let t = Tokens::get();
    let font = FontId::proportional(t.font_caption);
    let row_h = font.size + 5.0;
    let pad = 8.0;
    let collapsed = app.preferences.selection_info_collapsed;
    let label_w = rows.iter().map(|(l, _)| painter.layout_no_wrap(l.clone(), font.clone(), t.text_dim).size().x).fold(0.0f32, f32::max);
    let value_w = rows.iter().map(|(_, v)| painter.layout_no_wrap(v.clone(), font.clone(), t.text).size().x).fold(0.0f32, f32::max);
    let title_w = painter.layout_no_wrap(title.clone(), font.clone(), t.text).size().x + 18.0;
    let w = (label_w + value_w + 14.0).max(title_w).max(150.0) + 2.0 * pad;
    let w = w.min((view.width() - 2.0 * MARGIN).max(80.0));
    let lines = if collapsed { 0.0 } else { rows.len() as f32 };
    let h = pad * 2.0 + row_h * (1.0 + lines);
    let mut panel = Rect::from_min_size(pos2(view.left() + MARGIN, view.bottom() - MARGIN - h), vec2(w, h));
    // Right of any pane over the view's left side (the Browser, a dialog), never under it.
    let panes = crate::shell::covered_rects(app);
    for _ in 0..panes.len().min(32) {
        let Some(pane) = panes.iter().find(|p| p.is_finite() && p.is_positive() && p.intersects(panel)) else { break };
        let x = pane.right() + MARGIN;
        if x + w > view.right() {
            break;
        }
        panel = panel.translate(vec2(x - panel.left(), 0.0));
    }
    // Above the navigation bar where they would meet.
    if let Some(nav) = app.viewport.layout.as_ref().map(|l| l.navigation)
        && panel.intersects(nav.expand(4.0))
    {
        panel = panel.translate(vec2(0.0, nav.top() - 6.0 - panel.bottom()));
    }
    if !(panel.is_finite() && view.contains_rect(panel.shrink(1.0))) {
        return;
    }
    painter.rect(panel, t.radius_sm, t.overlay, t.control_border_stroke(t.border), egui::StrokeKind::Inside);
    crate::scenario::publish_target("viewport:selection_info", panel);
    let inner = panel.shrink(pad);
    let header = Rect::from_min_size(inner.min, vec2(inner.width(), row_h));
    let fold = ui.interact(header, egui::Id::new("sc_selection_info_fold"), Sense::click()).on_hover_text(tr("selinfo.fold_tip"));
    crate::scenario::publish_handle("viewport:selection_info:fold", header.center());
    if fold.clicked() {
        app.preferences.selection_info_collapsed = !collapsed;
    }
    let icon = t.form_section_icon_size;
    crate::ui_kit::disclosure(painter, pos2(header.left() + icon / 2.0, header.center().y), !collapsed, t.text);
    painter.text(pos2(header.left() + icon + 4.0, header.center().y), Align2::LEFT_CENTER, title, font.clone(), t.text);
    if collapsed {
        return;
    }
    let mut y = header.bottom();
    for (label, value) in rows {
        painter.text(pos2(inner.left(), y + row_h / 2.0), Align2::LEFT_CENTER, label, font.clone(), t.text_dim);
        painter.text(pos2(inner.right(), y + row_h / 2.0), Align2::RIGHT_CENTER, value, font.clone(), t.text);
        y += row_h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use solidcraft_engine::Sel;

    fn boxed() -> crate::scenario::Harness {
        let mut h = crate::scenario::Harness::new();
        h.app.run("solid.box", json!({"length": 20, "width": 10, "height": 5})).unwrap();
        h
    }

    fn edge(h: &crate::scenario::Harness, p: [f64; 3]) -> Sel {
        let st = h.app.session.world_state();
        let body = st.bodies.first().unwrap();
        let m = body.mesh();
        let p = solidcraft_engine::geom::Vec3::new(p[0], p[1], p[2]);
        let index = (0..m.edges.len())
            .min_by(|a, b| {
                let d = |i: usize| m.edges[i].windows(2).map(|w| p.dist_to_segment(w[0], w[1])).fold(f64::INFINITY, f64::min);
                d(*a).total_cmp(&d(*b))
            })
            .unwrap();
        Sel::Edge { body: body.name.clone(), index, point: p }
    }

    fn row<'a>(rows: &'a [(String, String)], label: &str) -> Option<&'a str> {
        rows.iter().find(|(l, _)| l == tr(label)).map(|(_, v)| v.as_str())
    }

    #[test]
    fn one_edge_shows_its_kind_and_length() {
        let mut h = boxed();
        let e = edge(&h, [10.0, 0.0, 0.0]);
        h.app.session.selection = vec![e];
        let r = measured(&h.app, &h.ctx).unwrap();
        let (_, rows) = rows(&h.app, &r);
        assert_eq!(row(&rows, "selinfo.type"), Some(tr("selinfo.line")));
        assert_eq!(row(&rows, "selinfo.length"), Some("20.00 mm"));
        h.frames(1);
    }

    #[test]
    fn two_parallel_edges_show_distance_line_separation_and_angle() {
        let h = boxed();
        // Two edges along X: y = 0, z = 0 and y = 10, z = 5.
        let a = edge(&h, [10.0, 0.0, 0.0]);
        let b = edge(&h, [10.0, 10.0, 5.0]);
        let r = h.app.session.measure_items(&[a, b]);
        let d = r["distance_mm"].as_f64().unwrap();
        assert!((d - 125f64.sqrt()).abs() < 1e-9, "{r}");
        assert!((r["line_separation_mm"].as_f64().unwrap() - 125f64.sqrt()).abs() < 1e-9);
        assert!(r["angle_deg"].as_f64().unwrap().abs() < 1e-6);
        let (title, rows) = rows(&h.app, &r);
        assert!(title.contains('2'));
        assert!(row(&rows, "selinfo.min_distance").is_some());
        assert!(row(&rows, "selinfo.line_separation").is_some());
    }

    #[test]
    fn meeting_edges_are_zero_apart_and_skew_edges_use_their_bounded_segments() {
        let h = boxed();
        // Two edges meeting at the corner (0, 0, 0): along X and along Y.
        let x = edge(&h, [10.0, 0.0, 0.0]);
        let y = edge(&h, [0.0, 5.0, 0.0]);
        let r = h.app.session.measure_items(&[x.clone(), y]);
        assert!(r["distance_mm"].as_f64().unwrap().abs() < 1e-9, "{r}");
        assert!((r["angle_deg"].as_f64().unwrap() - 90.0).abs() < 1e-6);
        assert!(r.get("line_separation_mm").is_none(), "not parallel");
        // Skew: the X edge at y = 0, z = 0 and the vertical edge at (20, 10): closest at the
        // X edge's end (20, 0, 0) and (20, 10, 0), 10 apart.
        let z = edge(&h, [20.0, 10.0, 2.5]);
        let r = h.app.session.measure_items(&[x, z]);
        assert!((r["distance_mm"].as_f64().unwrap() - 10.0).abs() < 1e-9, "{r}");
    }

    #[test]
    fn a_face_shows_its_boundary_and_a_body_its_bounding_box() {
        let h = boxed();
        let st = h.app.session.world_state();
        let body = st.bodies.first().unwrap().name.clone();
        let c = solidcraft_engine::geom::Vec3::new(10.0, 5.0, 5.0);
        let b = st.body(&body).unwrap();
        let f = b.body.faces(0.01).unwrap().into_iter().find(|f| f.centroid.dist(c) < 1e-6).unwrap();
        let top = Sel::Face { body: body.clone(), index: f.index, point: c };
        let r = h.app.session.measure_items(&[top]);
        let it = &r["items"][0];
        assert!((it["area_mm2"].as_f64().unwrap() - 200.0).abs() < 1e-6, "{r}");
        assert!((it["boundary_length_mm"].as_f64().unwrap() - 60.0).abs() < 1e-6, "{r}");
        assert_eq!(it["edge_count"].as_u64(), Some(4));
        let r = h.app.session.measure_items(&[Sel::Body { name: body }]);
        let it = &r["items"][0];
        assert!((it["volume_mm3"].as_f64().unwrap() - 1000.0).abs() < 1e-6);
        assert!((it["area_mm2"].as_f64().unwrap() - 700.0).abs() < 1e-6);
        let bb: Vec<f64> = it["bounding_box_mm"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        assert_eq!(bb.len(), 3);
        assert!((bb[0] - 20.0).abs() < 1e-6 && (bb[1] - 10.0).abs() < 1e-6 && (bb[2] - 5.0).abs() < 1e-6);
    }

    #[test]
    fn many_edges_show_a_count_and_one_total_length() {
        let h = boxed();
        let edges = vec![edge(&h, [10.0, 0.0, 0.0]), edge(&h, [0.0, 5.0, 0.0]), edge(&h, [20.0, 5.0, 0.0]), edge(&h, [10.0, 0.0, 0.0])];
        let r = h.app.session.measure_items(&edges);
        assert_eq!(r["aggregate"].as_bool(), Some(true), "{r}");
        assert_eq!(r["count"].as_u64(), Some(3), "a repeated edge counts once");
        assert!((r["total_length_mm"].as_f64().unwrap() - 40.0).abs() < 1e-6);
        assert!(r.get("distance_mm").is_none(), "no pairwise distance for the whole selection");
    }

    #[test]
    fn a_rotated_body_measures_the_same() {
        let mut h = boxed();
        let name = h.app.session.world_state().bodies.first().unwrap().name.clone();
        h.app.run("solid.move", json!({"bodies": [name.clone()], "axis": [1, 1, 0], "angle": "37 deg", "origin": [3, 0, 0]})).unwrap();
        let r = h.app.session.measure_items(&[Sel::Body { name }]);
        let it = &r["items"][0];
        assert!((it["volume_mm3"].as_f64().unwrap() - 1000.0).abs() < 1e-6, "{r}");
        assert!((it["area_mm2"].as_f64().unwrap() - 700.0).abs() < 1e-6);
    }

    #[test]
    fn the_panel_shows_for_a_selection_and_can_be_turned_off() {
        let mut h = boxed();
        h.app.preferences.selection_info = true;
        let e = edge(&h, [10.0, 0.0, 0.0]);
        h.app.session.selection = vec![e];
        h.frames(3);
        assert!(crate::scenario::handle_at("viewport:selection_info:fold").is_some());
        h.app.preferences.selection_info = false;
        h.frames(3);
        assert!(crate::scenario::handle_at("viewport:selection_info:fold").is_none());
    }
}
