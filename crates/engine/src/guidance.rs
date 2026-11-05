//! Guidance for a bounded modelling parameter: which values of it build, found by trying values
//! on temporary geometry within a budget, never by assuming one interval of valid values.
//!
//! The search is the same for any parameter that has a size (a radius, a distance): a ladder of
//! values around a geometric estimate, then halving the gap between the largest value that built
//! and the smallest larger one that did not. What it reports is what it saw:
//! - the largest validated value is the largest value that built, not a proven maximum: a value
//!   between two tested ones may fail, and one above the first failure may build again;
//! - a lower bound is reported only as the smallest value that was tried and built;
//! - when the budget runs out first, the result says so.
//!
//! Each trial is the caller's: it runs the real command on a scratch copy of the design, so
//! nothing a trial makes reaches the document, its history or its undo stack. Fillet is the
//! first user (`fillet_estimate` below gives its geometric starting point).

use solidcraft_geom::{Mesh, Vec3};

/// Why a search stopped before its resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The time or trial budget ran out.
    Budget,
    /// The selection or settings changed: the result is for inputs no longer shown.
    Cancelled,
}

/// One tried value and whether it built.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trial {
    pub value: f64,
    pub valid: bool,
}

/// What a search found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guidance {
    /// The geometric estimate the search started from (an estimate, not a limit).
    pub estimate: Option<f64>,
    /// Every value tried, in order.
    pub trials: Vec<Trial>,
    /// The largest value that built.
    pub largest_valid: Option<f64>,
    /// The smallest value above `largest_valid` that did not build.
    pub first_invalid_above: Option<f64>,
    /// The smallest value that was tried and built (a tested lower bound, nothing more).
    pub smallest_valid: Option<f64>,
    /// A starting value that was tried and built.
    pub suggested: Option<f64>,
    /// Set when the search stopped before narrowing the boundary to its resolution.
    pub stopped: Option<Stopped>,
}

impl Guidance {
    fn record(&mut self, value: f64, valid: bool) {
        self.trials.push(Trial { value, valid });
        if valid {
            self.largest_valid = Some(self.largest_valid.map_or(value, |v| v.max(value)));
            self.smallest_valid = Some(self.smallest_valid.map_or(value, |v| v.min(value)));
        }
        let largest = self.largest_valid.unwrap_or(f64::NEG_INFINITY);
        self.first_invalid_above = self
            .trials
            .iter()
            .filter(|t| !t.valid && t.value > largest)
            .map(|t| t.value)
            .fold(None, |a: Option<f64>, v| Some(a.map_or(v, |a| a.min(v))));
    }

    fn tried(&self, value: f64) -> Option<bool> {
        self.trials.iter().find(|t| (t.value - value).abs() <= 1e-9 * value.abs().max(1.0)).map(|t| t.valid)
    }

    /// Whether the value is one that built, by its trial.
    pub fn validated(&self, value: f64) -> Option<bool> {
        self.tried(value)
    }
}

/// The limits of one search.
pub struct Budget<'a> {
    /// The most trials.
    pub trials: usize,
    /// Whether to stop now (the time is up, or the inputs changed).
    pub stop: &'a dyn Fn() -> Option<Stopped>,
    /// Halving stops once the gap is this fraction of the value.
    pub resolution: f64,
}

/// A round value at or below `v` with two significant figures (1.2, 3.5, 12, 0.45).
pub fn round_down(v: f64) -> f64 {
    if !(v.is_finite() && v > 0.0) {
        return v;
    }
    let mag = 10f64.powf(v.log10().floor() - 1.0);
    (v / mag).floor() * mag
}

/// Search the values a parameter can take, from a geometric `estimate`, by `trial(value)` (true:
/// it built). The order: the estimate's ladder 0.05, 0.25, 0.5, 0.75, 1, 1.5, 2 of it (stopping
/// up the ladder at the first failure), then halving between the largest value that built and
/// the first failure above it, then a round suggestion near half the largest valid value,
/// itself tried.
pub fn search(estimate: f64, budget: &Budget<'_>, trial: &mut dyn FnMut(f64) -> bool) -> Guidance {
    let mut g = Guidance { estimate: Some(estimate).filter(|e| e.is_finite() && *e > 0.0), ..Guidance::default() };
    let Some(e) = g.estimate else { return g };
    let mut run = |g: &mut Guidance, v: f64| -> bool {
        if let Some(stop) = (budget.stop)() {
            g.stopped = Some(stop);
            return false;
        }
        if g.trials.len() >= budget.trials {
            g.stopped = Some(Stopped::Budget);
            return false;
        }
        if g.tried(v).is_none() {
            let ok = trial(v);
            g.record(v, ok);
        }
        true
    };
    for f in [0.05, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0] {
        if !run(&mut g, e * f) {
            return g;
        }
        // Up the ladder only while values build: the first failure above the valid ones bounds
        // the halving (it proves nothing about larger values).
        if g.first_invalid_above.is_some() && g.largest_valid.is_some() {
            break;
        }
        // The smallest rung failing too: keep going down instead.
        if f == 0.05 && g.largest_valid.is_none() {
            for down in [0.01, 0.002] {
                if !run(&mut g, e * down) {
                    return g;
                }
                if g.largest_valid.is_some() {
                    break;
                }
            }
            if g.largest_valid.is_none() {
                return g;
            }
        }
    }
    while let (Some(lo), Some(hi)) = (g.largest_valid, g.first_invalid_above) {
        if hi - lo <= budget.resolution * hi {
            break;
        }
        if !run(&mut g, (lo + hi) / 2.0) {
            return g;
        }
    }
    if let Some(best) = g.largest_valid {
        let mut s = round_down(best * 0.5);
        if s <= 0.0 {
            s = best;
        }
        if run(&mut g, s) {
            g.suggested = match g.tried(s) {
                Some(true) => Some(s),
                _ => g.smallest_valid,
            };
        }
    }
    g
}

/// The distance from point `p` to the polyline `line`.
fn to_polyline(p: Vec3, line: &[Vec3]) -> f64 {
    match line {
        [] => f64::INFINITY,
        [only] => p.dist(*only),
        _ => line
            .windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                let d = b - a;
                let t = if d.len2() > 0.0 { ((p - a).dot(d) / d.len2()).clamp(0.0, 1.0) } else { 0.0 };
                p.dist(a + d * t)
            })
            .fold(f64::INFINITY, f64::min),
    }
}

/// A geometric estimate of the largest fillet radius on mesh edges `edges`: for each edge and
/// each face beside it, the distance to the nearest other edge of that face that does not touch
/// it (the far side of the face, a hole near the edge). The smallest over the selection. Only an
/// estimate: a radius below it may still fail where faces meet at a corner, and a tangent chain
/// adds edges this does not see.
pub fn fillet_estimate(mesh: &Mesh, edges: &[usize]) -> Option<f64> {
    let tol = (mesh.bounds().diagonal() * 1e-6).max(1e-9);
    let mut best: Option<f64> = None;
    for &e in edges {
        let line = mesh.edges.get(e)?;
        let faces = mesh.edge_faces.get(e).cloned().unwrap_or_default();
        let ends: Vec<Vec3> = line.first().into_iter().chain(line.last()).copied().collect();
        for f in faces {
            for (other, other_line) in mesh.edges.iter().enumerate() {
                if other == e || !mesh.edge_faces.get(other).is_some_and(|fs| fs.contains(&f)) {
                    continue;
                }
                // An edge that touches this one (shares a corner) bounds nothing.
                if other_line.iter().any(|p| ends.iter().any(|q| p.dist(*q) <= tol) || to_polyline(*p, line) <= tol) {
                    continue;
                }
                let d = other_line.iter().map(|p| to_polyline(*p, line)).fold(f64::INFINITY, f64::min);
                if d.is_finite() && d > tol {
                    best = Some(best.map_or(d, |b| b.min(d)));
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn always(_: f64) -> bool {
        true
    }

    fn budget(stop: &dyn Fn() -> Option<Stopped>) -> Budget<'_> {
        Budget { trials: 40, stop, resolution: 0.02 }
    }

    /// A single boundary is narrowed to the resolution, the suggestion builds, and the largest
    /// valid value is one that was tried.
    #[test]
    fn a_boundary_is_narrowed_and_the_suggestion_builds() {
        let none = || None;
        let g = search(10.0, &budget(&none), &mut |v| v < 7.3);
        let (lo, hi) = (g.largest_valid.unwrap_or(0.0), g.first_invalid_above.unwrap_or(0.0));
        assert!(lo < 7.3 && hi >= 7.3 && hi - lo <= 0.02 * hi + 1e-9, "{g:?}");
        assert!(g.trials.iter().any(|t| t.valid && t.value == lo));
        let s = g.suggested.unwrap_or(0.0);
        assert!(s > 0.0 && s < 7.3 && g.validated(s) == Some(true), "{g:?}");
        assert!(g.stopped.is_none());
    }

    /// Valid values in two separate ranges: the search reports what it tried, and never claims
    /// that the values above its first failure all fail.
    #[test]
    fn separate_valid_ranges_are_not_merged_into_one_interval() {
        let none = || None;
        let g = search(10.0, &budget(&none), &mut |v| v < 2.0 || (v > 6.0 && v < 9.0));
        // 0.5 builds, 2.5 does not: the halving works between them, below the other range.
        assert!(g.largest_valid.unwrap_or(0.0) < 2.0 + 1e-9, "{g:?}");
        assert!(g.first_invalid_above.unwrap_or(0.0) <= 2.5 + 1e-9, "{g:?}");
    }

    /// A budget that runs out stops the search and says so.
    #[test]
    fn the_budget_stops_the_search_and_says_so() {
        let none = || None;
        let g = search(10.0, &Budget { trials: 3, stop: &none, resolution: 0.001 }, &mut always);
        assert_eq!(g.stopped, Some(Stopped::Budget));
        assert_eq!(g.trials.len(), 3);
        let cancelled = || Some(Stopped::Cancelled);
        let g = search(10.0, &budget(&cancelled), &mut always);
        assert_eq!((g.stopped, g.trials.len()), (Some(Stopped::Cancelled), 0));
    }

    /// Nothing builds: no valid value, no suggestion, no lower bound invented.
    #[test]
    fn nothing_valid_gives_no_bounds() {
        let none = || None;
        let g = search(10.0, &budget(&none), &mut |_| false);
        assert!(g.largest_valid.is_none() && g.smallest_valid.is_none() && g.suggested.is_none(), "{g:?}");
    }

    /// A real box edge: the estimate is the face width beside it, the search finds a largest
    /// radius that builds below that, a radius above it is shown failing, and none of the
    /// trials reaches the design or its undo stack.
    #[test]
    fn a_box_edge_is_searched_on_scratch_copies_only() {
        use serde_json::json;
        let mut s = crate::Session::default();
        let r = s.execute("solid.box", &json!({"length": 20, "width": 20, "height": 6, "body_name": "B"}));
        assert!(r.is_ok(), "{r:?}");
        let st = s.world_state();
        let mesh = st.bodies.first().map(|b| b.mesh());
        let mesh = mesh.as_deref().unwrap_or_else(|| panic!("no body"));
        let at = Vec3::new(10.0, 0.0, 6.0);
        let edge = (0..mesh.edges.len()).min_by(|a, b| to_polyline(at, &mesh.edges[*a]).total_cmp(&to_polyline(at, &mesh.edges[*b]))).unwrap_or(0);
        let est = fillet_estimate(mesh, &[edge]).unwrap_or(0.0);
        // The narrower face beside the top front edge is the 6 mm side.
        assert!((est - 6.0).abs() < 1e-6, "{est}");
        let saved = s.doc.to_json();
        let none = || None;
        let g = search(est, &budget(&none), &mut |v| {
            let mut t = s.scratch();
            t.execute("solid.fillet", &json!({"edges": [[10, 0, 6]], "radius": format!("{v} mm")})).is_ok()
                && t.model.results.iter().all(|r| r.error.is_none())
        });
        let best = g.largest_valid.unwrap_or(0.0);
        assert!(best > 0.0 && best <= 6.0 + 1e-9, "{g:?}");
        assert!(g.trials.iter().any(|t| !t.valid), "{g:?}");
        assert_eq!(g.validated(g.suggested.unwrap_or(-1.0)), Some(true), "{g:?}");
        assert_eq!(s.doc.to_json(), saved);
        assert!(s.execute("edit.undo", &json!({})).is_ok());
        assert!(s.doc.features.is_empty(), "only the box was ever in the history");
    }

    #[test]
    fn round_values() {
        assert_eq!(round_down(3.67), 3.6);
        assert!((round_down(0.456) - 0.45).abs() < 1e-12);
        assert_eq!(round_down(12.9), 12.0);
    }
}
