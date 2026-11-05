//! The session an update closes and reopens (docs/nuclear/updates.md): which designs were open,
//! in which order, and the recovery checkpoints that hold their unsaved changes. Written by the
//! closing version, read once by the next start (the new version, or the previous one after a
//! rollback, which reads its own checkpoints).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::SolveApp;
use crate::recovery_ui::KeptTab;

/// A session older than this is not restored (the update never happened, or the user started
/// Nuclear much later): its recovery entries are offered the usual way instead.
const MAX_AGE_S: u64 = 24 * 3600;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub from: String,
    pub to: String,
    pub created: u64,
    /// The recovery folder the checkpoints are in.
    pub recovery_dir: PathBuf,
    pub active: usize,
    pub tabs: Vec<KeptTab>,
}

fn file(updates: &Path) -> PathBuf {
    updates.join("session.json")
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Protect the open designs before closing for the update: checkpoint unsaved changes (checked
/// to open again) and write down the session. Fails, closing nothing, if any of it fails.
pub fn protect(app: &mut SolveApp, updates: &Path, to: &str) -> Result<Kept, String> {
    let (recovery_dir, tabs) = crate::recovery_ui::checkpoint_all(app)?;
    let kept =
        Kept { from: super::current_version().to_string(), to: to.to_string(), created: unix_now(), recovery_dir, active: app.docs.active, tabs };
    let bytes = serde_json::to_vec_pretty(&kept).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(updates).map_err(|e| format!("{}: {e}", updates.display()))?;
    super::apply::write_atomic(&file(updates), &bytes).map_err(|e| format!("{}: {e}", file(updates).display()))?;
    Ok(kept)
}

/// The session an update left, if one is waiting for this start: recent, and for this version
/// (the new one, or the previous one after a rollback). It is taken: read once.
pub fn take(updates: &Path, running: &str) -> Option<Kept> {
    let path = file(updates);
    let kept: Kept = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let fresh = unix_now().saturating_sub(kept.created) <= MAX_AGE_S;
    if !fresh || (kept.to != running && kept.from != running) {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let _ = std::fs::rename(&path, updates.join("session.restored.json"));
    Some(kept)
}

/// Whether an update session waits for this start (without taking it): the host then skips its
/// usual start page and "reopen last designs".
pub fn pending(updates: &Path, running: &str) -> bool {
    std::fs::read(file(updates))
        .ok()
        .and_then(|b| serde_json::from_slice::<Kept>(&b).ok())
        .is_some_and(|k| unix_now().saturating_sub(k.created) <= MAX_AGE_S && (k.to == running || k.from == running))
}

/// Reopen the kept session: designs with unsaved changes from their checkpoints (with their file
/// path, still unsaved), the others from their files. Their checkpoints are no longer offered
/// as "recover unsaved design?". Returns how many designs are being opened.
pub fn restore(app: &mut SolveApp, kept: &Kept) -> usize {
    let dir = kept.recovery_dir.to_string_lossy().to_string();
    let ids: Vec<&str> = kept.tabs.iter().filter_map(|t| t.recovery.as_deref()).collect();
    app.recoverable.retain(|e| !ids.contains(&e.id.as_str()));
    let mut opened = 0;
    for tab in &kept.tabs {
        if let Some(id) = &tab.recovery {
            let request = crate::file_load::Request::new(&tab.name, crate::file_load::Kind::Recover { id: id.clone(), dir: Some(dir.clone()) });
            if crate::file_load::begin_request(app, request).is_ok() {
                opened += 1;
            }
        } else if let Some(path) = tab.path.as_deref().filter(|p| Path::new(p).is_file()) {
            app.open_path_async(path);
            opened += 1;
        }
    }
    if opened > 0 {
        app.home.open = false;
    }
    opened
}

/// The control channel's view of a kept session (tests).
pub fn describe(kept: &Kept) -> serde_json::Value {
    json!({"from": kept.from, "to": kept.to, "tabs": kept.tabs.len(), "unsaved": kept.tabs.iter().filter(|t| t.recovery.is_some()).count()})
}
