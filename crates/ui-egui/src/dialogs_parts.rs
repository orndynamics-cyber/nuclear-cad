//! Insert Part: the standard parts library (screws, bolts, nuts, washers, set screws, pins,
//! bearings) by family, size and length, with the size's table values and a picture of the part.
//! Picking a hole (its wall or rim) seats the part in it with a rigid joint; without one the part
//! goes at the origin. The live preview shows it placed.

use crate::ui_kit::{choice_row, text_row};
use egui::vec2;
use serde_json::{Value, json};
use solidcraft_engine::geom::Vec3;
use solidcraft_engine::{Sel, Session};

use crate::SolveApp;
use crate::dialogs::{Kind, combo, form_row};
use crate::selection::{EDGES, FACES, SelInput};
use crate::theme::Tokens;

/// One family of the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Family {
    pub id: String,
    pub name: String,
    pub standard: String,
    /// Size names and their table rows.
    pub sizes: Vec<(String, Value)>,
    pub lengths: Option<Vec<f64>>,
    /// The drives the family is made with (none: the family is not turned by a recess).
    pub drives: Vec<String>,
    /// The detail levels it is built at (screws only).
    pub details: Vec<String>,
    /// `standard` (dimensions from the named standard) or `generic` (proportions only).
    pub basis: String,
    /// The sizes the standard's tables cover.
    pub range: String,
    /// A head that bears on the seat (not a set screw, nut, washer, pin or bearing).
    pub headed: bool,
}

/// The library as `parts.library` gives it.
pub fn families(v: &Value) -> Vec<Family> {
    v.get("families")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let id = f.get("family")?.as_str()?.to_string();
            let sizes = f
                .get("sizes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|s| Some((s.get("size")?.as_str().map(str::to_string).or_else(|| s.get("size").map(Value::to_string))?, s.clone())))
                .collect();
            Some(Family {
                name: f.get("name").and_then(Value::as_str).unwrap_or(&id).to_string(),
                standard: f.get("standard").and_then(Value::as_str).unwrap_or("").to_string(),
                sizes,
                lengths: f.get("lengths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()),
                drives: strings(f.get("drives")),
                details: strings(f.get("details")),
                basis: f.get("basis").and_then(Value::as_str).unwrap_or("standard").to_string(),
                range: f.get("range").and_then(Value::as_str).unwrap_or("").to_string(),
                headed: f.get("headed").and_then(Value::as_bool).unwrap_or(false),
                id,
            })
        })
        .collect()
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// The drive's name as the window shows it.
fn drive_label(id: &str) -> &'static str {
    match id {
        "hex_socket" => "Hex socket",
        "phillips" => "Phillips",
        "slotted" => "Slotted",
        "torx" => "Torx",
        _ => "External hex",
    }
}

/// The detail levels as the window shows them.
const DETAILS: [(&str, &str); 3] = [("simple", "Lightweight"), ("standard", "Standard"), ("modeled", "Modeled thread")];

/// A family's name in the user's language, by its id in the library: the library's own (English)
/// name for a family the catalogs don't know.
pub(crate) fn family_name(f: &Family) -> String {
    let id = format!("parts.family.{}", f.id);
    match crate::i18n::tr(&id) {
        shown if shown == id => f.name.clone(),
        shown => shown.to_string(),
    }
}

#[derive(Clone, Debug)]
pub struct Pt {
    pub family: usize,
    pub size: usize,
    /// Index into the family's lengths (none: the default length).
    pub length: Option<usize>,
    pub name: String,
    /// The part parameters the picture shows (the texture is kept in egui's memory).
    pub picture: Option<Value>,
    /// The picture being drawn off the window thread, for these parameters.
    pub picture_job: Option<(Value, Pending<Option<egui::ColorImage>>)>,
    /// The library, read once.
    pub lib: Option<Vec<Family>>,
    /// Index into the family's drives.
    pub drive: usize,
    /// Index into [`DETAILS`]: 1 (Standard) by default.
    pub detail: usize,
    /// Go in by the hole's other open end than the one nearest the pick.
    pub other_end: bool,
    /// Turn the part over on its seat.
    pub flip: bool,
    /// Along the seat's normal (a set screw: its depth below the entrance), a length expression.
    pub offset: String,
    /// An ISO 7089 washer under a flat bearing head.
    pub washer: bool,
    /// The last `parts.fit` answer and the parameters it was for.
    pub fit: Option<(Value, Result<Value, String>)>,
    /// The `parts.fit` being worked out off the window thread, for these parameters.
    pub fit_job: Option<(Value, Pending<Result<Value, String>>)>,
}

/// A result worked out on a thread of its own, so a slow part (a modeled thread, a large model
/// to find the hole in) never holds the window still: the dialog shows that it is loading and
/// takes the result the frame it is ready. On the web, where there are no threads, it is worked
/// out at once.
#[derive(Clone)]
pub struct Pending<T>(std::sync::Arc<std::sync::Mutex<Option<T>>>);

impl<T> std::fmt::Debug for Pending<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pending")
    }
}

impl<T: Send + 'static> Pending<T> {
    /// Start `work`; `ctx` is asked to draw again when it is done. `failed` is the answer when
    /// `work` panics or no thread can be started, so a caller never waits for ever (a spinner
    /// that never stops, and the same question never asked again).
    pub fn start(ctx: Option<egui::Context>, name: &str, failed: T, work: impl FnOnce() -> T + Send + 'static) -> Pending<T> {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let fallback = std::sync::Arc::new(std::sync::Mutex::new(Some(failed)));
            let (out, spare) = (slot.clone(), fallback.clone());
            let run = move || {
                let v = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok().or_else(|| spare.lock().ok().and_then(|mut f| f.take()));
                if let (Some(v), Ok(mut o)) = (v, out.lock()) {
                    *o = Some(v);
                }
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            };
            if let Err(e) = std::thread::Builder::new().name(name.to_string()).spawn(run) {
                log::warn!("{name}: no thread ({e})");
                if let (Some(v), Ok(mut o)) = (fallback.lock().ok().and_then(|mut f| f.take()), slot.lock()) {
                    *o = Some(v);
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (ctx, name, failed);
            if let Ok(mut o) = slot.lock() {
                *o = Some(work());
            }
        }
        Pending(slot)
    }

    /// The result, once (`None` while it is still being worked out).
    pub fn take(&self) -> Option<T> {
        self.0.lock().ok().and_then(|mut o| o.take())
    }
}

impl Pt {
    pub fn new() -> Pt {
        Pt {
            family: 0,
            size: 0,
            length: None,
            name: String::new(),
            picture: None,
            lib: None,
            drive: 0,
            detail: 1,
            other_end: false,
            flip: false,
            offset: String::new(),
            washer: false,
            fit: None,
            picture_job: None,
            fit_job: None,
        }
    }

    /// A picture, a fit or the placed part is still being worked out.
    pub fn loading(&self) -> bool {
        self.picture_job.is_some() || self.fit_job.is_some()
    }
}

impl Default for Pt {
    fn default() -> Pt {
        Pt::new()
    }
}

/// The dialog for Insert Part.
pub fn start(_app: &SolveApp, id: &str) -> Option<(Kind, Vec<SelInput>)> {
    matches!(id, "parts.fastener" | "parts.insert").then(|| (Kind::Part(Pt::new()), vec![SelInput::new("Hole (optional)", FACES | EDGES, false)]))
}

fn library(app: &mut SolveApp) -> Vec<Family> {
    app.session.execute("parts.library", &json!({})).map(|v| families(&v)).unwrap_or_default()
}

/// The insert command's parameters for the picks.
pub fn insert_params(lib: &[Family], k: &Pt, hole: Option<&Sel>) -> Result<Value, String> {
    insert_params_on(lib, k, hole, None)
}

/// [`insert_params`] with the circle of the round edge picked as the hole (centre, normal,
/// radius): the part goes on its axis, not at the point the pick landed on along the edge.
pub fn insert_params_on(lib: &[Family], k: &Pt, hole: Option<&Sel>, circle: Option<(Vec3, Vec3, f64)>) -> Result<Value, String> {
    let f = lib.get(k.family).ok_or("the parts library is empty")?;
    let (size, _) = f.sizes.get(k.size).ok_or("pick a size")?;
    let mut p = json!({"family": f.id, "size": size});
    if let Some(l) = k.length.and_then(|i| f.lengths.as_ref().and_then(|ls| ls.get(i))) {
        p["length"] = json!(l);
    }
    if f.drives.len() > 1
        && let Some(d) = f.drives.get(k.drive)
    {
        p["drive"] = json!(d);
    }
    if !f.details.is_empty()
        && k.detail != 1
        && let Some((d, _)) = DETAILS.get(k.detail)
    {
        p["detail"] = json!(d);
    }
    match hole {
        Some(h @ (Sel::Face { point, .. } | Sel::Edge { point, .. })) => {
            p["at"] = json!([point.x, point.y, point.z]);
            if let (Sel::Edge { .. }, Some((c, n, r))) = (h, circle) {
                p["circle"] = json!({"center": [c.x, c.y, c.z], "axis": [n.x, n.y, n.z], "radius": r});
            }
            if k.other_end {
                p["entrance"] = json!("other");
            }
            if k.flip {
                p["flip"] = json!(true);
            }
            if let Ok(v) = k.offset.trim().trim_end_matches("mm").trim().parse::<f64>()
                && v != 0.0
                && v.is_finite()
            {
                p["offset"] = json!(v);
            }
            if k.washer && f.headed {
                p["washer"] = json!(true);
            }
        }
        _ => {
            p["point"] = json!([0.0, 0.0, 0.0]);
            p["direction"] = json!([0.0, 0.0, 1.0]);
        }
    }
    if !k.name.trim().is_empty() {
        p["name"] = json!(k.name.trim());
    }
    Ok(p)
}

/// The circle of a round edge picked as the hole, where the model stands.
fn hole_circle(app: &SolveApp, hole: Option<&Sel>) -> Option<(Vec3, Vec3, f64)> {
    match hole {
        Some(Sel::Edge { body, index, .. }) => crate::dialogs::edge_circle(&app.session, body, *index),
        _ => None,
    }
}

/// Where the Length list opens for a size: the index of the length an insert of it gets when
/// none is asked for, which `parts.library` reports beside the size's table values. The list
/// carries no item of its own for it, so a size whose default is missing opens on the first.
fn default_length(f: &Family, size: usize, lengths: &[f64]) -> usize {
    f.sizes
        .get(size)
        .and_then(|(_, row)| row.get("default_length"))
        .and_then(Value::as_f64)
        .and_then(|d| lengths.iter().position(|l| (*l - d).abs() < 1e-9))
        .unwrap_or(0)
}

/// The parameters the picture of the part alone is drawn from: placed at the origin, and at
/// Standard detail rather than with its thread modeled (the view's live preview shows that).
fn picture_params(p: &Value) -> Value {
    let mut q = p.clone();
    if let Value::Object(m) = &mut q {
        for key in ["at", "entrance", "flip", "offset", "washer", "name"] {
            m.remove(key);
        }
        if m.get("detail").and_then(Value::as_str) == Some("modeled") {
            m.remove("detail");
        }
        m.insert("point".into(), json!([0.0, 0.0, 0.0]));
        m.insert("direction".into(), json!([0.0, 0.0, 1.0]));
    }
    q
}

/// A picture of the part alone.
fn picture(q: &Value) -> Option<egui::ColorImage> {
    let mut s = Session::default();
    s.execute("parts.insert", q).ok()?;
    crate::home::thumbnail(&s)
}

/// The dialog's rows.
pub fn rows(app: &mut SolveApp, ui: &mut egui::Ui, k: &mut Pt, inputs: &[SelInput]) -> bool {
    let t = Tokens::get();
    let lib = match &k.lib {
        Some(l) => l.clone(),
        None => {
            let l = library(app);
            k.lib = Some(l.clone());
            l
        }
    };
    if lib.is_empty() {
        ui.vertical(|ui| {
            crate::ui_kit::text(ui, crate::i18n::tr_label("the parts library is not available"), crate::ui_kit::Text::Note("parts_unavailable"));
        });
        return false;
    }
    let names: Vec<String> =
        lib.iter().map(|f| if f.standard.is_empty() { family_name(f) } else { format!("{} ({})", family_name(f), f.standard) }).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let before = k.family;
    choice_row(ui, "Type", "pt_family", &mut k.family, &refs);
    if k.family != before {
        k.size = 0;
        k.length = None;
    }
    let Some(f) = lib.get(k.family) else { return false };
    if k.family != before {
        k.drive = 0;
    }
    // Where the dimensions come from: a named standard and its range, or generic proportions.
    let basis = if f.basis == "generic" {
        crate::i18n::tr("Generic configurable model: proportions only, not a standard").to_string()
    } else if f.range.is_empty() {
        crate::i18n::format("Dimensions from {standard}", &[("standard", &f.standard)])
    } else {
        crate::i18n::format("Dimensions from {standard}, sizes {range}", &[("standard", &f.standard), ("range", &f.range)])
    };
    ui.vertical(|ui| crate::ui_kit::text(ui, &basis, crate::ui_kit::Text::Note("parts_basis")));
    // Only the drives this family is made with.
    if f.drives.len() > 1 {
        let labels: Vec<&str> = f.drives.iter().map(|d| drive_label(d)).collect();
        k.drive = k.drive.min(labels.len() - 1);
        choice_row(ui, "Drive", "pt_drive", &mut k.drive, &labels);
    }
    if !f.details.is_empty() {
        let labels: Vec<&str> = DETAILS.iter().map(|(_, l)| *l).collect();
        choice_row(ui, "Detail", "pt_detail", &mut k.detail, &labels);
        // Fusion's Modeled box: the thread cut into the shank, in one click (Detail's third level).
        let mut modeled = k.detail == 2;
        crate::ui_kit::checkbox_grid(ui, &mut [("Modeled", &mut modeled)], 2);
        if modeled != (k.detail == 2) {
            k.detail = if modeled { 2 } else { 1 };
        }
        let hint = match k.detail {
            0 => "Head and shank only, for large assemblies: no recess, chamfers or thread",
            2 => "The thread is cut into the shank: heavier, for close-ups and checks",
            _ => "Drive recess and chamfers; the thread is cosmetic (shown, not modeled)",
        };
        ui.vertical(|ui| crate::ui_kit::text(ui, crate::i18n::tr(hint), crate::ui_kit::Text::Note("parts_detail")));
    }
    let sizes: Vec<&str> = f.sizes.iter().map(|s| s.0.as_str()).collect();
    let was_size = k.size;
    choice_row(ui, "Size", "pt_size", &mut k.size, &sizes);
    // Each size has a default length of its own, so a new size resolves the Length list again.
    if k.size != was_size {
        k.length = None;
    }
    if let Some(ls) = &f.lengths {
        let labels: Vec<String> = ls.iter().map(|l| crate::prefs::show_mm(app, *l, 1)).collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let mut i = k.length.unwrap_or_else(|| default_length(f, k.size, ls));
        form_row(ui, "Length", |ui| {
            combo(ui, "pt_len", &refs, &mut i);
            k.length = Some(i);
        });
    }
    text_row(ui, "Name", &mut k.name, crate::i18n::tr("parts.automatic_name"));
    // The part, and its table values. The picture is drawn off the window thread: a part can take
    // a while to build, and the window must never stop while it does. The last picture stays up,
    // marked as loading, until the new one is ready.
    let tex_id = egui::Id::new("sc_part_picture");
    if let Ok(q) = insert_params(&lib, k, None).map(|p| picture_params(&p))
        && k.picture.as_ref() != Some(&q)
        && k.picture_job.as_ref().is_none_or(|(asked, _)| *asked != q)
    {
        let ask = q.clone();
        k.picture_job = Some((q, Pending::start(Some(ui.ctx().clone()), "part picture", None, move || picture(&ask))));
    }
    if let Some((asked, job)) = &k.picture_job
        && let Some(img) = job.take()
    {
        let tex = img.map(|img| ui.ctx().load_texture("sc_part_picture", img, egui::TextureOptions::LINEAR));
        ui.data_mut(|d| match tex {
            Some(t) => {
                d.insert_temp(tex_id, t);
            }
            None => d.remove::<egui::TextureHandle>(tex_id),
        });
        k.picture = Some(asked.clone());
        k.picture_job = None;
    }
    let drawing = k.picture_job.is_some();
    ui.vertical(|ui| {
        match ui.data(|d| d.get_temp::<egui::TextureHandle>(tex_id)) {
            Some(tx) if k.picture.is_some() => {
                // While the next one is drawn, the last picture is shown faded.
                let fade = if drawing { 0.45 } else { 1.0 };
                ui.scope(|ui| {
                    ui.set_opacity(fade);
                    ui.add(egui::Image::new(&tx).fit_to_exact_size(vec2(180.0, 112.0)).corner_radius(t.radius_sm));
                });
            }
            _ if drawing => {}
            _ => {
                crate::ui_kit::text(ui, crate::i18n::tr_label("no picture"), crate::ui_kit::Text::Note("parts_picture"));
            }
        }
        if drawing {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(t.space_14));
                crate::ui_kit::text(ui, crate::i18n::tr("parts.loading_part"), crate::ui_kit::Text::Note("parts_loading"));
            });
        }
    });
    if let Some((_, row)) = f.sizes.get(k.size)
        && let Some(o) = row.as_object()
    {
        // `default_length` picks the Length list's opening value; it is not a dimension.
        for (key, v) in o.iter().filter(|(key, _)| !matches!(key.as_str(), "size" | "default_length")) {
            let label = dimension_label(key).map_or_else(|| key.replace('_', " "), str::to_string);
            form_row(ui, &label, |ui| {
                crate::ui_kit::text(
                    ui,
                    &match (v.as_f64(), v.as_str()) {
                        (Some(x), _) if key.ends_with("angle") => format!("{x}°"),
                        (Some(x), _) => crate::prefs::show_mm(app, x, 1),
                        (None, Some(t)) => t.to_string(),
                        _ => v.to_string(),
                    },
                    crate::ui_kit::Text::Cell,
                );
            });
        }
    }
    let hole = inputs.first().and_then(|i| i.items.first());
    if hole.is_none() {
        ui.vertical(|ui| {
            crate::ui_kit::text(
                ui,
                crate::i18n::tr_label("pick a hole to seat it, or OK places it at the origin"),
                crate::ui_kit::Text::Note("parts_placement"),
            );
        });
        k.fit = None;
        k.fit_job = None;
        return false;
    }
    let mut enter = false;
    crate::ui_kit::section(ui, "part_placement", "Placement", true, |ui| {
        form_row(ui, "Entrance", |ui| {
            let mut end = usize::from(k.other_end);
            crate::ui_kit::segmented(ui, &mut end, &["Nearest end", "Other end"], Default::default());
            k.other_end = end == 1;
        });
        crate::ui_kit::checkbox_grid(ui, &mut [("Flip Direction", &mut k.flip), ("Washer", &mut k.washer)], 2);
        let label = if f.id.starts_with("set_screw") { "Depth" } else { "Offset" };
        form_row(ui, label, |ui| {
            enter |= crate::ui_kit::field(ui, &mut k.offset);
        });
    });
    // What the dimensions say about the fit, for the picks as they are now: worked out off the
    // window thread (finding the hole reads the whole model), the last answer shown meanwhile.
    let circle = hole_circle(app, hole);
    if let Ok(p) = insert_params_on(&lib, k, hole, circle)
        && k.fit.as_ref().is_none_or(|(asked, _)| *asked != p)
        && k.fit_job.as_ref().is_none_or(|(asked, _)| *asked != p)
    {
        let mut scratch = app.session.scratch();
        let ask = p.clone();
        let failed = Err(crate::i18n::tr("parts.fit_failed").to_string());
        let job = Pending::start(Some(ui.ctx().clone()), "part fit", failed, move || {
            scratch.execute("parts.fit", &ask).map_err(|e| crate::dialogs::shown_error(&e.to_string()))
        });
        k.fit_job = Some((p, job));
    }
    if let Some((asked, job)) = &k.fit_job
        && let Some(answer) = job.take()
    {
        k.fit = Some((asked.clone(), answer));
        k.fit_job = None;
    }
    if k.fit_job.is_some() {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(t.space_14));
            crate::ui_kit::text(ui, crate::i18n::tr("parts.finding_seat"), crate::ui_kit::Text::Note("parts_loading"));
        });
    }
    match k.fit.as_ref().map(|(_, a)| a) {
        Some(Ok(v)) => {
            let seat = match v.get("seat").and_then(Value::as_str) {
                Some("counterbore") => "Seats on the counterbore's shoulder",
                Some("countersink") => "Seats in the countersink",
                Some("face") => "Placed on the face at the picked point (no hole)",
                _ => "Seats on the face around the hole",
            };
            crate::ui_kit::text(ui, crate::i18n::tr(seat), crate::ui_kit::Text::Note("parts_seat"));
            for n in v.get("fit").and_then(Value::as_array).into_iter().flatten() {
                // By its message id, in the user's language; the engine's English otherwise.
                let shown = match n.get("id").and_then(Value::as_str) {
                    Some(id) if crate::i18n::tr(id) != id => {
                        let args: Vec<(String, String)> = n
                            .get("args")
                            .and_then(Value::as_object)
                            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
                            .unwrap_or_default();
                        let refs: Vec<(&str, &str)> = args.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                        crate::i18n::format(id, &refs)
                    }
                    _ => n.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
                };
                match n.get("level").and_then(Value::as_str) {
                    Some("error") => crate::ui_kit::text(ui, &shown, crate::ui_kit::Text::Error("parts_fit")),
                    Some("warning") => crate::ui_kit::text(ui, &format!("⚠ {shown}"), crate::ui_kit::Text::Note("parts_fit")),
                    Some("ok") => crate::ui_kit::text(ui, &format!("✓ {shown}"), crate::ui_kit::Text::Note("parts_fit")),
                    _ => crate::ui_kit::text(ui, &shown, crate::ui_kit::Text::Note("parts_fit")),
                };
            }
            crate::ui_kit::text(
                ui,
                crate::i18n::tr("An aligned axis is placement only; the notes above are what the dimensions show."),
                crate::ui_kit::Text::Note("parts_fit_scope"),
            );
        }
        Some(Err(e)) => {
            crate::ui_kit::text(ui, e, crate::ui_kit::Text::Error("parts_fit"));
        }
        None => {}
    }
    enter
}

/// The seat and the axis of the open Insert Part window, drawn over the model: the seat's ring
/// where the part bears, a dashed axis line through it, and the part's origin.
pub(crate) fn draw_seat(painter: &egui::Painter, proj: &crate::viewport::Proj, k: &Pt) {
    let Some((origin, z, point, r)) = seat_marks(k) else { return };
    let t = Tokens::get();
    let stroke = egui::Stroke::new(2.0, t.accent);
    // The ring on the seat plane.
    let (u, v) = {
        let seed = if z.x.abs() < 0.9 { solidcraft_engine::geom::Vec3::X } else { solidcraft_engine::geom::Vec3::Y };
        let u = z.cross(seed).normalized().unwrap_or(seed);
        (u, z.cross(u).normalized().unwrap_or(seed))
    };
    let ring: Vec<egui::Pos2> = (0..=48)
        .filter_map(|i| {
            let a = f64::from(i) * std::f64::consts::TAU / 48.0;
            proj.to_screen(point + (u * a.cos() + v * a.sin()) * (r * 1.6))
        })
        .collect();
    if ring.len() > 2 {
        painter.add(egui::Shape::line(ring, stroke));
    }
    // The axis, dashed, both ways from the origin.
    let reach = r * 8.0 + 10.0;
    if let (Some(a), Some(b)) = (proj.to_screen(origin + z * reach), proj.to_screen(origin - z * reach)) {
        painter.extend(egui::Shape::dashed_line(&[a, b], egui::Stroke::new(1.5, t.accent), 6.0, 4.0));
    }
    if let Some(o) = proj.to_screen(origin) {
        painter.circle_filled(o, 3.5, t.accent);
    }
}

/// The seat of the open Insert Part window, for the viewport: the seat point, its normal, the
/// part's origin and its axis.
pub(crate) fn seat_marks(k: &Pt) -> Option<(solidcraft_engine::geom::Vec3, solidcraft_engine::geom::Vec3, solidcraft_engine::geom::Vec3, f64)> {
    let v = k.fit.as_ref()?.1.as_ref().ok()?;
    let p = |key: &str| -> Option<solidcraft_engine::geom::Vec3> {
        let a = v.get(key)?.as_array()?;
        Some(solidcraft_engine::geom::Vec3::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?))
    };
    let r = v.get("hole_diameter").and_then(Value::as_f64).unwrap_or(4.0) / 2.0;
    Some((p("origin")?, p("z")?, p("point")?, r))
}

/// The commands OK runs.
pub fn commands(app: &SolveApp, k: &Pt, inputs: &[SelInput]) -> Result<Vec<(String, Value)>, String> {
    let lib = match &k.lib {
        Some(l) => l.clone(),
        None => app.session.scratch().execute("parts.library", &json!({})).map(|v| families(&v)).unwrap_or_default(),
    };
    let hole = inputs.first().and_then(|i| i.items.first());
    let p = insert_params_on(&lib, k, hole, hole_circle(app, hole))?;
    // The toolbar's command when the engine has it (same parameters).
    let id = if solidcraft_engine::find_command("parts.fastener").is_some() { "parts.fastener" } else { "parts.insert" };
    Ok(vec![(id.into(), p)])
}

/// The message a size's dimension is labelled with, by its key in the library: "Head height",
/// not `head_height`. A key the library adds later shows as it is until it has one here.
fn dimension_label(key: &str) -> Option<&'static str> {
    Some(match key {
        "across_flats" => "parts.dimension.across_flats",
        "bore" => "parts.dimension.bore",
        "countersink_angle" => "parts.dimension.countersink_angle",
        "d" => "parts.dimension.d",
        "head_diameter" => "parts.dimension.head_diameter",
        "head_height" => "parts.dimension.head_height",
        "height" => "parts.dimension.height",
        "inner" => "parts.dimension.inner",
        "outer" => "parts.dimension.outer",
        "phillips" => "parts.dimension.phillips",
        "pitch" => "parts.dimension.pitch",
        "point_diameter" => "parts.dimension.point_diameter",
        "slot_width" => "parts.dimension.slot_width",
        "socket" => "parts.dimension.socket",
        "socket_depth" => "parts.dimension.socket_depth",
        "thickness" => "parts.dimension.thickness",
        "torx" => "parts.dimension.torx",
        "width" => "parts.dimension.width",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_engine::geom::Vec3;

    fn lib() -> Vec<Family> {
        families(&json!({"families": [
            {"family": "socket_head_cap_screw", "name": "Socket Head Cap Screw", "standard": "ISO 4762",
             "sizes": [{"size": "M5", "head_diameter": 8.5, "default_length": 16},
                       {"size": "M6", "head_diameter": 10, "default_length": 20}], "lengths": [10, 16, 20]},
            {"family": "bearing", "name": "Deep Groove Ball Bearing", "standard": "", "sizes": [{"size": "608", "bore": 8}], "lengths": null},
        ]}))
    }

    #[test]
    fn library_rows_parse() {
        let l = lib();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].sizes[1].0, "M6");
        assert_eq!(l[0].lengths.as_deref(), Some(&[10.0, 16.0, 20.0][..]));
        assert!(l[1].lengths.is_none());
    }

    /// The library's families are named in the user's language, and a family the catalogs
    /// don't know keeps the library's name.
    #[test]
    fn family_names_follow_the_language() {
        let l = families(&solidcraft_engine::Session::default().execute("parts.library", &json!({})).unwrap());
        assert!(l.len() >= 7, "{}", l.len());
        let _german = crate::i18n::scope("de");
        for f in &l {
            assert_ne!(family_name(f), f.name, "{}", f.id);
        }
        let unknown = Family {
            id: "spring".into(),
            name: "Spring".into(),
            standard: String::new(),
            sizes: vec![],
            lengths: None,
            drives: vec![],
            details: vec![],
            basis: "standard".into(),
            range: String::new(),
            headed: false,
        };
        assert_eq!(family_name(&unknown), "Spring");
    }

    /// The Length list is lengths only: it opens on the size's default rather than on an item
    /// called “Default”, and a size that reports none opens on the first length.
    #[test]
    fn the_length_list_opens_on_the_size_s_default() {
        let l = lib();
        let ls = l[0].lengths.clone().unwrap_or_default();
        assert_eq!(default_length(&l[0], 0, &ls), 1, "M5 opens on 16");
        assert_eq!(default_length(&l[0], 1, &ls), 2, "M6 opens on 20");
        assert_eq!(default_length(&l[1], 0, &ls), 0, "a size without one opens on the first length");
        assert_eq!(default_length(&l[0], 99, &ls), 0, "so does a size that is not there");
    }

    /// A hole pick seats the part (`at`); without one it goes to the origin along Z.
    #[test]
    fn insert_params_for_picks() {
        let l = lib();
        let k = Pt { family: 0, size: 1, length: Some(2), ..Pt::new() };
        let hole = Sel::Face { body: "Body1".into(), index: 3, point: Vec3::new(5.0, 0.0, 10.0) };
        let p = insert_params(&l, &k, Some(&hole)).unwrap();
        assert_eq!(p, json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20.0, "at": [5.0, 0.0, 10.0]}));
        let k = Pt { family: 1, size: 0, length: None, name: "Front bearing".into(), ..Pt::new() };
        let p = insert_params(&l, &k, None).unwrap();
        assert_eq!(p["point"], json!([0.0, 0.0, 0.0]));
        assert_eq!(p["name"], "Front bearing");
        assert!(p.get("length").is_none());
        assert!(insert_params(&[], &k, None).is_err());
    }

    /// A plate 40 x 30 x 10 with a Ø6.4 through hole at (20, 15) on its top, and the Insert
    /// Fastener dialog with the hole's top rim picked at `at`.
    fn rim_dialog(at: Vec3) -> (SolveApp, crate::dialogs::Dialog) {
        let mut app = SolveApp::new(Session::default(), Default::default());
        app.session.execute("solid.box", &json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"})).unwrap();
        app.session.execute("solid.hole", &json!({"position": [20, 15, 10], "diameter": 6.4})).unwrap();
        let mut d = crate::dialogs::Dialog::for_command(&app, "parts.fastener").expect("Insert Fastener has a dialog");
        let edge = crate::dialogs::edge_sel(&app.session, at).expect("the rim is an edge");
        d.inputs[0].items = vec![edge];
        (app, d)
    }

    /// A round edge picked as the hole puts the part on the hole's axis: the command carries the
    /// edge's circle, and the seat's origin is the hole's centre, not the point picked on the rim.
    #[test]
    fn a_picked_rim_puts_the_part_on_the_hole_s_axis() {
        let (app, d) = rim_dialog(Vec3::new(23.2, 15.0, 10.0));
        let cmds = crate::dialogs::preview_commands(&app, &d).unwrap();
        let (id, p) = cmds.first().unwrap();
        assert_eq!(id, "parts.fastener");
        let c = &p["circle"];
        assert!((c["center"][0].as_f64().unwrap() - 20.0).abs() < 1e-6 && (c["radius"].as_f64().unwrap() - 3.2).abs() < 1e-6, "{p}");
        let fit = app.session.scratch().execute("parts.fit", p).unwrap();
        assert!((fit["origin"][0].as_f64().unwrap() - 20.0).abs() < 1e-3 && (fit["origin"][1].as_f64().unwrap() - 15.0).abs() < 1e-3, "{fit}");
    }

    /// The live preview shows the part where OK puts it: in its hole, not at the origin of its
    /// own frame.
    #[test]
    fn the_preview_shows_the_part_in_its_hole() {
        let (app, d) = rim_dialog(Vec3::new(20.0, 18.2, 10.0));
        assert!(d.previews());
        let cmds = crate::dialogs::preview_commands(&app, &d).unwrap();
        let colors = crate::preview::Colors { body: [1; 4], added: [2; 4], new_body: [3; 4], removed: [4; 4], edge: [5; 4], ghost: false };
        let built = crate::preview::compute(&app.session, &cmds, colors).expect("the part previews");
        let b = built.bounds;
        let mid = (b.min + b.max) * 0.5;
        assert!((mid.x - 20.0).abs() < 0.05 && (mid.y - 15.0).abs() < 0.05, "{b:?}");
        // The head stands on the plate's top; the shank goes down into the hole.
        assert!(b.max.z > 10.5 && b.min.z < 9.0, "{b:?}");
    }

    /// The picture and the fit are worked out off the window thread: asking for them returns at
    /// once, and the answer comes when it is ready.
    #[test]
    fn slow_work_is_done_off_the_window_thread() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let job = Pending::start(None, "test", 0, move || {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
            7
        });
        assert_eq!(job.take(), None, "still working: nothing yet, and the caller was not held");
        tx.send(()).unwrap();
        let t0 = std::time::Instant::now();
        let got = loop {
            if let Some(v) = job.take() {
                break Some(v);
            }
            if t0.elapsed().as_secs() > 5 {
                break None;
            }
            std::thread::yield_now();
        };
        assert_eq!(got, Some(7));
        assert_eq!(job.take(), None, "taken once");
    }

    /// Work that panics answers with the failure value instead of leaving the dialog waiting.
    #[test]
    fn work_that_panics_still_answers() {
        let job: Pending<Result<u32, String>> = Pending::start(None, "test", Err("failed".into()), || panic!("kernel"));
        let t0 = std::time::Instant::now();
        let got = loop {
            if let Some(v) = job.take() {
                break Some(v);
            }
            if t0.elapsed().as_secs() > 5 {
                break None;
            }
            std::thread::yield_now();
        };
        assert_eq!(got, Some(Err("failed".to_string())));
    }

    /// Every dimension the library gives for a size is labelled in words, in each family.
    #[test]
    fn every_library_dimension_has_a_label_in_words() {
        let mut s = solidcraft_engine::Session::default();
        let l = families(&s.execute("parts.library", &json!({})).unwrap());
        assert!(l.len() >= 7, "{}", l.len());
        for f in &l {
            for (size, row) in &f.sizes {
                for key in row.as_object().into_iter().flat_map(|o| o.keys()).filter(|k| !matches!(k.as_str(), "size" | "default_length")) {
                    let label = dimension_label(key).map(crate::i18n::tr);
                    assert!(
                        label.is_some_and(|l| l.starts_with(char::is_uppercase) && !l.contains('_') && !l.starts_with("parts.")),
                        "{} {size}: {key} is labelled {label:?}",
                        f.name
                    );
                }
            }
        }
    }
}
