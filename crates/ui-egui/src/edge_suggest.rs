//! Selection suggestions in the Fillet (and Chamfer) window: from a few picked examples, or a
//! direct rule, the other edges that follow the same geometric rule, previewed in a cyan dashed
//! overlay for the user to review, correct and accept.
//!
//! - Recognition is `solidcraft_engine::recognize`: model-space geometry only (edges, faces,
//!   their surfaces and adjacency), no camera, network or trained model. Orbiting never changes a
//!   result.
//! - Auto Recognize updates the suggestions as examples are added or removed; Recognize asks once.
//!   A body's analysis is cached by model revision, so a click only filters it.
//! - Suggestions are never selections: Accept Suggestions adds them to the Edges field (exactly
//!   those, without tangent-chain growth, which stays the Fillet's own explicit option); Dismiss
//!   drops them and keeps every hand pick. With Reject by Clicking on, a click on a cyan edge
//!   rejects it (and a click on a rejected one brings it back); off, a click on a suggestion picks
//!   it as one more example. Rejections last while the window is open.
//! - When the entered radius fails, each accepted group is tried alone on a temporary copy, and a
//!   group that cannot be built at that radius is named and drawn in the error colour. Nothing is
//!   removed from the selection.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::geom::Vec3;
use solidcraft_engine::recognize::{self, Answer, Facts, Kind, Reason, Request, Role, Rule, Scope, Target};

use crate::SolveApp;
use crate::dialogs::Dialog;
use crate::ui_kit;

const RULES: [(&str, Rule); 6] = [
    ("Infer from examples", Rule::Infer),
    ("Select Parallel Edges", Rule::Parallel),
    ("Select Edges Normal to Plane", Rule::NormalToPlane),
    ("Select Edges Parallel to Plane", Rule::ParallelToPlane),
    ("Select Matching Corners", Rule::MatchingCorners),
    ("Select Pattern Instances", Rule::PatternInstances),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum RefChoice {
    #[default]
    Examples,
    Picked,
    DesignX,
    DesignY,
    DesignZ,
    ComponentZ,
}

const REFS: [(&str, RefChoice); 6] = [
    ("From the examples", RefChoice::Examples),
    ("Picked edge or face", RefChoice::Picked),
    ("Design X", RefChoice::DesignX),
    ("Design Y", RefChoice::DesignY),
    ("Design Z", RefChoice::DesignZ),
    ("Component Z", RefChoice::ComponentZ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum ScopeChoice {
    #[default]
    Body,
    Feature,
    MeetingFace,
    FaceBoundary,
}

const SCOPES: [(&str, ScopeChoice); 4] = [
    ("Whole body", ScopeChoice::Body),
    ("Same feature", ScopeChoice::Feature),
    ("Edges meeting the picked face", ScopeChoice::MeetingFace),
    ("Boundary of the picked face", ScopeChoice::FaceBoundary),
];

/// A recognition result, for the inputs it was made from.
struct Shown {
    key: u64,
    body: String,
    target: Target,
    answer: Answer,
    facts: Arc<Facts>,
    /// The examples, as indices on `body`.
    examples: Vec<usize>,
    elapsed_ms: f64,
}

/// A radius check of the accepted groups, one trial each.
struct GroupCheck {
    key: u64,
    progress: Arc<solidcraft_engine::doc::progress::Progress>,
    /// Per group: label and whether it built (None: not tried yet).
    results: Arc<Mutex<Vec<(String, Option<bool>)>>>,
}

#[derive(Default)]
struct State {
    /// A Fillet window was open last frame.
    open: bool,
    /// Auto Recognize (kept for the rest of the run).
    auto: bool,
    rule: usize,
    reference: RefChoice,
    picked: Option<Sel>,
    picking: bool,
    /// Clicks on suggested edges reject them (and restore rejected ones) instead of picking.
    rejecting: bool,
    scope: ScopeChoice,
    /// Recognize was pressed: run once for the current inputs.
    once: bool,
    /// Inputs whose suggestions were dismissed (Auto Recognize waits for a change).
    dismissed: Option<u64>,
    shown: Option<Shown>,
    /// The alternative the user chose, by kind (kept as the result is recomputed).
    chosen: Option<Kind>,
    /// Related groups the user included.
    include: BTreeSet<Reason>,
    excluded: BTreeSet<(String, usize)>,
    /// What Accept Suggestions added (not examples), in groups for the radius check.
    accepted: Vec<(String, Vec<Sel>)>,
    facts: HashMap<String, (u64, Arc<Facts>)>,
    check: Option<GroupCheck>,
    /// The last recognition's time (ms), for the window and the control channel.
    last_ms: Option<f64>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn applies(d: &Dialog) -> bool {
    matches!(d.kind, crate::dialogs::Kind::Fillet { .. })
}

fn same(a: &Sel, b: &Sel) -> bool {
    crate::selection::same_item(a, b)
}

/// The facts of a body, from the cache when the model has not changed.
fn facts(app: &SolveApp, st: &mut State, body: &str) -> Option<Arc<Facts>> {
    let rev = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (app.session.revision, app.session.uid).hash(&mut h);
        h.finish()
    };
    if let Some((k, f)) = st.facts.get(body)
        && *k == rev
    {
        return Some(f.clone());
    }
    let world = app.session.world_state();
    let b = world.body(body)?;
    let f = Arc::new(recognize::analyse_body(b));
    st.facts.retain(|_, (k, _)| *k == rev);
    st.facts.insert(body.to_owned(), (rev, f.clone()));
    Some(f)
}

fn sel_body(s: &Sel) -> Option<&str> {
    match s {
        Sel::Edge { body, .. } | Sel::Face { body, .. } | Sel::Vertex { body, .. } => Some(body),
        _ => None,
    }
}

/// The hand-picked examples: the window's picks less what was accepted from suggestions.
fn examples(d: &Dialog, st: &State) -> Vec<Sel> {
    let accepted = |x: &Sel| st.accepted.iter().any(|(_, g)| g.iter().any(|a| same(a, x)));
    let picks: Vec<Sel> =
        if d.picked_edges.is_empty() { d.inputs.first().map(|i| i.items.clone()).unwrap_or_default() } else { d.picked_edges.clone() };
    picks.into_iter().filter(|x| matches!(x, Sel::Edge { .. } | Sel::Face { .. }) && !accepted(x)).collect()
}

/// The body to look at and what kind of entity: the last example's (or the picked reference's).
fn target_of(ex: &[Sel], picked: Option<&Sel>) -> Option<(String, Target)> {
    let last = ex.last().or(picked)?;
    let body = sel_body(last)?.to_owned();
    let on: Vec<&Sel> = ex.iter().filter(|x| sel_body(x) == Some(&body)).collect();
    let target = if !on.is_empty() && on.iter().all(|x| matches!(x, Sel::Face { .. })) { Target::Faces } else { Target::Edges };
    Some((body, target))
}

fn index_of(s: &Sel) -> Option<usize> {
    match s {
        Sel::Edge { index, .. } | Sel::Face { index, .. } => Some(*index),
        _ => None,
    }
}

/// The direction a reference stands for, on the body `body`.
fn reference_dir(app: &SolveApp, st: &mut State, body: &str) -> Option<Vec3> {
    match st.reference {
        RefChoice::Examples => None,
        RefChoice::DesignX => Some(Vec3::X),
        RefChoice::DesignY => Some(Vec3::Y),
        RefChoice::DesignZ => Some(Vec3::Z),
        RefChoice::ComponentZ => {
            // A placed component's Z: its placement's third column. A body outside every
            // component: the design's Z.
            let world = app.session.world_state();
            let b = world.body(body)?;
            if b.source_name.is_some() {
                let m = b.source_transform;
                Vec3::new(m[0][2], m[1][2], m[2][2]).normalized()
            } else {
                Some(Vec3::Z)
            }
        }
        RefChoice::Picked => {
            let picked = st.picked.clone()?;
            let f = facts(app, st, sel_body(&picked)?)?;
            match picked {
                Sel::Edge { index, .. } => match f.edges.get(index)?.curve {
                    recognize::Curve::Line { dir } => Some(dir),
                    recognize::Curve::Circle { axis, .. } => Some(axis),
                    recognize::Curve::Other => None,
                },
                Sel::Face { index, .. } => f.faces.get(index)?.dir,
                _ => None,
            }
        }
    }
}

fn inputs_key(app: &SolveApp, st: &State, ex: &[Sel], body: &str, target: Target) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (app.session.revision, app.session.uid, body, target == Target::Faces).hash(&mut h);
    for x in ex {
        (sel_body(x), index_of(x)).hash(&mut h);
    }
    (st.rule, st.reference, st.scope).hash(&mut h);
    st.picked.as_ref().map(|p| (sel_body(p).map(str::to_owned), index_of(p))).hash(&mut h);
    h.finish()
}

/// Recompute when the inputs changed (and recognition is wanted), or drop a stale result.
fn refresh(app: &SolveApp, d: &Dialog, st: &mut State) {
    let ex = examples(d, st);
    let Some((body, target)) = target_of(&ex, st.picked.as_ref().filter(|_| st.reference == RefChoice::Picked)) else {
        st.shown = None;
        st.once = false;
        return;
    };
    let key = inputs_key(app, st, &ex, &body, target);
    if st.shown.as_ref().is_some_and(|s| s.key == key) {
        st.once = false;
        return;
    }
    // A result for other inputs is stale.
    st.shown = None;
    let wanted = st.once || (st.auto && st.dismissed != Some(key));
    if !wanted {
        return;
    }
    st.once = false;
    st.dismissed = None;
    let started = crate::now_ms();
    let Some(f) = facts(app, st, &body) else { return };
    let mut req = Request::new(target, RULES.get(st.rule).map_or(Rule::Infer, |r| r.1), Vec::new());
    req.examples = ex.iter().filter(|x| sel_body(x) == Some(&body)).filter_map(index_of).collect();
    if target == Target::Edges {
        let edges_only: Vec<usize> = ex.iter().filter(|x| sel_body(x) == Some(&body) && matches!(x, Sel::Edge { .. })).filter_map(index_of).collect();
        req.examples = edges_only;
    }
    req.reference = reference_dir(app, st, &body);
    let face = match &st.picked {
        Some(Sel::Face { body: b, index, .. }) if *b == body => Some(*index),
        _ => None,
    };
    req.scope = match (st.scope, face) {
        (ScopeChoice::Feature, _) => Scope::Feature,
        (ScopeChoice::MeetingFace, Some(f)) => Scope::MeetingFace(f),
        (ScopeChoice::FaceBoundary, Some(f)) => Scope::FaceBoundary(f),
        _ => Scope::Body,
    };
    let answer = recognize::recognize(&f, &req);
    let elapsed_ms = crate::now_ms() - started;
    st.last_ms = Some(elapsed_ms);
    st.shown = Some(Shown { key, body, target, answer, facts: f, examples: req.examples, elapsed_ms });
}

/// The alternative shown: the user's choice when it is still offered, else the first.
fn chosen<'a>(st: &State, s: &'a Shown) -> Option<&'a recognize::Alternative> {
    st.chosen.and_then(|k| s.answer.alternatives.iter().find(|a| a.kind == k)).or_else(|| s.answer.alternatives.first())
}

/// One suggested entity: what Accept adds, and the polylines that preview it.
struct Item {
    index: usize,
    sel: Sel,
    reason: Option<Reason>,
}

/// The suggestions shown now: the chosen alternative's main group and the included related
/// groups, less what is already in the field and what was rejected. `excluded`: also list the
/// rejected ones (for their faint overlay).
fn items(d: &Dialog, st: &State, excluded: bool) -> Vec<(Item, bool)> {
    let Some(s) = &st.shown else { return Vec::new() };
    let Some(alt) = chosen(st, s) else { return Vec::new() };
    let field: Vec<Sel> = d.inputs.first().map(|i| i.items.clone()).unwrap_or_default();
    let mut out = Vec::new();
    for g in &alt.groups {
        let on = g.role == Role::Main || g.reason.is_some_and(|r| st.include.contains(&r));
        if !on {
            continue;
        }
        for &i in &g.items {
            let sel = match s.target {
                Target::Faces => {
                    let Some(face) = s.facts.faces.get(i) else { continue };
                    Sel::Face { body: s.body.clone(), index: i, point: face.point }
                }
                _ => {
                    let Some(e) = s.facts.edges.get(i) else { continue };
                    Sel::Edge { body: s.body.clone(), index: i, point: e.mid }
                }
            };
            if s.examples.contains(&i) || field.iter().any(|x| same(x, &sel)) {
                continue;
            }
            let rejected = st.excluded.contains(&(s.body.clone(), i));
            if rejected && !excluded {
                continue;
            }
            out.push((Item { index: i, sel, reason: g.reason }, rejected));
        }
    }
    out
}

/// Once a frame: reset when the window closes, recompute when the inputs change, and keep the
/// radius check of the accepted groups.
pub fn update(app: &SolveApp, ctx: &egui::Context) {
    let Some(d) = app.dialog.as_ref().filter(|d| applies(d)) else {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.open {
                let auto = s.auto;
                if let Some(c) = s.check.take() {
                    c.progress.cancel();
                }
                *s = State { auto, ..State::default() };
            }
        });
        return;
    };
    let busy = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.open = true;
        refresh(app, d, &mut st);
        check_groups(app, d, &mut st)
    });
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::InsideCorners => "Inside corners",
        Kind::OutsideCorners => "Outside corners",
        Kind::InsideCornersAnyHeight => "Inside corners, any height",
        Kind::OutsideCornersAnyHeight => "Outside corners, any height",
        Kind::AllParallel => "All parallel edges",
        Kind::NormalToPlane => "Edges normal to the plane",
        Kind::ParallelToPlane => "Edges parallel to the plane",
        Kind::MatchingCircles => "Matching circular edges",
        Kind::CirclesAnyHeight => "Circular edges, any height",
        Kind::MatchingEdges => "Matching edges",
        Kind::PatternInstances => "Pattern instances",
        Kind::CongruentCopies => "Identical copies",
        Kind::MatchingFaces => "Matching faces",
        Kind::FacesSameOrientation => "Faces facing the same way",
        Kind::MatchingVertices => "Matching vertices",
        Kind::VerticesSameValence => "Vertices with the same corner type",
    }
}

fn group_label(r: Reason) -> &'static str {
    match r {
        Reason::CylindricalWall => "Junctions with a curved wall",
        Reason::OtherWalls => "Corners between other surfaces",
        Reason::OtherAngle => "Corners at another angle",
    }
}

fn reason_text(r: Reason) -> &'static str {
    match r {
        Reason::CylindricalWall => "Same direction and height; one adjacent wall is cylindrical.",
        Reason::OtherWalls => "Same direction and height; the adjacent walls are other surface types.",
        Reason::OtherAngle => "Same direction, height and walls; the walls meet at another angle.",
    }
}

fn fmt_dir(v: Vec3) -> String {
    format!("({:.2}, {:.2}, {:.2})", v.x, v.y, v.z)
}

/// The suggestion rows under the Edges field.
pub(crate) fn rows(ui: &mut egui::Ui, d: &mut Dialog) {
    if !applies(d) {
        return;
    }
    let tr = crate::i18n::tr;
    STATE.with(|state| {
        let mut st = state.borrow_mut();
        ui_kit::section(ui, "edge_suggestions", "Suggestions", true, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut auto = st.auto;
                let r = ui_kit::checkbox(ui, tr("Auto Recognize"), &mut auto);
                crate::scenario::publish_target("suggest:auto", r.rect);
                if r.changed() {
                    st.auto = auto;
                    st.dismissed = None;
                }
                let b = ui_kit::button(ui, tr("Recognize"), ui_kit::Button::Small)
                    .on_hover_text(tr("Find the edges that follow the same rule as the current selection, once"));
                crate::scenario::publish_target("suggest:recognize", b.rect);
                if b.clicked() {
                    st.once = true;
                    st.dismissed = None;
                    st.shown = None;
                }
            });
            // What the rule measured along: never the camera.
            let direction = st.shown.as_ref().and_then(|s| s.answer.direction);
            if let Some(dir) = direction {
                let source = match st.reference {
                    RefChoice::Examples => tr("the examples' direction"),
                    RefChoice::Picked => tr("the picked reference"),
                    RefChoice::DesignX => tr("design X"),
                    RefChoice::DesignY => tr("design Y"),
                    RefChoice::DesignZ => tr("design Z"),
                    RefChoice::ComponentZ => tr("component Z"),
                };
                ui_kit::text(
                    ui,
                    &crate::i18n::format("Measured along {source} {dir}", &[("source", source), ("dir", &fmt_dir(dir))]),
                    ui_kit::Text::Note("suggest_direction"),
                );
            }
            let shown_items = items(d, &st, false);
            let selected = d.inputs.first().map_or(0, |i| i.items.len());
            let counts = crate::i18n::format(
                "{selected} selected · {suggested} suggested",
                &[("selected", &selected.to_string()), ("suggested", &shown_items.len().to_string())],
            );
            let r = ui_kit::text(ui, &counts, ui_kit::Text::Note("suggest_counts"));
            crate::scenario::publish_target("suggest:counts", r.rect);
            if let Some(ms) = st.shown.as_ref().map(|s| s.elapsed_ms) {
                r.on_hover_text(crate::i18n::format("Found in {ms} ms", &[("ms", &format!("{ms:.1}"))]));
            }
            // A failing group comes first: it is what stops the OK button.
            if let Some(label) = check_rows(ui, &st) {
                leave_out(d, &mut st, &label);
            }
            let mut accept = false;
            let mut dismiss = false;
            let mut pick = None;
            let mut toggles = Vec::new();
            let mut restore = false;
            let mut reject_mode = None;
            if let Some(s) = st.shown.as_ref() {
                if let Some(p) = s.answer.problem {
                    let text = match p {
                        recognize::Problem::NoReference => tr("Choose a reference: a straight edge, a face or a design axis."),
                        recognize::Problem::WrongKind => tr("This rule needs straight edges."),
                        _ => tr("Pick one or more examples first."),
                    };
                    ui_kit::text(ui, text, ui_kit::Text::Note("suggest_problem"));
                } else if s.answer.alternatives.is_empty() {
                    ui_kit::text(ui, tr("No other edges follow this rule."), ui_kit::Text::Note("suggest_none"));
                }
                let current = chosen(&st, s).map(|a| a.kind);
                if s.answer.alternatives.len() > 1 {
                    ui.horizontal_wrapped(|ui| {
                        for (k, a) in s.answer.alternatives.iter().enumerate() {
                            let text = format!("{} ({})", tr(kind_label(a.kind)), a.count());
                            let style = if Some(a.kind) == current { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
                            let b = ui_kit::button(ui, text, style);
                            crate::scenario::publish_target(&format!("suggest:alt:{k}"), b.rect);
                            if b.clicked() {
                                pick = Some(a.kind);
                            }
                        }
                    });
                } else if let Some(a) = s.answer.alternatives.first() {
                    ui_kit::text(ui, &format!("{} ({})", tr(kind_label(a.kind)), a.count()), ui_kit::Text::Note("suggest_alt"));
                }
                let groups: Vec<(Reason, usize)> = chosen(&st, s)
                    .map(|a| a.groups.iter().filter_map(|g| g.reason.map(|r| (r, g.items.len()))).collect())
                    .unwrap_or_default();
                for (r, n) in groups {
                    let mut on = st.include.contains(&r);
                    let label = format!("{} ({n})", tr(group_label(r)));
                    let c = ui_kit::checkbox(ui, &label, &mut on);
                    crate::scenario::publish_target(&format!("suggest:group:{r:?}"), c.rect);
                    if c.changed() {
                        toggles.push((r, on));
                    }
                    ui_kit::text(ui, tr(reason_text(r)), ui_kit::Text::Note("suggest_reason"));
                }
                let rejected = st.excluded.iter().filter(|(b, _)| *b == s.body).count();
                ui.horizontal_wrapped(|ui| {
                    let a = ui.add_enabled_ui(!shown_items.is_empty(), |ui| ui_kit::button(ui, tr("Accept Suggestions"), ui_kit::Button::Primary)).inner;
                    crate::scenario::publish_target("suggest:accept", a.rect);
                    accept = a.clicked() && !shown_items.is_empty();
                    let b = ui_kit::button(ui, tr("Dismiss"), ui_kit::Button::Small);
                    crate::scenario::publish_target("suggest:dismiss", b.rect);
                    dismiss = b.clicked();
                    if !shown_items.is_empty() || rejected > 0 {
                        let style = if st.rejecting { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
                        let b = ui_kit::button(ui, tr("Reject by Clicking"), style)
                            .on_hover_text(tr("While on, a click on a cyan edge rejects it and a click on a rejected one restores it. While off, clicks pick edges as usual."));
                        crate::scenario::publish_target("suggest:reject_mode", b.rect);
                        if b.clicked() {
                            reject_mode = Some(!st.rejecting);
                        }
                    }
                });
                if rejected > 0 {
                    ui.horizontal_wrapped(|ui| {
                        ui_kit::text(ui, &crate::i18n::format("{count} rejected", &[("count", &rejected.to_string())]), ui_kit::Text::Note("suggest_rejected"));
                        let b = ui_kit::button(ui, tr("Restore"), ui_kit::Button::Small);
                        crate::scenario::publish_target("suggest:restore", b.rect);
                        restore = b.clicked();
                    });
                }
            }
            if let Some(k) = pick {
                st.chosen = Some(k);
            }
            for (r, on) in toggles {
                if on {
                    st.include.insert(r);
                } else {
                    st.include.remove(&r);
                }
            }
            if restore {
                st.excluded.clear();
            }
            if let Some(on) = reject_mode {
                st.rejecting = on;
            }
            if matches!(d.kind, crate::dialogs::Kind::Fillet { chain: true, .. }) && !st.accepted.is_empty() {
                ui_kit::text(
                    ui,
                    tr("Tangent Chain is on: the Fillet also rounds the edges that continue these smoothly."),
                    ui_kit::Text::Note("suggest_chain"),
                );
            }
            if accept {
                let take = items(d, &st, false);
                let label = st
                    .shown
                    .as_ref()
                    .and_then(|s| chosen(&st, s))
                    .map(|a| tr(kind_label(a.kind)).to_owned())
                    .unwrap_or_default();
                let mut main = Vec::new();
                let mut related: Vec<(Reason, Vec<Sel>)> = Vec::new();
                if let Some(inp) = d.inputs.first_mut() {
                    for (it, _) in take {
                        if !inp.items.iter().any(|x| same(x, &it.sel)) {
                            inp.items.push(it.sel.clone());
                        }
                        if !d.picked_edges.iter().any(|x| same(x, &it.sel)) {
                            d.picked_edges.push(it.sel.clone());
                        }
                        match it.reason {
                            None => main.push(it.sel),
                            Some(r) => match related.iter_mut().find(|(k, _)| *k == r) {
                                Some((_, v)) => v.push(it.sel),
                                None => related.push((r, vec![it.sel])),
                            },
                        }
                    }
                }
                if !main.is_empty() {
                    st.accepted.push((label, main));
                }
                for (r, v) in related {
                    st.accepted.push((tr(group_label(r)).to_owned(), v));
                }
                d.focus = true;
                st.shown = None;
                st.dismissed = None;
                st.rejecting = false;
            }
            if dismiss {
                st.rejecting = false;
                st.dismissed = st.shown.as_ref().map(|s| s.key);
                st.shown = None;
            }
            // The rule, its reference and its scope: chosen here, shown above as what was measured.
            ui_kit::section(ui, "edge_suggest_rule", "Rule, Reference and Scope", st.rule != 0 || st.reference != RefChoice::Examples || st.scope != ScopeChoice::Body, |ui| {
                crate::dialogs::form_row(ui, "Rule", |ui| {
                    let mut rule = st.rule;
                    crate::dialogs::combo(ui, "suggest_rule", &RULES.map(|r| r.0), &mut rule);
                    if rule != st.rule {
                        st.rule = rule;
                        st.chosen = None;
                        st.dismissed = None;
                        if st.rule != 0 {
                            st.once = true;
                        }
                    }
                });
                crate::dialogs::form_row(ui, "Reference", |ui| {
                    ui.horizontal(|ui| {
                        let mut r = REFS.iter().position(|x| x.1 == st.reference).unwrap_or(0);
                        let before = r;
                        crate::dialogs::combo(ui, "suggest_ref", &REFS.map(|x| x.0), &mut r);
                        if r != before {
                            st.reference = REFS.get(r).map_or(RefChoice::Examples, |x| x.1);
                            st.picking = st.reference == RefChoice::Picked && st.picked.is_none();
                            st.once = st.rule != 0 || st.shown.is_some();
                        }
                    });
                });
                if st.reference == RefChoice::Picked || matches!(st.scope, ScopeChoice::MeetingFace | ScopeChoice::FaceBoundary) {
                    ui.horizontal_wrapped(|ui| {
                        let label = if st.picking { tr("Click an edge or face…") } else { tr("Pick Reference") };
                        let style = if st.picking { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
                        let b = ui_kit::button(ui, label, style);
                        crate::scenario::publish_target("suggest:pick_reference", b.rect);
                        if b.clicked() {
                            st.picking = !st.picking;
                        }
                        if let Some(p) = &st.picked {
                            let what = match p {
                                Sel::Face { .. } => tr("a face"),
                                _ => tr("an edge"),
                            };
                            ui_kit::text(ui, &crate::i18n::format("Reference: {what}", &[("what", what)]), ui_kit::Text::Note("suggest_ref_picked"));
                        }
                    });
                }
                crate::dialogs::form_row(ui, "Scope", |ui| {
                    let mut sc = SCOPES.iter().position(|x| x.1 == st.scope).unwrap_or(0);
                    let before = sc;
                    crate::dialogs::combo(ui, "suggest_scope", &SCOPES.map(|x| x.0), &mut sc);
                    if sc != before {
                        st.scope = SCOPES.get(sc).map_or(ScopeChoice::Body, |x| x.1);
                        if matches!(st.scope, ScopeChoice::MeetingFace | ScopeChoice::FaceBoundary) && !matches!(st.picked, Some(Sel::Face { .. })) {
                            st.picking = true;
                        }
                        st.once = st.rule != 0 || st.shown.is_some();
                    }
                });
            });
        });
    });
}

/// A pick in the viewport while a Fillet window is open: a reference pick, or a click on a
/// suggestion (reject it) or a rejected one (restore it). True when it was taken here.
pub(crate) fn take_pick(app: &SolveApp, sel: &Sel) -> bool {
    let Some(d) = app.dialog.as_ref().filter(|d| applies(d)) else { return false };
    STATE.with(|state| {
        let mut st = state.borrow_mut();
        if st.picking && matches!(sel, Sel::Edge { .. } | Sel::Face { .. }) {
            st.picked = Some(sel.clone());
            st.picking = false;
            if !matches!(st.scope, ScopeChoice::MeetingFace | ScopeChoice::FaceBoundary) {
                st.reference = RefChoice::Picked;
            }
            st.once = true;
            st.shown = None;
            return true;
        }
        if !st.rejecting {
            return false;
        }
        let hit = items(d, &st, true).into_iter().find(|(it, _)| same(&it.sel, sel) || preview_hit(&st, it, sel));
        let Some((it, _)) = hit else { return false };
        let Some(body) = sel_body(&it.sel).map(str::to_owned) else { return false };
        let key = (body, it.index);
        if !st.excluded.remove(&key) {
            st.excluded.insert(key);
        }
        true
    })
}

/// A suggested face is also hit through one of its edges.
fn preview_hit(st: &State, it: &Item, sel: &Sel) -> bool {
    let (Some(s), Sel::Face { body, index, .. }, Sel::Edge { body: b2, index: e, .. }) = (&st.shown, &it.sel, sel) else { return false };
    body == b2 && s.facts.faces.get(*index).is_some_and(|f| f.edges.contains(e))
}

/// What the viewport draws: per entity, the polylines and its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Suggested,
    Rejected,
    Failing,
}

pub(crate) fn overlay(app: &SolveApp) -> Vec<(Vec<Vec3>, Look)> {
    let Some(d) = app.dialog.as_ref().filter(|d| applies(d)) else { return Vec::new() };
    STATE.with(|state| {
        let st = state.borrow();
        let world = app.session.world_state();
        let mut out = Vec::new();
        let lines = |body: &str, edges: &[usize]| -> Vec<Vec<Vec3>> {
            let Some(b) = world.body(body) else { return Vec::new() };
            let m = b.mesh();
            edges.iter().filter_map(|e| m.edges.get(*e).cloned()).collect()
        };
        for (it, rejected) in items(d, &st, true) {
            let Some(s) = &st.shown else { break };
            let edges = match s.target {
                Target::Faces => recognize::edges_of_faces(&s.facts, &[it.index]),
                _ => vec![it.index],
            };
            for l in lines(&s.body, &edges) {
                out.push((l, if rejected { Look::Rejected } else { Look::Suggested }));
            }
        }
        // Accepted groups the entered radius cannot build.
        if let Some(c) = &st.check
            && let Ok(results) = c.results.lock()
        {
            // The check runs the groups smallest first, so its results are found by label.
            for (label, sels) in &st.accepted {
                if results.iter().any(|(l, ok)| l == label && *ok == Some(false)) {
                    for s in sels {
                        if let Sel::Edge { body, index, .. } = s {
                            for l in lines(body, &[*index]) {
                                out.push((l, Look::Failing));
                            }
                        }
                    }
                }
            }
        }
        out
    })
}

/// The selected edges of accepted groups the entered radius cannot build, as (body, edge):
/// the selection highlight draws them in the error colour.
pub(crate) fn failing_edges() -> Vec<(String, usize)> {
    STATE.with(|state| {
        let st = state.borrow();
        let Some(c) = &st.check else { return Vec::new() };
        let Ok(results) = c.results.lock() else { return Vec::new() };
        let mut out = Vec::new();
        for (label, sels) in &st.accepted {
            if results.iter().any(|(l, ok)| l == label && *ok == Some(false)) {
                for s in sels {
                    if let Sel::Edge { body, index, .. } = s {
                        out.push((body.clone(), *index));
                    }
                }
            }
        }
        out
    })
}

/// The suggestion state for the control channel (`ui.selection`'s `suggestions`).
pub(crate) fn report(app: &SolveApp) -> Value {
    let Some(d) = app.dialog.as_ref().filter(|d| applies(d)) else { return Value::Null };
    STATE.with(|state| {
        let st = state.borrow();
        let shown = items(d, &st, false);
        let alternatives: Vec<Value> = st
            .shown
            .as_ref()
            .map(|s| {
                s.answer
                    .alternatives
                    .iter()
                    .map(|a| {
                        json!({
                            "kind": a.kind,
                            "count": a.count(),
                            "groups": a.groups.iter().map(|g| json!({"role": g.role, "reason": g.reason, "count": g.items.len()})).collect::<Vec<_>>(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "auto": st.auto,
            "rule": RULES.get(st.rule).map(|r| r.1),
            "suggested": shown.len(),
            "points": shown.iter().map(|(it, _)| match &it.sel { Sel::Edge { point, .. } | Sel::Face { point, .. } => json!([point.x, point.y, point.z]), _ => Value::Null }).collect::<Vec<_>>(),
            "rejected": st.excluded.len(),
            "alternatives": alternatives,
            "chosen": st.shown.as_ref().and_then(|s| chosen(&st, s)).map(|a| a.kind),
            "direction": st.shown.as_ref().and_then(|s| s.answer.direction).map(|v| json!([v.x, v.y, v.z])),
            "elapsed_ms": st.last_ms,
            "accepted_groups": st.accepted.iter().map(|(l, v)| json!({"label": l, "count": v.len()})).collect::<Vec<_>>(),
            "checking": st.check.as_ref().is_some_and(|c| c.results.lock().is_ok_and(|r| r.iter().any(|(_, ok)| ok.is_none()))),
            "failing_groups": st.check.as_ref().and_then(|c| c.results.lock().ok().map(|r| r.iter().filter(|(_, ok)| *ok == Some(false)).map(|(l, _)| l.clone()).collect::<Vec<_>>())),
        })
    })
}

// ---------------------------------------------------------------------------------------------
// Which accepted group fails at the entered radius.

/// Start, keep or cancel the per-group trial; true while it runs.
fn check_groups(app: &SolveApp, d: &Dialog, st: &mut State) -> bool {
    let failing = matches!(crate::fillet_guidance::status(app, d), Some((_, Some((_, Some(false))))));
    // Smallest group first: a group that cannot be built usually fails quickly, and the answer
    // the user waits for is which group to leave out.
    let mut groups: Vec<(String, Vec<Sel>)> = st
        .accepted
        .iter()
        .map(|(l, v)| (l.clone(), v.iter().filter(|x| d.inputs.first().is_some_and(|i| i.items.iter().any(|y| same(x, y)))).cloned().collect()))
        .filter(|(_, v): &(String, Vec<Sel>)| !v.is_empty())
        .collect();
    groups.sort_by_key(|(_, v)| v.len());
    if !failing || groups.is_empty() {
        if let Some(c) = st.check.take() {
            c.progress.cancel();
        }
        return false;
    }
    let Ok(cmds) = crate::dialogs::preview_commands(app, d) else { return false };
    let Some((cmd, params)) = cmds.into_iter().find(|(c, _)| c == "solid.fillet" || c == "solid.chamfer") else { return false };
    let key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (cmd.as_str(), params.to_string(), app.session.revision, app.session.uid).hash(&mut h);
        for (l, v) in &groups {
            (l, v.len()).hash(&mut h);
        }
        h.finish()
    };
    if st.check.as_ref().is_some_and(|c| c.key == key) {
        return st.check.as_ref().is_some_and(|c| c.results.lock().is_ok_and(|r| r.iter().any(|(_, ok)| ok.is_none())));
    }
    if let Some(c) = st.check.take() {
        c.progress.cancel();
    }
    let results = Arc::new(Mutex::new(groups.iter().map(|(l, _)| (l.clone(), None)).collect::<Vec<_>>()));
    let progress = Arc::new(solidcraft_engine::doc::progress::Progress::default());
    let trials: Vec<Value> = groups
        .iter()
        .map(|(_, v)| {
            let mut p = params.clone();
            p["edges"] = json!(
                v.iter()
                    .filter_map(|x| match x {
                        Sel::Edge { point, .. } => Some(json!([point.x, point.y, point.z])),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            );
            p
        })
        .collect();
    spawn_check(app.session.scratch(), cmd, trials, results.clone(), progress.clone());
    st.check = Some(GroupCheck { key, progress, results });
    true
}

fn try_build(scratch: &solidcraft_engine::Session, cmd: &str, params: &Value) -> bool {
    let mut s = scratch.scratch();
    let errors = |s: &solidcraft_engine::Session| s.model.results.iter().filter(|r| r.error.is_some()).count();
    let before = errors(&s);
    s.execute(cmd, params).is_ok() && errors(&s) <= before
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_check(
    scratch: solidcraft_engine::Session,
    cmd: String,
    trials: Vec<Value>,
    results: Arc<Mutex<Vec<(String, Option<bool>)>>>,
    progress: Arc<solidcraft_engine::doc::progress::Progress>,
) {
    let watch = progress.clone();
    let _ = std::thread::Builder::new().name("fillet group check".into()).spawn(move || {
        for (k, p) in trials.iter().enumerate() {
            if watch.is_cancelled() {
                return;
            }
            let ok = solidcraft_engine::doc::progress::watch(watch.clone(), || try_build(&scratch, &cmd, p));
            if let Ok(mut r) = results.lock()
                && let Some(slot) = r.get_mut(k)
            {
                slot.1 = Some(ok);
            }
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn spawn_check(
    scratch: solidcraft_engine::Session,
    cmd: String,
    trials: Vec<Value>,
    results: Arc<Mutex<Vec<(String, Option<bool>)>>>,
    _progress: Arc<solidcraft_engine::doc::progress::Progress>,
) {
    for (k, p) in trials.iter().enumerate() {
        let ok = try_build(&scratch, &cmd, p);
        if let Ok(mut r) = results.lock()
            && let Some(slot) = r.get_mut(k)
        {
            slot.1 = Some(ok);
        }
    }
}

/// The result of the group check; returns the group the user chose to leave out.
fn check_rows(ui: &mut egui::Ui, st: &State) -> Option<String> {
    let c = st.check.as_ref()?;
    let results = c.results.lock().ok()?;
    let tr = crate::i18n::tr;
    let checking = results.iter().any(|(_, ok)| ok.is_none());
    if checking {
        ui_kit::text(ui, tr("Checking which accepted group fails at this radius…"), ui_kit::Text::Note("suggest_check"));
    }
    // A group shows as failing as soon as its own trial fails, before the others finish.
    let failing: Vec<&String> = results.iter().filter(|(_, ok)| *ok == Some(false)).map(|(l, _)| l).collect();
    if failing.is_empty() && checking {
        return None;
    }
    if failing.is_empty() {
        ui_kit::text(ui, tr("Each accepted group builds alone at this radius; together they do not."), ui_kit::Text::Note("suggest_check"));
        return None;
    }
    let mut out = None;
    for (k, l) in failing.into_iter().enumerate() {
        ui_kit::text(
            ui,
            &crate::i18n::format(
                "“{group}” cannot be built at this radius. Its edges are marked in the view and stay selected.",
                &[("group", l)],
            ),
            ui_kit::Text::Error("suggest_check"),
        );
        let b = ui_kit::button(ui, tr("Leave This Group Out"), ui_kit::Button::Small)
            .on_hover_text(tr("Remove this group's edges from the selection and keep the rest"));
        crate::scenario::publish_target(&format!("suggest:leave_out:{k}"), b.rect);
        if b.clicked() {
            out = Some(l.clone());
        }
    }
    out
}

/// Take an accepted group's items back out of the selection.
fn leave_out(d: &mut Dialog, st: &mut State, label: &str) {
    let Some(pos) = st.accepted.iter().position(|(l, _)| l == label) else { return };
    let (_, items) = st.accepted.remove(pos);
    if let Some(inp) = d.inputs.first_mut() {
        inp.items.retain(|x| !items.iter().any(|y| same(x, y)));
    }
    d.picked_edges.retain(|x| !items.iter().any(|y| same(x, y)));
    d.focus = true;
}
