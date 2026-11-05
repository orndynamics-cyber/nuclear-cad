//! Contracts and result types for the commands in `cmd/problems.rs`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// List the timeline's features that failed or warned, each explained: what kind of problem it
/// is, where in the model it is, and the fixes that can be applied to it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ProblemsParams {
    /// Only this feature (an id or a name). Default: every feature that has an error or a
    /// warning.
    #[serde(default)]
    pub feature: Option<serde_json::Value>,
}

/// What kind of problem a feature has, from its error or warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// A size (a fillet's radius, a chamfer's distance) does not fit the geometry beside the
    /// edges; `size` is the largest that does.
    TooLarge,
    /// Geometry the feature used (edges, a face, a sketch plane, a body) changed after an
    /// earlier edit and could not be found again.
    LostReference,
    /// The references were found again elsewhere (on the nearest edge): the feature built, but
    /// should be checked.
    MovedReference,
    /// The feature built but changed nothing (a cut or Boolean whose tool misses the body).
    NoEffect,
    /// A shell or offset that the thickness or the geometry rules out.
    Thickness,
    /// A Boolean (join, cut, intersect, combine) that the kernel could not compute.
    Boolean,
    /// Any other error or warning: the message says why.
    Other,
}

/// A fix that `timeline.fix` can apply to a problem.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ProblemFix {
    /// The fix's id, for `timeline.fix`: `use_size` (set the size to the largest that fits),
    /// `fit_reduce` (let the fillet shrink only where it has to) or `suppress`.
    pub id: String,
    /// The feature fields the fix sets, as `timeline.edit` takes them (`null` for suppress).
    pub set: Option<serde_json::Value>,
}

/// One feature's problem.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct Problem {
    /// The feature's id.
    pub feature: u64,
    /// The feature's name.
    pub name: String,
    /// The feature's type (`fillet`, `shell`, …).
    #[serde(rename = "type")]
    pub kind_name: String,
    /// `error` (the feature did not build) or `warning` (it built, but check it).
    pub severity: String,
    /// What kind of problem it is.
    pub kind: ProblemKind,
    /// The evaluation's own message.
    pub message: String,
    /// The first failing feature in the timeline: errors after it can follow from it, so fix it
    /// first.
    pub first: bool,
    /// For too_large: the largest size that fits, in mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// Where the feature's picks are in the model (points on its edges and faces, in mm), to
    /// show what it refers to.
    pub points: Vec<[f64; 3]>,
    /// The fixes `timeline.fix` can apply, best first.
    pub fixes: Vec<ProblemFix>,
}

/// What `timeline.problems` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ProblemsResult {
    /// The problems, in timeline order.
    pub problems: Vec<Problem>,
    /// How many of them are errors.
    pub errors: usize,
    /// How many of them are warnings.
    pub warnings: usize,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}

/// Apply one of the fixes `timeline.problems` offers for a feature (one undo step).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FixParams {
    /// The feature (an id or a name).
    pub feature: serde_json::Value,
    /// The fix's id, as `timeline.problems` lists it: use_size | fit_reduce | suppress.
    pub fix: String,
}

/// What `timeline.fix` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FixResult {
    /// The feature's id.
    pub feature: u64,
    /// The fix applied.
    pub fix: String,
    /// The feature's problem after the fix, or `null` when it has none.
    pub problem: Option<Problem>,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}
