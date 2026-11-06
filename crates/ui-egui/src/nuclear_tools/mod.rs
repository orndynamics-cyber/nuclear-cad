//! Nuclear's making tools, each a window over one read-only command: 3D Print Check
//! (`inspect.print_check`), 2D Drawing (`file.export_drawing`), 2.5D Tool Path (`cam.toolpath`),
//! Stress Study (`inspect.stress`) and What Is Slow (`timeline.timings`). The toolbar's button
//! for each command opens its window; what a window finds is drawn over the view
//! ([`paint`]): overhangs and thin walls ringed, tool paths traced, stress coloured.

pub mod cam;
pub mod drawing;
pub mod perf;
pub mod print;
pub mod start;
pub mod stress;

use egui::Pos2;
use solidcraft_engine::geom::Vec3;

use crate::SolveApp;

/// The open tool windows' state.
#[derive(Default)]
pub struct Tools {
    pub print: Option<print::PrintCheck>,
    pub drawing: Option<drawing::Drawing>,
    pub cam: Option<cam::Cam>,
    pub stress: Option<stress::Stress>,
    pub perf: Option<perf::Perf>,
    /// The Getting Started card and the saved-ago tracking.
    pub start: start::Start,
    /// The display quality the light display replaced, while it is on.
    pub light_previous: Option<String>,
}

/// The command ids whose toolbar buttons open a window here.
pub(crate) fn opens(id: &str) -> bool {
    matches!(id, "inspect.print_check" | "file.export_drawing" | "cam.toolpath" | "inspect.stress" | "timeline.timings" | "view.getting_started")
}

/// Open the window of command `id` (see [`opens`]).
pub(crate) fn open(app: &mut SolveApp, id: &str) {
    match id {
        "inspect.print_check" => app.tools.print = Some(print::PrintCheck::default()),
        "file.export_drawing" => app.tools.drawing = Some(drawing::Drawing::new(app)),
        "cam.toolpath" => app.tools.cam = Some(cam::Cam::new(app)),
        "inspect.stress" => app.tools.stress = Some(stress::Stress::default()),
        "timeline.timings" => app.tools.perf = Some(perf::Perf::default()),
        "view.getting_started" => app.tools.start.open = true,
        _ => {}
    }
}

/// Draw the open windows. Called once per frame.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    print::show(app, ctx);
    drawing::show(app, ctx);
    cam::show(app, ctx);
    stress::show(app, ctx);
    perf::show(app, ctx);
    start::show(app, ctx);
}

/// Draw what the open windows found over the view.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, to_screen: impl Fn(Vec3) -> Option<Pos2>) {
    stress::paint(app, painter, &to_screen);
    print::paint(app, painter, &to_screen);
    cam::paint(app, painter, &to_screen);
}

/// A point from a JSON `[x, y, z]`.
pub(crate) fn point(v: &serde_json::Value) -> Option<Vec3> {
    let a = v.as_array()?;
    let p = Vec3::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?);
    p.is_finite().then_some(p)
}

/// The picked faces' points, in selection order.
pub(crate) fn selected_faces(app: &SolveApp) -> Vec<Vec3> {
    app.session.selection.iter().filter_map(|s| if let solidcraft_engine::Sel::Face { point, .. } = s { Some(*point) } else { None }).collect()
}

/// A ring on the view at `p`, in `colour`.
pub(crate) fn ring(painter: &egui::Painter, p: Pos2, colour: egui::Color32) {
    let t = crate::theme::Tokens::get();
    painter.circle_stroke(p, 11.0, egui::Stroke::new(4.0, t.overlay));
    painter.circle_stroke(p, 11.0, egui::Stroke::new(2.0, colour));
    painter.circle_filled(p, 3.0, colour);
}

/// A number with `decimals` places, in the interface language's style.
pub(crate) fn num(v: f64, decimals: usize) -> String {
    let text = format!("{v:.decimals$}");
    // Languages that write a decimal comma.
    let comma = matches!(crate::i18n::language().split('-').next().unwrap_or(""), "pt" | "ru" | "de" | "fr" | "es" | "it" | "vi");
    if comma { text.replace('.', ",") } else { text }
}
