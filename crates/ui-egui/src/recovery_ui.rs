//! Autosave ticks and the "Recover unsaved design?" window shown at launch.

use serde_json::json;
use solidcraft_engine::recovery::{self, Autosaver, Entry};
use solidcraft_engine::{Result, Session};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::SolveApp;
use crate::ui_kit;

/// A command that ran at least this long counts as a big operation: autosave right after it.
pub const BIG_OPERATION_MS: f64 = 1500.0;

/// After `autosave_after_changes` changes, the checkpoint waits for this pause in the work, so
/// it is not written in the middle of a burst of edits.
pub const IDLE_BEFORE_CHECKPOINT: Duration = Duration::from_secs(2);

/// A tab's autosaver has no clock of its own: [`tick`] tells it when its turn has come.
const SHARED_CADENCE: Duration = Duration::MAX;

/// Shared settings and cadence; each tab owns its own entry and change tracking.
pub struct Autosaves {
    pub dir: PathBuf,
    pub interval: Duration,
    pub(crate) active: Option<Autosaver>,
    last_at: Instant,
    /// Changes to the active design since its last checkpoint: each new design value counts one
    /// (the address it is at; only ever compared, never followed).
    changes: u32,
    seen_doc: usize,
    last_change: Instant,
}

impl Autosaves {
    /// Save the active design immediately, including when taking over a recovered entry.
    pub fn save(&mut self, session: &Session) -> Result<bool> {
        save_slot(&self.dir, &mut self.active, session, true, true)
    }
}

/// Bring one tab's autosave up to date. `due`: its turn has come. `wait`: write on this thread
/// and wait for it (Save, close, shutdown); otherwise the write runs on a worker thread, so a
/// scheduled autosave of several large designs never holds up the window (#3044).
fn save_slot(dir: &Path, slot: &mut Option<Autosaver>, session: &Session, due: bool, wait: bool) -> Result<bool> {
    // Clean tabs need no serialization or entry, even between scheduled saves.
    if !session.is_dirty() {
        if let Some(mut a) = slot.take() {
            // Rebase the active crash journal before deleting the autosave it may refer to.
            a.save(session)?;
            a.discard();
        }
        return Ok(false);
    }
    if !due {
        return Ok(false);
    }
    if slot.is_none() {
        *slot = Some(Autosaver::new(dir, SHARED_CADENCE)?);
    }
    match slot.as_mut() {
        Some(a) if wait => a.save(session),
        // Skips a tab whose previous write is still running.
        Some(a) => a.tick(session, true),
        None => Ok(false),
    }
}

/// Autosave every open design on the shared cadence, or a tab after its big operation.
pub fn tick(app: &mut SolveApp) {
    let mut big = std::mem::take(&mut app.big_operation);
    let Some(a) = app.autosave.as_mut() else { return };
    let due = a.last_at.elapsed() >= a.interval;
    if due {
        a.last_at = Instant::now();
    }
    // Enough changes and a pause: the active design's checkpoint now, not at the next interval.
    let doc = std::sync::Arc::as_ptr(&app.session.doc) as usize;
    if doc != a.seen_doc {
        a.seen_doc = doc;
        a.last_change = Instant::now();
        a.changes = a.changes.saturating_add(1);
    }
    let after = app.preferences.autosave_after_changes;
    if app.autosave_minutes > 0.0 && after > 0 && a.changes >= after && a.last_change.elapsed() >= IDLE_BEFORE_CHECKPOINT {
        big = true;
    }
    if due || big || !app.session.is_dirty() {
        a.changes = 0;
    }
    let mut error = None;
    for slot in app.docs.background_mut() {
        let big = std::mem::take(&mut slot.big_operation);
        if let Err(e) = save_slot(&a.dir, &mut slot.autosave, &slot.session, due || big, false) {
            error.get_or_insert(e);
        }
    }
    // Background writes must not replace the active design's crash-journal checkpoint.
    if let Err(e) = save_slot(&a.dir, &mut a.active, &app.session, due || big, false) {
        error.get_or_insert(e);
    }
    if let Some(e) = error {
        let msg = format!("autosave failed: {e}");
        if app.status.as_ref().is_none_or(|(s, _, _)| *s != msg) {
            app.set_status(msg, true);
        }
    }
}

/// Start autosaving into `dir` and queue the designs that crashed apps left there.
pub fn start(app: &mut SolveApp, dir: &std::path::Path, interval: std::time::Duration) {
    match Autosaver::new(dir, SHARED_CADENCE) {
        Ok(a) => {
            app.recoverable = recovery::orphans(dir);
            app.autosave = Some(Autosaves {
                dir: dir.to_path_buf(),
                interval,
                active: Some(a),
                last_at: Instant::now(),
                changes: 0,
                seen_doc: 0,
                last_change: Instant::now(),
            });
        }
        Err(e) => app.set_status(format!("autosave is off: {e}"), true),
    }
}

/// The app is closing: keep unsaved work for the next launch, drop everything else.
pub fn close(app: &mut SolveApp) {
    if let Some(mut a) = app.autosave.take() {
        for slot in app.docs.background_mut() {
            let _ = save_slot(&a.dir, &mut slot.autosave, &slot.session, true, true);
            if let Some(saver) = slot.autosave.take() {
                saver.close(&slot.session);
            }
        }
        let _ = a.save(&app.session);
        if let Some(saver) = a.active.take() {
            saver.close(&app.session);
        }
    }
}

/// One open tab, as an update keeps it ([`checkpoint_all`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KeptTab {
    pub name: String,
    /// Where the design is saved, if it is.
    pub path: Option<String>,
    /// Its recovery entry, when it has unsaved changes: they come back from there, unsaved.
    pub recovery: Option<String>,
}

/// Before Nuclear closes for an update: write a recovery checkpoint of every design with unsaved
/// changes, now, and check that each one opens again. The project files themselves are not
/// written (no Save, no new version). Fails, changing nothing the user sees, if any checkpoint
/// can't be written or read back.
pub(crate) fn checkpoint_all(app: &mut SolveApp) -> std::result::Result<(PathBuf, Vec<KeptTab>), String> {
    let Some(a) = app.autosave.as_mut() else {
        if crate::documents::any_dirty(app) {
            return Err("autosave is off, so unsaved changes can't be kept".into());
        }
        let dir = recovery::default_dir().unwrap_or_default();
        return Ok((
            dir,
            crate::documents::tabs_info(app)
                .into_iter()
                .zip(tab_paths(app))
                .map(|((name, _), path)| KeptTab { name, path, recovery: None })
                .collect(),
        ));
    };
    let dir = a.dir.clone();
    let mut tabs = Vec::new();
    let count = app.docs.count();
    let active = app.docs.active;
    for i in 0..count {
        let (session, slot): (&Session, &mut Option<Autosaver>) = if i == active || app.docs.slots_mut().is_empty() {
            (&app.session, &mut a.active)
        } else {
            match app.docs.slots_mut().get_mut(i).and_then(Option::as_mut) {
                Some(d) => (&d.session, &mut d.autosave),
                None => continue,
            }
        };
        let recovery = if session.is_dirty() {
            save_slot(&dir, slot, session, true, true).map_err(|e| format!("{}: {e}", session.doc.name))?;
            let id = slot.as_ref().map(|s| s.id.clone()).ok_or_else(|| format!("{}: no recovery entry", session.doc.name))?;
            recovery::load(&dir, &id).map_err(|e| format!("{}: the recovery copy doesn't open: {e}", session.doc.name))?;
            Some(id)
        } else {
            None
        };
        tabs.push(KeptTab { name: session.doc.name.clone(), path: session.path.clone(), recovery });
    }
    Ok((dir, tabs))
}

/// Each tab's file, in order.
fn tab_paths(app: &mut SolveApp) -> Vec<Option<String>> {
    let active = app.docs.active;
    let session_path = app.session.path.clone();
    if app.docs.slots_mut().is_empty() {
        return vec![session_path];
    }
    app.docs
        .slots_mut()
        .iter()
        .enumerate()
        .map(|(i, s)| if i == active { session_path.clone() } else { s.as_ref().and_then(|d| d.session.path.clone()) })
        .collect()
}

pub(crate) fn ago(secs: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(secs);
    let d = now.saturating_sub(secs);
    match d {
        0..=59 => crate::i18n::tr("recovery.just_now").to_string(),
        60..=3599 => crate::i18n::format("recovery.min_ago", &[("count", &(d / 60).to_string())]),
        3600..=86_399 => crate::i18n::format("recovery.hours_ago", &[("count", &(d / 3600).to_string())]),
        _ => crate::i18n::format("recovery.days_ago", &[("count", &(d / 86_400).to_string())]),
    }
}

pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    confirm_discard(app, ctx);
    // File view presents the same entries inline, without a second window covering them.
    if app.home.open || app.recoverable.is_empty() {
        return;
    }
    let mut act: Option<(Entry, bool)> = None;
    let mut copy: Option<Entry> = None;
    let (closed, action) = ui_kit::Window::new(egui::Id::new("sc_recover_prompt"), "restore", crate::i18n::tr_label("Recover unsaved design?"))
        .actions("", crate::i18n::tr_label("Later"), None)
        .show(ctx, true, |ui| {
            ui_kit::text(
                ui,
                crate::i18n::tr_label("Nuclear closed before these designs were saved. Their last autosave can be opened."),
                ui_kit::Text::Report("intro", false),
            );
            for (index, e) in app.recoverable.iter().take(20).enumerate() {
                ui_kit::divider(ui, &format!("entry:{index}"));
                ui_kit::label_actions(ui, &e.name, |ui| {
                    if ui_kit::button(ui, crate::i18n::tr_label("Recover"), ui_kit::Button::Normal).clicked() {
                        act = Some((e.clone(), true));
                    }
                    if ui_kit::button(ui, crate::i18n::tr_label("Open as Copy"), ui_kit::Button::Normal).clicked() {
                        copy = Some(e.clone());
                    }
                    if ui_kit::button(ui, crate::i18n::tr_label("Discard"), ui_kit::Button::Normal).clicked() {
                        act = Some((e.clone(), false));
                    }
                });
                let file = e.path.clone().unwrap_or_else(|| crate::i18n::tr("recovery.never_saved").to_string());
                let detail =
                    crate::i18n::format("recovery.detail", &[("file", &file), ("features", &e.features.to_string()), ("when", &ago(e.saved_at))]);
                ui_kit::text(ui, &detail, ui_kit::Text::Note(&format!("detail:{index}")));
            }
        });
    let later = closed || action != ui_kit::Action::None;
    match (act, copy) {
        (Some((entry, true)), _) => apply(app, entry, true),
        (Some((entry, false)), _) => ask_discard(app, entry),
        (None, Some(entry)) => apply_copy(app, entry),
        (None, None) => {}
    }
    if later {
        app.recoverable.clear();
    }
}

/// Discard asks first: it deletes the unsaved work for good.
pub(crate) fn ask_discard(app: &mut SolveApp, entry: Entry) {
    app.home.discard_recovery = Some(entry);
}

/// The confirmation a Discard waits for; Cancel keeps the entry offered.
fn confirm_discard(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(entry) = app.home.discard_recovery.clone() else { return };
    let (closed, action) = ui_kit::Confirm::new(egui::Id::new("sc_recovery_discard"), "delete", crate::i18n::tr_label("Discard unsaved work?"))
        .tone(ui_kit::Tone::Danger)
        .actions("Discard", "Cancel", None)
        .show(ctx, true, |ui| {
            let text = crate::i18n::format("recovery.discard_confirm", &[("name", &entry.name)]);
            ui_kit::text(ui, &text, ui_kit::Text::Report("discard", false));
        });
    match action {
        ui_kit::Action::Ok => {
            app.home.discard_recovery = None;
            apply(app, entry, false);
        }
        _ if closed || action == ui_kit::Action::Cancel => app.home.discard_recovery = None,
        _ => {}
    }
}

/// Recover as an untitled copy: the same work, but Save asks where to put it, so the original
/// file is never overwritten by it.
pub(crate) fn apply_copy(app: &mut SolveApp, entry: Entry) {
    if app.session.is_dirty() {
        app.set_status("save or discard the open design's changes before recovering another", true);
        return;
    }
    let dir_s = app.autosave.as_ref().map(|a| a.dir.clone()).or_else(recovery::default_dir).map(|d| d.to_string_lossy().to_string());
    app.recoverable.retain(|x| x.id != entry.id);
    let mut request = crate::file_load::Request::new(&entry.name, crate::file_load::Kind::Recover { id: entry.id.clone(), dir: dir_s });
    request.options.insert("copy".into(), json!(true));
    let _ = crate::file_load::begin_request(app, request);
}

/// Shared recovery action for the launch prompt and File view; dirty work is never replaced.
pub(crate) fn apply(app: &mut SolveApp, entry: Entry, recover: bool) {
    let dir_s = app.autosave.as_ref().map(|a| a.dir.clone()).or_else(recovery::default_dir).map(|d| d.to_string_lossy().to_string());
    app.recoverable.retain(|x| x.id != entry.id);
    if recover {
        if app.session.is_dirty() {
            app.set_status("save or discard the open design's changes before recovering another", true);
            app.recoverable.insert(0, entry);
            return;
        }
        // Rebuilt off the window thread like any other file; once it is in, it is
        // autosaved under this app's entry before the old entry goes.
        let kind = crate::file_load::Kind::Recover { id: entry.id.clone(), dir: dir_s };
        let _ = crate::file_load::begin_request(app, crate::file_load::Request::new(&entry.name, kind));
    } else {
        let _ = app.run("doc.recovery_discard", json!({"id": entry.id, "dir": dir_s}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Services, documents};
    use std::fs;

    fn app(tag: &str, interval: Duration) -> (SolveApp, PathBuf) {
        let dir = std::env::temp_dir().join(format!("solidcraft-recovery-tabs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut app = SolveApp::new(Session::default(), Services::default());
        start(&mut app, &dir, interval);
        (app, dir)
    }

    fn edit(app: &mut SolveApp) {
        app.run("solid.box", json!({"length": 10, "width": 10, "height": 10})).unwrap();
        // Tests control the cadence without relying on how long the command took.
        app.big_operation = false;
    }

    fn entries(dir: &Path) -> Vec<Entry> {
        let mut entries: Vec<Entry> = fs::read_dir(dir)
            .unwrap()
            .map(|p| p.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .map(|p| serde_json::from_slice(&fs::read(p).unwrap()).unwrap())
            .collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        entries
    }

    /// A tick, then wait for the writes it started on worker threads. Waiting writes nothing
    /// new: every design it would write was just written.
    fn tick_and_wait(app: &mut SolveApp) {
        tick(app);
        let Some(a) = app.autosave.as_mut() else { return };
        for slot in app.docs.background_mut() {
            if let Some(saver) = slot.autosave.as_mut() {
                let _ = saver.save(&slot.session);
            }
        }
        if let Some(saver) = a.active.as_mut() {
            let _ = saver.save(&app.session);
        }
    }

    fn name(app: &mut SolveApp, name: &str) {
        app.run("file.new", json!({"name": name})).unwrap();
    }

    #[test]
    fn dirty_background_tab_is_saved_and_offered_after_a_crash() {
        let (mut app, dir) = app("background", Duration::ZERO);
        name(&mut app, "Background A");
        edit(&mut app);
        let expected = app.session.doc.clone();
        documents::new_tab(&mut app);
        assert!(!app.session.is_dirty());
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir).len(), 1);
        assert!(recovery::orphans(&dir).is_empty(), "all live entries stay locked");
        drop(app); // Simulate a crash: release locks without a final save.
        let restarted = restart(&dir);
        assert_eq!(restarted.recoverable.len(), 1);
        let entry = &restarted.recoverable[0];
        assert_eq!(entry.name, "Background A");
        assert_eq!(recovery::load(&dir, &entry.id).unwrap().0, *expected);
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }

    fn restart(dir: &Path) -> SolveApp {
        let mut app = SolveApp::new(Session::default(), Services::default());
        start(&mut app, dir, Duration::ZERO);
        app
    }

    #[test]
    fn switching_to_a_clean_tab_keeps_the_background_entry_and_its_id() {
        let (mut app, dir) = app("clean-tab", Duration::ZERO);
        edit(&mut app);
        tick_and_wait(&mut app);
        let before = entries(&dir);
        documents::new_tab(&mut app);
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir), before, "the clean tab cannot delete another tab's entry");
        documents::switch(&mut app, 0);
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir), before, "switching back preserves identity and skips unchanged content");
        drop(app);
        assert_eq!(recovery::orphans(&dir), before);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn several_dirty_tabs_keep_distinct_entries_and_recover_their_own_designs() {
        let (mut app, dir) = app("several", Duration::ZERO);
        let mut expected = Vec::new();
        for i in 0..3 {
            if i > 0 {
                documents::new_tab(&mut app);
            }
            name(&mut app, &format!("Design {i}"));
            for _ in 0..=i {
                edit(&mut app);
            }
            expected.push(app.session.doc.clone());
        }
        tick_and_wait(&mut app);
        let saved = entries(&dir);
        assert_eq!(saved.len(), 3);
        let ids: std::collections::HashSet<_> = saved.iter().map(|e| &e.id).collect();
        assert_eq!(ids.len(), 3);
        for i in [0, 2, 1, 0] {
            documents::switch(&mut app, i);
            tick_and_wait(&mut app);
            assert_eq!(entries(&dir), saved);
        }
        drop(app);
        let mut restarted = restart(&dir);
        assert_eq!(restarted.recoverable.len(), 3);
        for (entry, doc) in saved.iter().zip(expected) {
            assert_eq!(recovery::load(&dir, &entry.id).unwrap().0, *doc);
            restarted.run("doc.recover", json!({"dir": dir, "id": entry.id})).unwrap();
            assert_eq!(*restarted.session.doc, *doc);
            assert!(restarted.session.is_dirty());
        }
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saving_and_closing_remove_only_the_affected_tabs_entry() {
        let (mut app, dir) = app("cleanup", Duration::ZERO);
        for i in 0..3 {
            if i > 0 {
                documents::new_tab(&mut app);
            }
            name(&mut app, &format!("Design {i}"));
            edit(&mut app);
        }
        tick_and_wait(&mut app);
        let saved = entries(&dir);
        // Cleanup is immediate, even when the next autosave is far away.
        app.autosave.as_mut().unwrap().interval = Duration::from_secs(3600);
        app.run("file.save_as", json!({"path": dir.join("saved.solidcraft")})).unwrap();
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir), saved[..2]);
        documents::close(&mut app, 0, false);
        documents::answer_prompt(&mut app, documents::Answer::Cancel);
        assert_eq!(entries(&dir), saved[..2], "cancelling close keeps recovery");
        documents::close(&mut app, 0, true); // Discard a background tab.
        assert_eq!(entries(&dir), saved[1..2]);
        documents::switch(&mut app, 0);
        documents::close(&mut app, 0, true); // Discard the active tab.
        assert!(entries(&dir).is_empty());
        edit(&mut app);
        app.autosave.as_mut().unwrap().save(&app.session).unwrap();
        assert_eq!(entries(&dir).len(), 1);
        documents::close(&mut app, 0, true); // Last tab becomes a fresh blank design.
        assert!(entries(&dir).is_empty());
        drop(app);
        assert!(recovery::orphans(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shutdown_keeps_all_unsaved_tabs_but_confirmed_quit_discards_them() {
        for discard in [false, true] {
            let (mut app, dir) = app(if discard { "quit" } else { "shutdown" }, Duration::from_secs(3600));
            edit(&mut app);
            documents::new_tab(&mut app);
            edit(&mut app);
            if discard {
                // Make entries first, then exercise Don't Save for every design.
                app.autosave.as_mut().unwrap().interval = Duration::ZERO;
                tick_and_wait(&mut app);
                assert_eq!(entries(&dir).len(), 2);
                documents::request_quit(&mut app);
                documents::answer_prompt(&mut app, documents::Answer::DontSave);
                documents::answer_prompt(&mut app, documents::Answer::DontSave);
                assert!(app.quit_requested);
            }
            close(&mut app);
            assert_eq!(recovery::orphans(&dir).len(), if discard { 0 } else { 2 });
            assert!(app.docs.background_mut().all(|s| s.autosave.is_none()), "shutdown releases every lock");
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn cadence_and_big_operations_follow_the_document_and_preferences() {
        let (mut app, dir) = app("cadence", Duration::from_secs(3600));
        app.session.crash_journal = true;
        edit(&mut app);
        app.big_operation = true;
        documents::new_tab(&mut app);
        assert!(app.session.crash_journal);
        assert!(app.docs.background_mut().all(|s| !s.session.crash_journal));
        assert!(!app.big_operation);
        edit(&mut app);
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir).len(), 1, "only the background big operation is due");
        assert!(app.docs.background_mut().all(|s| !s.big_operation));
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir).len(), 1, "the ordinary active edit waits for the interval");
        app.autosave_minutes = 0.00001;
        crate::prefs::set_autosave(&mut app);
        app.autosave.as_mut().unwrap().last_at = Instant::now() - Duration::from_secs(1);
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir).len(), 2, "changed preferences apply to every tab");
        drop(app);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Spec §6: besides the interval, a checkpoint follows a number of changes once the work
    /// pauses, so a crash loses a few changes rather than minutes; 0 turns that off.
    #[test]
    fn a_checkpoint_follows_enough_changes_once_the_work_pauses() {
        let (mut app, dir) = app("changes", Duration::from_secs(3600));
        // A tab of its own: its autosaver is made when its first checkpoint is due.
        documents::new_tab(&mut app);
        let paused = |app: &mut SolveApp| app.autosave.as_mut().unwrap().last_change = Instant::now() - IDLE_BEFORE_CHECKPOINT;
        // Off (0): only the interval writes, however many changes.
        app.preferences.autosave_after_changes = 0;
        for _ in 0..3 {
            edit(&mut app);
            tick_and_wait(&mut app);
        }
        paused(&mut app);
        tick_and_wait(&mut app);
        assert!(entries(&dir).is_empty(), "turned off");
        // On: three changes are there, but the work has not paused yet.
        app.preferences.autosave_after_changes = 3;
        edit(&mut app);
        tick_and_wait(&mut app);
        assert!(entries(&dir).is_empty(), "enough changes, but no pause yet");
        paused(&mut app);
        tick_and_wait(&mut app);
        assert_eq!(entries(&dir).len(), 1, "enough changes and a pause: a checkpoint");
        assert_eq!(entries(&dir)[0].features, 4);
        drop(app);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_failed_autosave_does_not_skip_the_other_tabs() {
        let (mut app, dir) = app("failure", Duration::ZERO);
        name(&mut app, "A");
        edit(&mut app);
        tick_and_wait(&mut app);
        let id = entries(&dir)[0].id.clone();
        let blocked = dir.join(format!("{id}.sc"));
        fs::remove_file(&blocked).unwrap();
        fs::create_dir(&blocked).unwrap();
        edit(&mut app);
        documents::new_tab(&mut app);
        name(&mut app, "B");
        edit(&mut app);
        // The writes run on worker threads: a failure is reported by a later tick.
        let failed = |app: &SolveApp| app.status.as_ref().is_some_and(|(message, _, error)| *error && message.contains("autosave failed"));
        let deadline = Instant::now() + Duration::from_secs(60);
        tick(&mut app);
        while !failed(&app) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            tick(&mut app);
        }
        assert!(failed(&app));
        tick_and_wait(&mut app);
        let saved = entries(&dir);
        assert_eq!(saved.len(), 2);
        assert_eq!(recovery::load(&dir, &saved[1].id).unwrap().0, *app.session.doc);
        // Retrying at the next tick also recovers the previously failing tab.
        fs::remove_dir(&blocked).unwrap();
        tick_and_wait(&mut app);
        assert_eq!(recovery::load(&dir, &id).unwrap().0.features.len(), 2);
        drop(app);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_tab_closed_while_its_autosave_is_written_leaves_nothing_to_recover() {
        let (mut app, dir) = app("discard-race", Duration::ZERO);
        name(&mut app, "Closed");
        // Enough of a design that its write is still running when the tab is closed.
        for i in 0..40 {
            app.run("solid.cylinder", json!({"radius": 3, "height": 5, "base": [i * 8, 0, 0], "operation": "new"})).unwrap();
        }
        app.big_operation = false;
        documents::new_tab(&mut app);
        tick(&mut app); // Starts writing the background tab on a worker thread.
        documents::close(&mut app, 0, true); // Don't Save, right away.
        let files = || fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect::<Vec<_>>();
        // A write that outlived the close would recreate the entry; give it time to.
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            assert!(entries(&dir).is_empty(), "the closed design came back: {:?}", files());
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(app);
        assert!(recovery::orphans(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    fn entry(id: &str, name: &str) -> Entry {
        Entry { id: id.into(), path: None, name: name.into(), saved_at: 0, features: 3 }
    }

    /// Open as Copy recovers the work as an untitled design (Save asks where), so the original file
    /// is never its target; Discard asks first and Cancel keeps the entry offered.
    #[test]
    fn open_as_copy_leaves_the_original_and_discard_asks_first() {
        let (mut a, dir) = app("copy", Duration::ZERO);
        let original = dir.with_extension("original.solidcraft");
        edit(&mut a);
        a.run("file.save", json!({"path": original})).unwrap();
        let saved = fs::read(&original).unwrap();
        a.run("solid.cylinder", json!({"radius": 2, "height": 4, "base": [30, 0, 0], "operation": "new"})).unwrap();
        a.big_operation = false;
        let expected = a.session.doc.clone();
        tick_and_wait(&mut a);
        drop(a); // A crash: the entry stays.

        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        start(&mut h.app, &dir, Duration::ZERO);
        assert_eq!(h.app.recoverable.len(), 1);
        h.frames(3);
        h.step(&json!({"widget": "Discard"})).unwrap();
        h.frames(2);
        assert!(h.app.home.discard_recovery.is_some(), "Discard asks before deleting the work");
        h.step(&json!({"widget": "Cancel"})).unwrap();
        h.frames(2);
        assert!(h.app.home.discard_recovery.is_none());
        assert_eq!(h.app.recoverable.len(), 1, "Cancel keeps the entry offered");

        h.step(&json!({"widget": "Open as Copy"})).unwrap();
        for _ in 0..600 {
            h.frames(1);
            if !h.app.file_load.busy() && h.app.session.doc.features.len() == expected.features.len() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(h.app.session.doc.features.len(), expected.features.len(), "the recovered work is open");
        assert!(h.app.session.path.is_none(), "a copy is untitled: Save asks where");
        assert_eq!(fs::read(&original).unwrap(), saved, "the original file is untouched");
        drop(h);
        let _ = fs::remove_file(original);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn file_view_recovery_is_inline_and_the_design_workspace_keeps_the_prompt() {
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = true;
        h.app.recoverable = vec![entry("a", "Bracket"), entry("b", "Housing")];
        h.frames(4);
        assert!(crate::scenario::handle_at("home:recovery:recover").is_some());
        assert!(h.widget("Later").is_none(), "the recovery window must not cover File view");
        assert_eq!(h.app.recoverable.len(), 2);
        h.step(&json!({"click": {"handle": "home:recover"}})).unwrap();
        h.frames(2);
        assert!(crate::scenario::handle_at("home:recovery:0:recover").is_some());
        assert!(crate::scenario::handle_at("home:recovery:1:discard").is_some());
        assert!(h.widget("Later").is_none());
        h.app.home.open = false;
        h.frames(4);
        assert!(h.widget("Later").is_some());
        assert_eq!(h.app.recoverable.len(), 2);
    }

    #[test]
    fn recovered_sessions_are_a_card_with_one_row_each_and_later_keeps_them_for_next_launch() {
        let mut h = crate::scenario::Harness::new();
        h.app.home.open = false;
        h.app.recoverable = vec![entry("a", "Bracket"), entry("b", "Housing")];
        h.frames(4);
        assert!(crate::scenario::handle_at("dialog:close").is_some(), "a kit card");
        assert!(h.widget("Recover").is_some() && h.widget("Discard").is_some() && h.widget("Later").is_some());
        assert!(crate::scenario::handle_at("dialog:cell:Bracket").is_some(), "one row per design");
        assert!(crate::scenario::handle_at("dialog:cell:Housing").is_some());
        h.step(&json!({"widget": "Later"})).unwrap();
        h.frames(2);
        assert!(h.app.recoverable.is_empty(), "Later hides the card for this launch");
    }
}
