//! The triangles of mesh bodies (Insert Mesh) drawn as thin lines over their faces, so the
//! facets of an imported mesh can be seen, as long as they do not crowd the view.
//!
//! A mesh body's triangles are shown when its typical triangle side is at least
//! [`SHOW_PX`] physical pixels long on screen where the body is nearest the eye, and hidden again
//! below [`HIDE_PX`] (the gap keeps them from flickering at the edge). A dense mesh seen whole
//! therefore shows only its outlines, and its triangles come in as the view zooms in. Bodies
//! over [`MAX_TRIANGLES`] never show them: building that many lines would hold up the window.
//! The choice is made only once the camera stands still, like display refinement, so orbiting
//! never rebuilds the scene. Preferences ▸ Graphics ▸ "Show mesh triangles" turns it off.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use solidcraft_engine::geom::Mesh;

/// A triangle side at least this long on screen (physical pixels) shows the triangles.
pub(crate) const SHOW_PX: f64 = 6.0;
/// Below this the triangles are hidden again.
pub(crate) const HIDE_PX: f64 = 4.0;
/// Bodies with more triangles never show them.
pub(crate) const MAX_TRIANGLES: usize = 600_000;
/// Triangles sampled to measure a body's typical side.
const SAMPLE: usize = 4096;

/// Which mesh bodies show their triangles, and each mesh's typical side.
#[derive(Default)]
pub(crate) struct MeshWire {
    /// Bodies whose triangles are drawn, by name.
    pub shown: HashSet<String>,
    /// Bumped whenever `shown` changes (part of the scene key).
    pub generation: u64,
    /// Each display mesh's typical triangle side (mm), by the mesh's address (the mesh held, so
    /// its address stays its own).
    sides: HashMap<usize, (Arc<Mesh>, f64)>,
}

impl MeshWire {
    /// The typical side of `mesh`'s triangles in mm (the median of a sample): 0 for none.
    pub fn side(&mut self, mesh: &Arc<Mesh>) -> f64 {
        let key = Arc::as_ptr(mesh) as usize;
        if let Some((_, side)) = self.sides.get(&key) {
            return *side;
        }
        let side = typical_side(mesh);
        self.sides.insert(key, (Arc::clone(mesh), side));
        side
    }

    /// Forget meshes not in `live` (addresses of the meshes drawn now).
    pub fn retain(&mut self, live: &HashSet<usize>) {
        self.sides.retain(|k, _| live.contains(k));
    }

    /// Set the bodies shown; bumps the generation when they changed.
    pub fn set(&mut self, shown: HashSet<String>) {
        if shown != self.shown {
            self.shown = shown;
            self.generation = self.generation.wrapping_add(1);
        }
    }
}

/// Whether a body with `triangles` triangles, a typical side `side_px` long on screen, shows
/// them; `was` is whether it did before (for the gap between showing and hiding).
pub(crate) fn shows(triangles: usize, side_px: f64, was: bool) -> bool {
    if triangles == 0 || triangles > MAX_TRIANGLES || !side_px.is_finite() {
        return false;
    }
    side_px >= if was { HIDE_PX } else { SHOW_PX }
}

/// The median side length of up to [`SAMPLE`] triangles spread through the mesh.
fn typical_side(mesh: &Mesh) -> f64 {
    let n = mesh.triangles.len();
    if n == 0 {
        return 0.0;
    }
    let step = n.div_ceil(SAMPLE).max(1);
    let mut lengths: Vec<f64> = Vec::with_capacity(SAMPLE * 3);
    for t in mesh.triangles.iter().step_by(step) {
        let (Some(a), Some(b), Some(c)) = (mesh.positions.get(t[0] as usize), mesh.positions.get(t[1] as usize), mesh.positions.get(t[2] as usize))
        else {
            continue;
        };
        lengths.extend([a.dist(*b), b.dist(*c), c.dist(*a)].into_iter().filter(|l| l.is_finite()));
    }
    if lengths.is_empty() {
        return 0.0;
    }
    let mid = lengths.len() / 2;
    *lengths.select_nth_unstable_by(mid, f64::total_cmp).1
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcraft_engine::geom::Vec3;

    #[test]
    fn triangles_show_when_their_sides_are_long_enough_on_screen_with_a_gap() {
        assert!(!shows(100, 5.0, false), "not yet");
        assert!(shows(100, 6.0, false));
        assert!(shows(100, 5.0, true), "kept until it is clearly too small");
        assert!(!shows(100, 3.9, true));
        assert!(!shows(MAX_TRIANGLES + 1, 1000.0, true), "too many to draw");
        assert!(!shows(0, 1000.0, false));
        assert!(!shows(100, f64::NAN, true));
    }

    #[test]
    fn the_typical_side_is_the_median_and_cached_per_mesh() {
        let mut m = Mesh::default();
        for k in 0..10u32 {
            let x = k as f64 * 10.0;
            m.positions.extend([Vec3::new(x, 0., 0.), Vec3::new(x + 2.0, 0., 0.), Vec3::new(x, 2.0, 0.)]);
            m.triangles.push([3 * k, 3 * k + 1, 3 * k + 2]);
        }
        let mesh = Arc::new(m);
        let mut wire = MeshWire::default();
        assert_eq!(wire.side(&mesh), 2.0);
        assert_eq!(wire.side(&mesh), 2.0);
        wire.retain(&HashSet::new());
        assert!(wire.sides.is_empty());
        let g = wire.generation;
        wire.set(HashSet::from(["a".to_string()]));
        wire.set(HashSet::from(["a".to_string()]));
        assert_eq!(wire.generation, g + 1);
    }
}
