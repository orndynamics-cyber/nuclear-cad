//! Fillet radius guidance in the Fillet window: for the selected edges, with the window's own
//! fillet type and tangent chain setting, which radii actually build.
//!
//! - A geometric estimate from the faces beside each edge (`guidance::fillet_estimate`) gives
//!   the scale; trials of the real Fillet command on a scratch copy of the design then find the
//!   largest radius that builds, within a time and trial budget (`guidance::search`). Nothing a
//!   trial makes reaches the document, its history or its undo stack.
//! - The search runs on its own thread; a change of selection, type, chain or design cancels it
//!   (its kernel work too, through the preview `Progress`), and a new one starts after a short
//!   pause, so typing and picking stay responsive. The result is kept for the inputs it was for.
//! - The entered radius is tried as well, and the window says whether it built. Nothing ever
//!   changes the radius by itself: Use Suggested and the slider are the user's choice, and any
//!   value can be typed and tried.
//!
//! Variable and spline radii are not searched (the guidance is for one radius), and chamfers
//! are not fillets: the guidance does not run for them.

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::doc::progress::Progress;
use solidcraft_engine::guidance::{Budget, Guidance, Stopped, fillet_estimate, search};

use crate::SolveApp;
use crate::dialogs::Kind;
use crate::ui_kit;

/// How long the inputs must stay the same before a search starts (ms).
const DEBOUNCE_MS: f64 = 300.0;
/// The time a search may take (ms).
const BUDGET_MS: f64 = 4000.0;
/// The most trials of one search.
const MAX_TRIALS: usize = 24;

/// What a running or finished job has found.
#[derive(Clone, Debug, Default)]
pub(crate) struct Found {
    pub guidance: Option<Guidance>,
    /// Trials done so far.
    pub tested: usize,
    pub done: bool,
    pub elapsed_ms: f64,
    /// The analysis itself failed (a kernel failure while trying values).
    pub failed: Option<String>,
}

struct Job {
    key: u64,
    progress: Arc<Progress>,
    shared: Arc<Mutex<Found>>,
}

impl Job {
    fn found(&self) -> Found {
        self.shared.lock().map(|f| f.clone()).unwrap_or_default()
    }
}

#[derive(Default)]
struct State {
    /// The inputs last seen, and since when.
    seen: Option<(u64, f64)>,
    search: Option<Job>,
    /// The entered radius's own trial: (inputs with the radius, whether it built).
    current: Option<Job>,
    current_value: Option<f64>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The Fillet command the window would run, with its radius taken out: what a search is for.
fn base(app: &SolveApp, d: &crate::dialogs::Dialog) -> Option<(String, Value, f64)> {
    let Kind::Fillet { chamfer: false, radius, .. } = &d.kind else { return None };
    // One radius only.
    if d.extra.get("type").and_then(Value::as_str).is_some_and(|t| !matches!(t, "constant" | "g2")) {
        return None;
    }
    let cmds = crate::dialogs::preview_commands(app, d).ok()?;
    let (cmd, params) = cmds.into_iter().find(|(c, _)| c == "solid.fillet")?;
    let r = crate::length_input::eval(&app.session.doc, radius, solidcraft_engine::doc::expr::Kind::Length).ok().filter(|v| v.is_finite());
    Some((cmd, params, r.unwrap_or(f64::NAN)))
}

fn key_of(app: &SolveApp, cmd: &str, params: &Value, radius: Option<f64>) -> u64 {
    let mut p = params.clone();
    if let Value::Object(m) = &mut p {
        m.remove("radius");
        m.remove("name");
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (cmd, p.to_string(), app.session.revision, app.session.uid).hash(&mut h);
    radius.map(f64::to_bits).hash(&mut h);
    h.finish()
}

/// The estimate for the window's picked edges.
fn estimate(app: &SolveApp, d: &crate::dialogs::Dialog) -> Option<f64> {
    let st = app.session.world_state();
    let mut by_body: std::collections::BTreeMap<&str, Vec<usize>> = std::collections::BTreeMap::new();
    for sel in d.inputs.iter().flat_map(|i| &i.items) {
        if let Sel::Edge { body, index, .. } = sel {
            by_body.entry(body.as_str()).or_default().push(*index);
        }
    }
    by_body
        .into_iter()
        .filter_map(|(body, edges)| st.body(body).and_then(|b| fillet_estimate(&b.mesh(), &edges)))
        .fold(None, |a, e| Some(a.map_or(e, |a: f64| a.min(e))))
}

/// One trial: the Fillet command with this radius, on a scratch copy. Built: the command ran
/// and left no feature in error that was not in error before.
fn builds(scratch: &solidcraft_engine::Session, cmd: &str, params: &Value, radius: f64) -> bool {
    let mut s = scratch.scratch();
    let errors = |s: &solidcraft_engine::Session| s.model.results.iter().filter(|r| r.error.is_some()).count();
    let before = errors(&s);
    let mut p = params.clone();
    p["radius"] = json!(format!("{radius} mm"));
    s.execute(cmd, &p).is_ok() && errors(&s) <= before
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_search(scratch: solidcraft_engine::Session, cmd: String, params: Value, est: f64, key: u64) -> Job {
    let progress = Arc::new(Progress::default());
    let shared = Arc::new(Mutex::new(Found::default()));
    let (watch, out) = (progress.clone(), shared.clone());
    let started = std::time::Instant::now();
    let spawned = std::thread::Builder::new().name("fillet guidance".into()).spawn(move || {
        let tick = out.clone();
        let cancel = watch.clone();
        let stop = move || {
            if cancel.is_cancelled() {
                Some(Stopped::Cancelled)
            } else if started.elapsed().as_secs_f64() * 1000.0 > BUDGET_MS {
                Some(Stopped::Budget)
            } else {
                None
            }
        };
        let budget = Budget { trials: MAX_TRIALS, stop: &stop, resolution: 0.03 };
        let g = solidcraft_engine::doc::progress::watch(watch.clone(), || {
            search(est, &budget, &mut |v| {
                let ok = builds(&scratch, &cmd, &params, v);
                if let Ok(mut f) = tick.lock() {
                    f.tested += 1;
                }
                ok
            })
        });
        if let Ok(mut f) = out.lock() {
            f.tested = g.trials.len();
            f.guidance = Some(g);
            f.done = true;
            f.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        }
    });
    if let Err(e) = spawned
        && let Ok(mut f) = shared.lock()
    {
        f.failed = Some(e.to_string());
        f.done = true;
    }
    Job { key, progress, shared }
}

/// No threads on the web: the estimate alone, labelled as such.
#[cfg(target_arch = "wasm32")]
fn spawn_search(_scratch: solidcraft_engine::Session, _cmd: String, _params: Value, est: f64, key: u64) -> Job {
    let shared = Arc::new(Mutex::new(Found {
        guidance: Some(Guidance { estimate: Some(est), stopped: Some(Stopped::Budget), ..Guidance::default() }),
        done: true,
        ..Found::default()
    }));
    Job { key, progress: Arc::new(Progress::default()), shared }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_current(scratch: solidcraft_engine::Session, cmd: String, params: Value, radius: f64, key: u64) -> Job {
    let progress = Arc::new(Progress::default());
    let shared = Arc::new(Mutex::new(Found::default()));
    let (watch, out) = (progress.clone(), shared.clone());
    let started = std::time::Instant::now();
    let spawned = std::thread::Builder::new().name("fillet radius check".into()).spawn(move || {
        let ok = solidcraft_engine::doc::progress::watch(watch, || builds(&scratch, &cmd, &params, radius));
        if let Ok(mut f) = out.lock() {
            let mut g = Guidance::default();
            g.trials.push(solidcraft_engine::guidance::Trial { value: radius, valid: ok });
            f.guidance = Some(g);
            f.tested = 1;
            f.done = true;
            f.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        }
    });
    if let Err(e) = spawned
        && let Ok(mut f) = shared.lock()
    {
        f.failed = Some(e.to_string());
        f.done = true;
    }
    Job { key, progress, shared }
}

#[cfg(target_arch = "wasm32")]
fn spawn_current(scratch: solidcraft_engine::Session, cmd: String, params: Value, radius: f64, key: u64) -> Job {
    let ok = builds(&scratch, &cmd, &params, radius);
    let mut g = Guidance::default();
    g.trials.push(solidcraft_engine::guidance::Trial { value: radius, valid: ok });
    Job {
        key,
        progress: Arc::new(Progress::default()),
        shared: Arc::new(Mutex::new(Found { guidance: Some(g), tested: 1, done: true, ..Found::default() })),
    }
}

/// Once a frame: start, cancel or keep the jobs for the open Fillet window.
pub fn update(app: &SolveApp, ctx: &egui::Context) {
    let Some((d, (cmd, params, radius))) = app.dialog.as_ref().and_then(|d| Some((d, base(app, d)?))) else {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            for job in [s.search.take(), s.current.take()].into_iter().flatten() {
                job.progress.cancel();
            }
            s.seen = None;
        });
        return;
    };
    let key = key_of(app, &cmd, &params, None);
    let now = crate::now_ms();
    let mut busy = false;
    STATE.with(|state| {
        let mut st = state.borrow_mut();
        // A change of inputs cancels the search for the old ones at once.
        if st.seen.map(|(k, _)| k) != Some(key) {
            st.seen = Some((key, now));
            if let Some(job) = st.search.take_if(|j| j.key != key) {
                job.progress.cancel();
            }
        }
        let quiet = st.seen.is_some_and(|(_, since)| now - since >= DEBOUNCE_MS);
        if st.search.is_none()
            && quiet
            && let Some(est) = estimate(app, d)
        {
            st.search = Some(spawn_search(app.session.scratch(), cmd.clone(), params.clone(), est, key));
        }
        // The entered radius: tried by its own job, unless the search already tried it.
        if radius.is_finite() && radius > 0.0 {
            let ckey = key_of(app, &cmd, &params, Some(radius));
            if st.current.as_ref().is_none_or(|j| j.key != ckey) {
                if let Some(old) = st.current.take() {
                    old.progress.cancel();
                }
                if quiet {
                    st.current = Some(spawn_current(app.session.scratch(), cmd.clone(), params.clone(), radius, ckey));
                    st.current_value = Some(radius);
                }
            }
        } else if let Some(old) = st.current.take() {
            old.progress.cancel();
        }
        busy = st.search.as_ref().is_some_and(|j| !j.found().done) || st.current.as_ref().is_some_and(|j| !j.found().done) || !quiet;
    });
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// What the window shows: the search's findings and the entered radius's trial, for the inputs
/// shown now (`None`: no guidance for this window).
pub(crate) type Status = (Option<Found>, Option<(f64, Option<bool>)>);

pub(crate) fn status(app: &SolveApp, d: &crate::dialogs::Dialog) -> Option<Status> {
    let (cmd, params, radius) = base(app, d)?;
    let key = key_of(app, &cmd, &params, None);
    let ckey = key_of(app, &cmd, &params, Some(radius));
    STATE.with(|state| {
        let st = state.borrow();
        let search = st.search.as_ref().filter(|j| j.key == key).map(Job::found);
        let current = radius.is_finite().then(|| {
            let mine = st.current.as_ref().filter(|j| j.key == ckey).map(Job::found);
            let from_job = mine.filter(|f| f.done).and_then(|f| f.guidance).and_then(|g| g.trials.first().map(|t| t.valid));
            let from_search = search.as_ref().and_then(|f| f.guidance.as_ref()).and_then(|g| g.validated(radius));
            (radius, from_job.or(from_search))
        });
        Some((search, current))
    })
}

/// The guidance rows in the Fillet window. Returns a radius the user chose from them (Use
/// Suggested, the slider), which the caller writes into the Radius field.
pub(crate) fn rows(app: &SolveApp, ui: &mut egui::Ui, status: Option<Status>) -> Option<f64> {
    let (search, current) = status?;
    // Shown at the design's display precision (the values tried are still the exact ones).
    let len = |v: f64| crate::prefs::show_mm(app, v, 1);
    let tr = crate::i18n::tr;
    let note = |ui: &mut egui::Ui, text: &str, id: &'static str| {
        ui_kit::text(ui, text, ui_kit::Text::Note(id));
    };
    let mut chosen = None;
    ui_kit::section(ui, "fillet_guidance", "Radius Guidance", true, |ui| {
        match &search {
            None => note(ui, tr("Analyzing selection…"), "fillet_guidance_wait"),
            Some(f) if f.failed.is_some() => {
                note(ui, tr("The analysis could not run; the radius can still be entered and tried."), "fillet_guidance_failed")
            }
            Some(f) if !f.done => {
                note(
                    ui,
                    &crate::i18n::format("Analyzing selection… ({count} values tried)", &[("count", &f.tested.to_string())]),
                    "fillet_guidance_wait",
                );
            }
            Some(f) => {
                let Some(g) = f.guidance.as_ref() else { return };
                match (g.suggested, g.largest_valid) {
                    (Some(s), Some(best)) => {
                        ui.horizontal_wrapped(|ui| {
                            note(ui, &crate::i18n::format("Suggested radius: {value}", &[("value", &len(s))]), "fillet_guidance_suggested");
                            let use_it = ui_kit::button(ui, tr("Use Suggested"), ui_kit::Button::Small);
                            crate::scenario::publish_target("fillet:use_suggested", use_it.rect);
                            if use_it.clicked() {
                                chosen = Some(s);
                            }
                        });
                        note(ui, &crate::i18n::format("Largest validated radius: {value}", &[("value", &len(best))]), "fillet_guidance_largest");
                        match (g.stopped, g.first_invalid_above) {
                            (Some(Stopped::Budget), _) => note(
                                ui,
                                tr("The search stopped at its time budget: this is the largest tested value that built, not a proven maximum."),
                                "fillet_guidance_budget",
                            ),
                            (_, Some(fail)) => note(
                                ui,
                                &crate::i18n::format(
                                    "{value} could not be constructed. Values between the tested ones were not all tried.",
                                    &[("value", &len(fail))],
                                ),
                                "fillet_guidance_boundary",
                            ),
                            _ => note(ui, tr("Every tested value built; larger values were not tried."), "fillet_guidance_open"),
                        }
                        if let Some(low) = g.smallest_valid.filter(|low| *low < s - 1e-9) {
                            note(
                                ui,
                                &crate::i18n::format("Smallest tested radius that built: {value}", &[("value", &len(low))]),
                                "fillet_guidance_low",
                            );
                        }
                        // A slider over the tested range that built: a choice, never a limit.
                        let lo = g.smallest_valid.unwrap_or(s).min(s);
                        if best > lo {
                            let mut v = current.map(|(r, _)| r).filter(|r| r.is_finite()).unwrap_or(s).clamp(lo, best);
                            let before = v;
                            let slider =
                                crate::ui_kit::slider(ui, &mut v, lo..=best, crate::ui_kit::Slider { show_value: false, ..Default::default() });
                            crate::scenario::publish_target("fillet:guidance_slider", slider.rect);
                            if slider.changed() && (v - before).abs() > 1e-12 {
                                chosen = Some(solidcraft_engine::guidance::round_down(v).max(lo));
                            }
                        }
                    }
                    (_, None) => note(
                        ui,
                        tr("No tested radius could be constructed for this selection. Try other edges or another radius; nothing was changed."),
                        "fillet_guidance_none",
                    ),
                    (None, Some(best)) => {
                        note(ui, &crate::i18n::format("Largest validated radius: {value}", &[("value", &len(best))]), "fillet_guidance_largest")
                    }
                }
                if let Some(e) = g.estimate {
                    note(
                        ui,
                        &crate::i18n::format("Estimated limit from the faces beside the edges: about {value}", &[("value", &len(e))]),
                        "fillet_guidance_estimate",
                    );
                }
                note(
                    ui,
                    &crate::i18n::format(
                        "{count} values tried in {seconds} s on a temporary copy",
                        &[("count", &f.tested.to_string()), ("seconds", &format!("{:.1}", f.elapsed_ms / 1000.0))],
                    ),
                    "fillet_guidance_measure",
                );
            }
        }
        match current {
            Some((_, Some(true))) => note(ui, tr("Current radius: valid"), "fillet_guidance_current"),
            Some((_, Some(false))) => {
                ui_kit::text(ui, tr("Current radius: could not be constructed"), ui_kit::Text::Error("fillet_guidance_current"));
            }
            Some((_, None)) => note(ui, tr("Current radius: checking…"), "fillet_guidance_current"),
            None => {}
        }
    });
    chosen
}
