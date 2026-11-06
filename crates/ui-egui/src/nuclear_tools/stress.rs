//! The Stress Study window: faces held fixed and faces loaded (picked in the view, then added),
//! the force, the material and the detail; Run computes `inspect.stress` off the window thread
//! and the part is coloured by stress over the view (blue low, red at the highest), with the
//! highest stress, the largest movement and the safety factor against the material's yield.

use egui::{Color32, Pos2};
use serde_json::{Value, json};
use solidcraft_engine::geom::Vec3;

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

const MATERIALS: [&str; 10] = ["aluminum", "steel", "stainless", "titanium", "brass", "abs", "pla", "petg", "nylon", "wood"];
const DETAIL: [usize; 3] = [20, 32, 48];

pub struct Stress {
    pub fixed: Vec<Vec3>,
    pub load: Vec<Vec3>,
    pub force: [f64; 3],
    pub material: usize,
    pub detail: usize,
    pub show: bool,
    /// The study computing: its revision and where its result comes.
    #[cfg(not(target_arch = "wasm32"))]
    running: Option<std::sync::mpsc::Receiver<Result<Value, String>>>,
    pub result: Option<(u64, Result<Value, String>)>,
}

impl Default for Stress {
    fn default() -> Self {
        Stress {
            fixed: Vec::new(),
            load: Vec::new(),
            force: [0.0, 0.0, -100.0],
            material: 0,
            detail: 1,
            show: true,
            #[cfg(not(target_arch = "wasm32"))]
            running: None,
            result: None,
        }
    }
}

impl Stress {
    pub(crate) fn params(&self) -> Value {
        let pts = |v: &[Vec3]| v.iter().map(|p| json!([p.x, p.y, p.z])).collect::<Vec<_>>();
        json!({
            "fixed": pts(&self.fixed),
            "load": pts(&self.load),
            "force": self.force,
            "material": MATERIALS[self.material.min(MATERIALS.len() - 1)],
            "resolution": DETAIL[self.detail.min(2)],
        })
    }

    fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.running.is_some();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Start the study: off the window thread on the desktop.
    pub(crate) fn run(&mut self, app: &mut SolveApp) {
        let params = self.params();
        let revision = app.session.revision;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let ahead = app.session.ahead();
            let (tx, rx) = std::sync::mpsc::channel();
            let commands = vec![("inspect.stress".to_string(), params.clone())];
            let spawned = std::thread::Builder::new().name("stress study".into()).spawn(move || {
                let reply =
                    ahead.replies(&commands).into_iter().next().unwrap_or_else(|| Err(solidcraft_engine::EngineError::Other("no reply".into())));
                let _ = tx.send(reply.map_err(|e| e.to_string()));
            });
            if spawned.is_ok() {
                self.running = Some(rx);
                self.result = None;
                return;
            }
        }
        let r = app.session.execute("inspect.stress", &params).map_err(|e| e.to_string());
        self.result = Some((revision, r));
    }

    fn poll(&mut self, app: &SolveApp) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rx) = &self.running {
            match rx.try_recv() {
                Ok(r) => {
                    self.result = Some((app.session.revision, r));
                    self.running = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.result = Some((app.session.revision, Err("the study stopped without a result".into())));
                    self.running = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = app;
    }
}

/// Blue (low) through green and yellow to red (high), for `t` in 0…1.
pub(crate) fn heat(t: f64) -> Color32 {
    let t = t.clamp(0.0, 1.0) as f32;
    let stops = [(0.0, [40u8, 80, 220]), (0.33, [40, 190, 210]), (0.55, [70, 200, 90]), (0.75, [240, 210, 50]), (1.0, [225, 45, 40])];
    for w in stops.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if t <= b {
            let k = if b > a { (t - a) / (b - a) } else { 0.0 };
            let mix = |i: usize| (f32::from(ca[i]) + (f32::from(cb[i]) - f32::from(ca[i])) * k).round() as u8;
            return Color32::from_rgb(mix(0), mix(1), mix(2));
        }
    }
    Color32::from_rgb(225, 45, 40)
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut d) = app.tools.stress.take() else { return };
    d.poll(app);
    if d.busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let t = Tokens::get();
    let picked = super::selected_faces(app);
    let mut run = false;
    let title = crate::i18n::tr("tools.stress.title").to_string();
    let closed = ui_kit::Window::new(egui::Id::new("sc_stress"), "inspect", &title).cards(1.5).show_body(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = t.space_6;
        ui_kit::text(ui, crate::i18n::tr("tools.stress.intro"), ui_kit::Text::Hint("stress:intro"));
        for (key, list) in [("fixed", &mut d.fixed), ("load", &mut d.load)] {
            let text = crate::i18n::format(&format!("tools.stress.{key}_count"), &[("count", &list.len().to_string())]);
            ui.horizontal_wrapped(|ui| {
                ui_kit::text(ui, &text, ui_kit::Text::Report(&format!("stress:{key}"), list.is_empty()));
                let add = ui_kit::icon_label_button(ui, crate::i18n::tr(&format!("tools.stress.add_{key}")), "edit", !picked.is_empty(), false);
                crate::scenario::publish_handle(&format!("stress:add_{key}"), add.rect.center());
                if add.clicked() {
                    list.extend(picked.iter().copied());
                }
                let clear = ui_kit::icon_label_button(ui, crate::i18n::tr("tools.stress.clear"), "close", !list.is_empty(), false);
                if clear.clicked() {
                    list.clear();
                }
            });
        }
        ui_kit::row(ui, crate::i18n::tr("tools.stress.force"), |ui| ui_kit::vector3_field(ui, &mut d.force, -1e7..=1e7, " N"));
        let names: Vec<String> = MATERIALS.iter().map(|m| crate::i18n::tr(&format!("tools.stress.material.{m}")).to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        ui_kit::choice_row(ui, crate::i18n::tr("tools.stress.material"), "stress_material", &mut d.material, &names);
        let details = [crate::i18n::tr("tools.stress.coarse"), crate::i18n::tr("tools.stress.normal"), crate::i18n::tr("tools.stress.fine")];
        ui_kit::choice_row(ui, crate::i18n::tr("tools.stress.detail"), "stress_detail", &mut d.detail, &details);
        let ready = !d.fixed.is_empty() && !d.load.is_empty() && !d.busy();
        let b = ui_kit::icon_label_button(ui, crate::i18n::tr("tools.stress.run"), "play", ready, false);
        crate::scenario::publish_handle("stress:run", b.rect.center());
        run = b.clicked();
        if d.busy() {
            ui_kit::text(ui, crate::i18n::tr("tools.stress.running"), ui_kit::Text::Hint("stress:running"));
        }
        ui.separator();
        match &d.result {
            None => {}
            Some((_, Err(e))) => {
                ui_kit::text(ui, &crate::i18n::tr_diagnostic(e), ui_kit::Text::Error("stress:error"));
            }
            Some((revision, Ok(r))) => {
                let sf = r["safety_factor"].as_f64().unwrap_or(0.0);
                let rows = [
                    (
                        "stress:max",
                        crate::i18n::format("tools.stress.max", &[("value", &super::num(r["max_von_mises_mpa"].as_f64().unwrap_or(0.0), 1))]),
                    ),
                    (
                        "stress:move",
                        crate::i18n::format("tools.stress.moves", &[("value", &super::num(r["max_displacement_mm"].as_f64().unwrap_or(0.0), 3))]),
                    ),
                    ("stress:safety", crate::i18n::format("tools.stress.safety", &[("value", &super::num(sf.min(9999.0), 2))])),
                ];
                for (key, text) in rows {
                    ui_kit::text(ui, &text, ui_kit::Text::Report(key, key == "stress:safety" && sf < 1.5));
                }
                let verdict = if sf < 1.0 {
                    "tools.stress.fails"
                } else if sf < 1.5 {
                    "tools.stress.marginal"
                } else {
                    "tools.stress.ok"
                };
                ui_kit::text(ui, crate::i18n::tr(verdict), ui_kit::Text::Note("stress:verdict"));
                if *revision != app.session.revision {
                    ui_kit::text(ui, crate::i18n::tr("tools.stress.stale"), ui_kit::Text::Hint("stress:stale"));
                }
                ui_kit::checkbox(ui, crate::i18n::tr("tools.stress.show"), &mut d.show);
                ui_kit::text(ui, crate::i18n::tr("tools.stress.disclaimer"), ui_kit::Text::Hint("stress:disclaimer"));
            }
        }
    });
    if run {
        d.run(app);
    }
    if !closed {
        app.tools.stress = Some(d);
    }
}

/// The part coloured by stress: each cube's faces that show, far ones first.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, to_screen: &impl Fn(Vec3) -> Option<Pos2>) {
    let Some(d) = &app.tools.stress else { return };
    let t = Tokens::get();
    for (list, colour) in [(&d.fixed, t.text), (&d.load, t.accent)] {
        for p in list {
            if let Some(s) = to_screen(*p) {
                super::ring(painter, s, colour);
            }
        }
    }
    if !d.show {
        return;
    }
    let Some((_, Ok(r))) = &d.result else { return };
    let Some(h) = r["cell_mm"].as_f64().filter(|h| *h > 0.0) else { return };
    let max = r["max_von_mises_mpa"].as_f64().unwrap_or(0.0).max(1e-12);
    let cells: Vec<(Vec3, f64)> = r["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let a = c.as_array()?;
            Some((Vec3::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?), a.get(3)?.as_f64()?))
        })
        .collect();
    let key = |p: Vec3| [(p.x / h).floor() as i64, (p.y / h).floor() as i64, (p.z / h).floor() as i64];
    let filled: std::collections::HashSet<[i64; 3]> = cells.iter().map(|(c, _)| key(*c)).collect();
    let back = app.cam.back();
    let half = h / 2.0;
    let mut quads: Vec<(f64, [Pos2; 4], Color32)> = Vec::new();
    let sides: [(Vec3, [i64; 3]); 6] = [
        (Vec3::new(1.0, 0.0, 0.0), [1, 0, 0]),
        (Vec3::new(-1.0, 0.0, 0.0), [-1, 0, 0]),
        (Vec3::new(0.0, 1.0, 0.0), [0, 1, 0]),
        (Vec3::new(0.0, -1.0, 0.0), [0, -1, 0]),
        (Vec3::new(0.0, 0.0, 1.0), [0, 0, 1]),
        (Vec3::new(0.0, 0.0, -1.0), [0, 0, -1]),
    ];
    for (c, vm) in &cells {
        let k = key(*c);
        for (n, step) in &sides {
            if n.dot(back) <= 0.0 || filled.contains(&[k[0] + step[0], k[1] + step[1], k[2] + step[2]]) {
                continue;
            }
            let u = n.any_perp().normalized().unwrap_or(Vec3::X);
            let v = n.cross(u);
            let centre = *c + *n * half;
            let corners = [centre + (u + v) * half, centre + (u - v) * half, centre - (u + v) * half, centre - (u - v) * half];
            let mut screen = [Pos2::ZERO; 4];
            let mut ok = true;
            for (s, q) in screen.iter_mut().zip(corners) {
                match to_screen(q) {
                    Some(p) => *s = p,
                    None => ok = false,
                }
            }
            if ok {
                quads.push((centre.dot(back), screen, heat(vm / max)));
            }
        }
        if quads.len() > 200_000 {
            break;
        }
    }
    quads.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut mesh = egui::epaint::Mesh::default();
    for (_, q, colour) in quads {
        let base = mesh.vertices.len() as u32;
        for p in q {
            mesh.colored_vertex(p, colour);
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    painter.add(egui::Shape::mesh(mesh));
}
