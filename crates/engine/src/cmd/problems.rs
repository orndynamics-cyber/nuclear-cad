//! Model problems: every feature that failed or warned, explained (what kind of problem, where
//! it is in the model, which feature to fix first) with the fixes that can be applied to it.
//! The Problems panel and agents read `timeline.problems`; `timeline.fix` applies a fix as one
//! undo step.

use serde_json::{Value, json};
use solidcraft_doc::FeatureKind;

use super::CommandSpec;
use crate::params::{bad, str_};
use crate::schema::problems::{FixParams, FixResult, Problem, ProblemFix, ProblemKind, ProblemsParams, ProblemsResult};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const PROBLEMS_CONTRACT: TypedContract<ProblemsParams> = TypedContract::new();
const FIX_CONTRACT: TypedContract<FixParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("timeline.problems", "Model Problems", crate::checked!("timeline.problems", problems))
        .icon("inspect")
        .noundo()
        .contract(&PROBLEMS_CONTRACT)
        .output(output_schema_for::<ProblemsResult>)
        .params(
            "feature?: id or name (default: all). Every feature with an error or a warning, in timeline order: {problems: \
             [{feature, name, type, severity: error|warning, kind: too_large|lost_reference|moved_reference|no_effect|thickness|\
             boolean|other, message, first, size?, points: [[x,y,z]], fixes: [{id, set}]}], errors, warnings}. `first` marks the \
             first failing feature: later errors can follow from it",
        ),
    CommandSpec::new("timeline.fix", "Fix Problem", crate::checked!("timeline.fix", fix))
        .icon("edit")
        .contract(&FIX_CONTRACT)
        .output(output_schema_for::<FixResult>)
        .params(
            "feature: id or name; fix: use_size | fit_reduce | suppress (one of the fixes timeline.problems lists for it). \
             Returns {feature, fix, problem} with the feature's problem after the fix (null when it is gone)",
        ),
    CommandSpec::new("view.getting_started", "Getting Started", getting_started).icon("play").noundo().params(
        "The five first steps for someone new (sketch, rectangle, extrude, round the edges, save), each with the command \
         that starts it: {steps: [{step, command, key?}]}. The window shows them as a card",
    ),
    CommandSpec::new("timeline.timings", "What Is Slow", timings).at("SOLID", "INSPECT").icon("inspect").noundo().params(
        "limit?: rows, 1…500 (default 20). How long each feature took to compute when the model was last built, slowest first: \
         {features: [{feature, name, type, ms, share}], total_ms, count}",
    ),
];

/// The Getting Started steps, in order.
pub(crate) const GETTING_STARTED: [(&str, &str, &str); 5] = [
    ("sketch", "sketch.create", ""),
    ("rectangle", "sketch.rectangle.two_point", "R"),
    ("extrude", "solid.extrude", "E"),
    ("fillet", "solid.fillet", "F"),
    ("save", "file.save", "Ctrl+S"),
];

fn getting_started(_: &mut Session, p: &Value) -> Result<Value> {
    if p.as_object().is_some_and(|o| !o.is_empty()) {
        return Err(bad("view.getting_started", "takes no parameters"));
    }
    let steps: Vec<Value> = GETTING_STARTED
        .iter()
        .map(
            |(step, command, key)| {
                if key.is_empty() { json!({"step": step, "command": command}) } else { json!({"step": step, "command": command, "key": key}) }
            },
        )
        .collect();
    Ok(json!({ "steps": steps }))
}

/// `timeline.timings`: the features' computing times, slowest first.
fn timings(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "timeline.timings";
    if let Some(o) = p.as_object()
        && let Some(k) = o.keys().find(|k| k.as_str() != "limit")
    {
        return Err(bad(cmd, format!("unknown parameter `{k}`")));
    }
    let limit = match p.get("limit") {
        None | Some(Value::Null) => 20,
        Some(v) => match v.as_f64().filter(|n| n.fract() == 0.0 && (1.0..=500.0).contains(n)) {
            Some(n) => n as usize,
            None => return Err(bad(cmd, "`limit` must be a whole number 1…500")),
        },
    };
    let mut rows: Vec<(u64, String, String, f64)> = s
        .doc
        .features
        .iter()
        .filter_map(|f| {
            let r = s.model.result(f.id)?;
            (r.ms.is_finite() && !r.skipped).then(|| (f.id, f.name.clone(), f.kind.type_name().to_string(), r.ms.max(0.0)))
        })
        .collect();
    let total: f64 = rows.iter().map(|r| r.3).sum();
    let count = rows.len();
    rows.sort_by(|a, b| b.3.total_cmp(&a.3));
    rows.truncate(limit);
    let features: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, kind, ms)| json!({"feature": id, "name": name, "type": kind, "ms": ms, "share": if total > 0.0 { ms / total } else { 0.0 }}))
        .collect();
    Ok(json!({"features": features, "total_ms": total, "count": count}))
}

/// The number (in mm) after "the largest size that fits is " in a blend's refusal.
fn largest_size(message: &str) -> Option<f64> {
    let rest = ["size", "radius", "distance"].iter().find_map(|w| message.split_once(&format!("the largest {w} that fits is ")).map(|(_, r)| r))?;
    let number: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    number.trim_end_matches('.').parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

/// The kind of problem a message describes.
pub(crate) fn classify(message: &str) -> ProblemKind {
    let m = message.to_lowercase();
    let any = |keys: &[&str]| keys.iter().any(|k| m.contains(k));
    if any(&["that fits is", "radius is too large", "too large for the geometry", "larger than the neighbouring faces"]) {
        ProblemKind::TooLarge
    } else if any(&["re-found on the nearest", "found again", "reference found again"]) && !any(&["no longer found"]) {
        ProblemKind::MovedReference
    } else if any(&[
        "no longer found",
        "no longer exist",
        "exist any more",
        "lost face attachment",
        "reattach",
        "dangl",
        "is missing",
        "no body named",
        "not found",
        "no such",
        "was deleted",
    ]) {
        ProblemKind::LostReference
    } else if any(&[
        "removed nothing",
        "changes nothing",
        "changed nothing",
        "no overlap",
        "do not overlap",
        "doesn't meet",
        "does not meet",
        "nothing to cut",
    ]) {
        ProblemKind::NoEffect
    } else if any(&["thickness", "offset", "cavity", "wall"]) {
        ProblemKind::Thickness
    } else if any(&["boolean", "union", "subtract", "intersect", "the operation failed"]) {
        ProblemKind::Boolean
    } else {
        ProblemKind::Other
    }
}

/// Every `[x, y, z]` under the picks of a feature's definition (edge points, face picks), at most
/// `limit` of them.
fn pick_points(v: &Value, inside_pick: bool, out: &mut Vec<[f64; 3]>, limit: usize, depth: usize) {
    if out.len() >= limit || depth > 8 {
        return;
    }
    match v {
        Value::Array(a) => {
            if inside_pick && a.len() == 3 && a.iter().all(Value::is_number) {
                let p = [a[0].as_f64().unwrap_or(f64::NAN), a[1].as_f64().unwrap_or(f64::NAN), a[2].as_f64().unwrap_or(f64::NAN)];
                if p.iter().all(|c| c.is_finite()) {
                    out.push(p);
                }
                return;
            }
            for x in a {
                pick_points(x, inside_pick, out, limit, depth + 1);
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                let pick = inside_pick || matches!(k.as_str(), "edges" | "faces" | "point" | "edge" | "face" | "points");
                pick_points(x, pick, out, limit, depth + 1);
            }
        }
        _ => {}
    }
}

/// The fixes for a problem of `kind` on feature `f`.
fn fixes_for(kind: ProblemKind, f: &solidcraft_doc::Feature, size: Option<f64>, severity: &str) -> Vec<ProblemFix> {
    let mut fixes = Vec::new();
    if kind == ProblemKind::TooLarge {
        let field = match f.kind {
            FeatureKind::Fillet { .. } => Some("radius"),
            FeatureKind::Chamfer { .. } => Some("distance"),
            _ => None,
        };
        if let (Some(field), Some(size)) = (field, size) {
            // Rounded down to a hundredth of a millimetre, so the size still fits.
            let fits = (size * 100.0).floor() / 100.0;
            if fits > 0.0 {
                fixes.push(ProblemFix { id: "use_size".into(), set: Some(json!({ field: format!("{fits} mm") })) });
            }
        }
        if matches!(f.kind, FeatureKind::Fillet { .. }) {
            fixes.push(ProblemFix { id: "fit_reduce".into(), set: Some(json!({"fit": "reduce"})) });
        }
    }
    if severity == "error" && !f.suppressed {
        fixes.push(ProblemFix { id: "suppress".into(), set: None });
    }
    fixes
}

/// The problems of the session's model, in timeline order.
pub fn list(s: &Session) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut first_seen = false;
    for f in &s.doc.features {
        let Some(r) = s.model.result(f.id) else { continue };
        if r.skipped && r.error.is_none() {
            continue;
        }
        let (severity, message) = match (&r.error, &r.warning) {
            (Some(e), _) => ("error", e.clone()),
            (None, Some(w)) => ("warning", w.clone()),
            (None, None) => continue,
        };
        let kind = classify(&message);
        let size = if kind == ProblemKind::TooLarge { largest_size(&message) } else { None };
        let first = severity == "error" && !first_seen;
        first_seen |= severity == "error";
        let mut points = Vec::new();
        if let Ok(def) = serde_json::to_value(&f.kind) {
            pick_points(&def, false, &mut points, 64, 0);
        }
        out.push(Problem {
            feature: f.id,
            name: f.name.clone(),
            kind_name: f.kind.type_name().to_string(),
            severity: severity.to_string(),
            kind,
            fixes: fixes_for(kind, f, size, severity),
            message,
            first,
            size,
            points,
        });
    }
    out
}

fn feature_id(s: &Session, v: Option<&Value>, cmd: &str) -> Result<u64> {
    let key = match v {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(x)) => x.clone(),
        _ => return Err(bad(cmd, "`feature` must be an id or name")),
    };
    s.doc.find_feature(&key).map(|f| f.id).ok_or_else(|| bad(cmd, format!("no feature `{key}`")))
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value> {
    serde_json::to_value(v).map_err(|e| EngineError::Other(e.to_string()))
}

fn problems(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "timeline.problems";
    let only = match p.get("feature").filter(|v| !v.is_null()) {
        Some(v) => Some(feature_id(s, Some(v), cmd)?),
        None => None,
    };
    let problems: Vec<Problem> = list(s).into_iter().filter(|x| only.is_none_or(|id| x.feature == id)).collect();
    let errors = problems.iter().filter(|x| x.severity == "error").count();
    let warnings = problems.len() - errors;
    to_value(&ProblemsResult { problems, errors, warnings, param_warnings: Vec::new() })
}

fn fix(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "timeline.fix";
    let id = feature_id(s, p.get("feature"), cmd)?;
    let which = str_(p, "fix").ok_or_else(|| bad(cmd, "`fix` is required: use_size | fit_reduce | suppress"))?.to_string();
    let problem = list(s).into_iter().find(|x| x.feature == id).ok_or_else(|| bad(cmd, "the feature has no problem to fix"))?;
    let chosen = problem.fixes.iter().find(|f| f.id == which).cloned().ok_or_else(|| {
        let offered: Vec<&str> = problem.fixes.iter().map(|f| f.id.as_str()).collect();
        bad(
            cmd,
            format!("`{which}` is not a fix for this problem (offered: {})", if offered.is_empty() { "none".into() } else { offered.join(", ") }),
        )
    })?;
    match &chosen.set {
        Some(set) => s.execute("timeline.edit", &json!({"feature": id, "set": set}))?,
        None => s.execute("timeline.suppress", &json!({"feature": id, "suppressed": true}))?,
    };
    if s.model.is_stale() {
        s.refresh();
    }
    let after = list(s).into_iter().find(|x| x.feature == id);
    to_value(&FixResult { feature: id, fix: which, problem: after, param_warnings: Vec::new() })
}

#[cfg(test)]
#[path = "problems_tests.rs"]
mod tests;
