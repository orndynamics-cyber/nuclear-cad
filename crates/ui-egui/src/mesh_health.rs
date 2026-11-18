//! The offer to repair an inserted mesh: every mesh body in the design is checked once
//! (`mesh.check`'s check, off the window thread), and one with holes, overfull or flipped sides,
//! collapsed or repeated triangles gets a toast (`viewport::transient_messages`) that says what is
//! wrong and offers Repair (`mesh.repair`) or Repair and Convert (`mesh.repair`, then
//! `mesh.convert`). While the toast is up, the body's open sides are drawn in the error colour.
//!
//! A body is checked again only when its triangles change. Closing the toast leaves the body as it
//! is; Preferences ▸ Design ▸ "Offer to repair inserted meshes" turns the offer off.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use solidcraft_engine::geom::{Mesh, Vec3};
use solidcraft_engine::schema::mesh::MeshHealth;

use crate::SolveApp;

/// Open sides drawn over the model at most.
const MAX_OVERLAY_SIDES: usize = 200_000;

/// A body's triangles, by the address of its shared vertex list (kept alive by `held`).
type MeshKey = usize;

/// What was found for one body.
#[derive(Clone)]
pub(crate) struct Found {
    pub health: MeshHealth,
    /// Its open sides where the view draws the body.
    pub open_sides: Arc<Vec<[Vec3; 2]>>,
}

struct Job {
    name: String,
    key: MeshKey,
    #[cfg(not(target_arch = "wasm32"))]
    rx: std::sync::mpsc::Receiver<Option<Found>>,
}

#[derive(Default)]
struct State {
    /// Checked bodies: name → (triangles key, result; `None` when the check failed).
    checked: HashMap<String, (MeshKey, Option<Found>)>,
    /// What keeps each key's address its own while it is in `checked`.
    held: HashMap<MeshKey, solidcraft_engine::kernel::Body>,
    /// Offers closed, by body and triangles.
    closed: HashSet<(String, MeshKey)>,
    job: Option<Job>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn key_of(b: &solidcraft_engine::doc::ModelBody) -> Option<MeshKey> {
    b.body.triangle_mesh().map(|(p, _)| p.as_ptr() as usize)
}

/// Check what has not been checked yet: one body at a time, off the window thread.
pub(crate) fn update(app: &SolveApp, ctx: &egui::Context) {
    if !app.preferences.mesh_health_offer {
        return;
    }
    let st = crate::open_meshing::shown_world(app);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        collect(&mut s);
        if s.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
            return;
        }
        // Forget bodies that are gone or changed.
        let live: HashMap<&str, MeshKey> =
            st.bodies.iter().filter(|b| b.body.is_mesh()).filter_map(|b| Some((b.name.as_str(), key_of(b)?))).collect();
        s.checked.retain(|name, (key, _)| live.get(name.as_str()) == Some(key));
        let keys: HashSet<MeshKey> = s.checked.values().map(|(k, _)| *k).collect();
        s.held.retain(|k, _| keys.contains(k));
        let Some(b) = st.bodies.iter().find(|b| b.body.is_mesh() && key_of(b).is_some_and(|k| s.checked.get(&b.name).is_none_or(|(c, _)| *c != k)))
        else {
            return;
        };
        let Some(key) = key_of(b) else { return };
        let Some((positions, triangles)) = b.body.triangle_mesh() else { return };
        let (positions, triangles) = (positions.to_vec(), triangles.to_vec());
        let display = b.mesh();
        let name = b.name.clone();
        s.held.insert(key, b.body.clone());
        let work = move || check(&name, &positions, &triangles, &display);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            let named = b.name.clone();
            let spawned = std::thread::Builder::new().name("mesh-check".into()).spawn(move || {
                let _ = tx.send(work());
            });
            match spawned {
                Ok(_) => s.job = Some(Job { name: named, key, rx }),
                Err(_) => {
                    s.checked.insert(named, (key, None));
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        #[cfg(target_arch = "wasm32")]
        {
            let found = work();
            s.checked.insert(b.name.clone(), (key, found));
        }
    });
}

fn collect(s: &mut State) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(job) = &s.job else { return };
        let found = match job.rx.try_recv() {
            Ok(found) => found,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        if let Some(job) = s.job.take() {
            s.checked.insert(job.name, (job.key, found));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
    }
}

/// The check of one body: its health from its own triangles, its open sides from the mesh the
/// view draws (in the view's place).
pub(crate) fn check(name: &str, positions: &[Vec3], triangles: &[[u32; 3]], display: &Mesh) -> Option<Found> {
    let health = solidcraft_engine::cmd::mesh_health(name, positions, triangles).ok()?;
    let open_sides = if health.open_edges > 0 { open_sides(display) } else { Vec::new() };
    Some(Found { health, open_sides: Arc::new(open_sides) })
}

/// Sides of the display mesh's triangles that no other triangle shares (by exact position).
fn open_sides(m: &Mesh) -> Vec<[Vec3; 2]> {
    let key = |p: &Vec3| [(p.x + 0.0).to_bits(), (p.y + 0.0).to_bits(), (p.z + 0.0).to_bits()];
    let mut count: HashMap<([u64; 3], [u64; 3]), (u32, [Vec3; 2])> = HashMap::new();
    for t in &m.triangles {
        let (Some(a), Some(b), Some(c)) = (m.positions.get(t[0] as usize), m.positions.get(t[1] as usize), m.positions.get(t[2] as usize)) else {
            continue;
        };
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let (kp, kq) = (key(p), key(q));
            let k = if kp < kq { (kp, kq) } else { (kq, kp) };
            count.entry(k).or_insert((0, [*p, *q])).0 += 1;
        }
    }
    count.into_values().filter(|(n, _)| *n == 1).map(|(_, s)| s).take(MAX_OVERLAY_SIDES).collect()
}

/// The offer due now: the first checked body that a repair would help, not closed.
pub(crate) fn due(app: &SolveApp) -> Option<(String, Found)> {
    if !app.preferences.mesh_health_offer {
        return None;
    }
    let st = crate::open_meshing::shown_world(app);
    STATE.with(|s| {
        let s = s.borrow();
        st.bodies.iter().filter(|b| b.body.is_mesh()).find_map(|b| {
            let (key, found) = s.checked.get(&b.name)?;
            let found = found.as_ref()?;
            (found.health.repair_suggested && !s.closed.contains(&(b.name.clone(), *key)) && key_of(b) == Some(*key))
                .then(|| (b.name.clone(), found.clone()))
        })
    })
}

/// Whether an offer is up (the toasts are laid out only then).
pub(crate) fn pending(app: &SolveApp) -> bool {
    due(app).is_some()
}

/// The open sides to draw in the error colour: those of the body the offer is about.
pub(crate) fn overlay(app: &SolveApp) -> Option<Arc<Vec<[Vec3; 2]>>> {
    due(app).map(|(_, f)| f.open_sides).filter(|s| !s.is_empty())
}

/// What the toast says about `name`'s health.
pub(crate) fn text(name: &str, h: &MeshHealth) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut add = |id: &str, n: usize| {
        if n > 0 {
            parts.push(crate::i18n::format(id, &[("count", &n.to_string())]));
        }
    };
    add("mesh_health.holes", h.holes);
    add("mesh_health.open_edges", h.open_edges);
    add("mesh_health.non_manifold", h.non_manifold_edges);
    add("mesh_health.flipped", h.flipped_edges);
    add("mesh_health.degenerate", h.degenerate_triangles);
    add("mesh_health.duplicate", h.duplicate_triangles);
    crate::i18n::format("mesh_health.offer", &[("body", name), ("problems", &parts.join(", "))])
}

/// The toast's buttons: Repair, Repair and Convert (when the mesh is small enough to convert),
/// Close. Each with its scenario handle.
pub(crate) fn actions(h: &MeshHealth) -> Vec<(Action, String)> {
    let mut out = vec![(Action::Repair, crate::i18n::tr("mesh_health.repair").to_string())];
    if h.convert_size_ok {
        out.push((Action::RepairConvert, crate::i18n::tr("mesh_health.repair_convert").to_string()));
    }
    out.push((Action::Close, crate::i18n::tr("ui.close").to_string()));
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Repair,
    RepairConvert,
    Close,
}

impl Action {
    pub(crate) fn kind(self) -> crate::viewport::ToastKind {
        match self {
            Action::Repair => crate::viewport::ToastKind::Primary,
            Action::RepairConvert => crate::viewport::ToastKind::Secondary,
            Action::Close => crate::viewport::ToastKind::Dismiss,
        }
    }

    pub(crate) fn handle(self) -> &'static str {
        match self {
            Action::Repair => "mesh_health:repair",
            Action::RepairConvert => "mesh_health:repair_convert",
            Action::Close => "mesh_health:close",
        }
    }
}

/// The user clicked `action` on the offer for `name`.
pub(crate) fn act(app: &mut SolveApp, name: &str, action: Action) {
    let st = crate::open_meshing::shown_world(app);
    let key = st.body(name).and_then(key_of);
    if let Some(key) = key {
        STATE.with(|s| s.borrow_mut().closed.insert((name.to_string(), key)));
    }
    if action == Action::Close {
        return;
    }
    let repaired = match app.run("mesh.repair", serde_json::json!({"body": name})) {
        Ok(r) => r,
        Err(e) => {
            app.set_status(e, true);
            return;
        }
    };
    let summary = repair_summary(name, &repaired);
    if action == Action::RepairConvert {
        let closed = repaired["after"]["closed"].as_bool().unwrap_or(false);
        if !closed {
            app.set_status(crate::i18n::format("mesh_health.still_open", &[("body", name)]), true);
            return;
        }
        match app.run("mesh.convert", serde_json::json!({"body": name})) {
            Ok(_) => app.set_status(crate::i18n::format("mesh_health.converted", &[("summary", &summary)]), false),
            Err(e) => app.set_status(crate::i18n::format("mesh_health.convert_failed", &[("summary", &summary), ("error", &e)]), true),
        }
        return;
    }
    app.set_status(summary, false);
}

/// "Repaired “part”: filled 3 holes, …" from `mesh.repair`'s reply.
pub(crate) fn repair_summary(name: &str, r: &serde_json::Value) -> String {
    let n = |k: &str| r[k].as_u64().unwrap_or(0);
    let mut parts: Vec<String> = Vec::new();
    let mut add = |id: &str, count: u64| {
        if count > 0 {
            parts.push(crate::i18n::format(id, &[("count", &count.to_string())]));
        }
    };
    add("mesh_health.did_fill", n("filled_holes"));
    add("mesh_health.did_weld", n("welded_vertices"));
    add("mesh_health.did_split", n("split_edges"));
    add("mesh_health.did_flip", n("flipped_triangles"));
    add("mesh_health.did_remove", n("removed_degenerate") + n("removed_duplicate") + n("removed_non_manifold") + n("removed_pieces"));
    if parts.is_empty() {
        return crate::i18n::format("mesh_health.nothing", &[("body", name)]);
    }
    crate::i18n::format("mesh_health.repaired", &[("body", name), ("changes", &parts.join(", "))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_sides_of_a_display_mesh_are_its_unshared_sides() {
        // Two triangles sharing one side, corners split as the display mesh has them.
        let mut m = Mesh::default();
        let (a, b, c, d) = (Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::new(1., 1., 0.));
        m.positions.extend([a, b, c, b, d, c]);
        m.triangles.extend([[0, 1, 2], [3, 4, 5]]);
        let sides = open_sides(&m);
        assert_eq!(sides.len(), 4);
        assert!(!sides.iter().any(|s| (s[0] == b && s[1] == c) || (s[0] == c && s[1] == b)));
    }

    #[test]
    fn a_body_with_a_hole_is_offered_a_repair_and_says_what_is_wrong() {
        let p = vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
        // A tetrahedron missing one face: one hole of three sides.
        let t = vec![[0, 2, 1], [0, 1, 3], [1, 2, 3]];
        let found = check("part", &p, &t, &Mesh::default()).unwrap();
        assert!(found.health.repair_suggested);
        assert_eq!((found.health.holes, found.health.open_edges), (1, 3));
        let text = text("part", &found.health);
        assert!(text.contains("part") && text.contains('1') && text.contains('3'), "{text}");
        let actions: Vec<Action> = actions(&found.health).into_iter().map(|(a, _)| a).collect();
        assert_eq!(actions, vec![Action::Repair, Action::RepairConvert, Action::Close]);
    }
}
