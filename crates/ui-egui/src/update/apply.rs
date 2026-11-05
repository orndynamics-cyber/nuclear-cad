//! The update helper (docs/nuclear/updates.md): a copy of the running program, started as Nuclear
//! closes with `--nuclear-apply-update <plan.json>`. It never opens a window. It waits until no
//! Nuclear is running, swaps the staged files into the installation (moving the old ones aside,
//! never overwriting a running program or anything that isn't part of the package), starts the
//! new version and waits for it to report a healthy start. If any step fails, or the new version
//! doesn't start, it puts the previous version and its settings back and starts that instead.
//!
//! Every step is written to a journal beside the installation first, so an interrupted swap
//! (power loss, a killed helper) is finished or undone at the next start ([`recover`]).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::stage::{WORK_DIR, copy_tree};

/// The argument that makes the program act as the update helper.
pub const HELPER_ARG: &str = "--nuclear-apply-update";
/// Set for the new version the helper starts: where to report a healthy start.
pub const HEALTH_ENV: &str = "NUCLEAR_UPDATE_HEALTH";
/// The same update that failed this many times is not tried again automatically.
pub const MAX_ATTEMPTS: u32 = 2;

/// What the app hands the helper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub from_version: String,
    pub to_version: String,
    /// The installation folder ([`super::stage::Install::root`]).
    pub root: PathBuf,
    /// The program relative to `root`.
    pub program: String,
    /// The staged package.
    pub payload: PathBuf,
    /// Its top-level names: what is replaced.
    pub entries: Vec<String>,
    /// The updates folder (state, locks, backups, log).
    pub updates: PathBuf,
    /// The settings folder and the files in it to keep a copy of (restored on rollback).
    pub settings: Option<PathBuf>,
    pub settings_files: Vec<String>,
    /// Arguments for the restarted program (a control port, for automation).
    pub args: Vec<String>,
    /// How long the new version has to report a healthy start.
    pub health_timeout_s: u64,
    /// The helper runs with administrator rights (Windows, Program Files).
    pub elevated: bool,
}

/// How an update attempt ended, kept in `state.json` for the app to report once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// `installed`, `rolled_back` or `failed` (nothing was changed).
    pub result: String,
    pub from: String,
    pub to: String,
    pub reason: String,
    pub at: u64,
    /// The app has told the user.
    #[serde(default)]
    pub reported: bool,
}

/// The updates folder's `state.json`: attempts per version (loop protection) and the last outcome.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub attempts: BTreeMap<String, u32>,
    pub last: Option<Outcome>,
}

impl State {
    pub fn load(updates: &Path) -> State {
        std::fs::read(updates.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, updates: &Path) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let _ = write_atomic(&updates.join("state.json"), &bytes);
        }
    }
}

/// The journal of a swap, beside the installation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub from: String,
    pub to: String,
    /// `swapping`, `starting`, `committed` or `rolled_back`.
    pub state: String,
    pub steps: Vec<Step>,
    pub incoming: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub entry: String,
    /// The installation had this entry before the update.
    pub had_old: bool,
    /// It was moved to `previous/`.
    pub old_moved: bool,
    /// The new one is in place.
    pub new_placed: bool,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Write a file whole or not at all.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

fn journal_path(root: &Path) -> PathBuf {
    root.join(WORK_DIR).join("journal.json")
}

fn write_journal(root: &Path, j: &Journal) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(j).map_err(|e| e.to_string())?;
    write_atomic(&journal_path(root), &bytes).map_err(|e| format!("writing the update journal: {e}"))
}

pub fn read_journal(root: &Path) -> Option<Journal> {
    std::fs::read(journal_path(root)).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// A log of what the helper did, in the updates folder (local only).
struct Log(Option<File>);

impl Log {
    fn open(updates: &Path) -> Log {
        Log(std::fs::OpenOptions::new().create(true).append(true).open(updates.join("helper.log")).ok())
    }
    fn line(&mut self, text: &str) {
        if let Some(f) = &mut self.0 {
            let _ = writeln!(f, "{} {text}", unix_now());
        }
    }
}

// ---- running instances --------------------------------------------------------------------

/// Each running Nuclear holds a lock on `instances/<pid>.lock` in the updates folder; the helper
/// waits until none is held, and Update and Restart refuses while another window is open.
pub fn register_instance(updates: &Path) -> Option<File> {
    let dir = updates.join("instances");
    std::fs::create_dir_all(&dir).ok()?;
    // Locks of instances that have ended.
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        if File::open(&p).is_ok_and(|f| f.try_lock().is_ok()) {
            let _ = std::fs::remove_file(&p);
        }
    }
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(format!("{}.lock", std::process::id()))).ok()?;
    f.lock().ok()?;
    Some(f)
}

/// Other running instances (not this process).
pub fn other_instances(updates: &Path) -> usize {
    let own = format!("{}.lock", std::process::id());
    std::fs::read_dir(updates.join("instances"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy() != own)
        .filter(|e| File::open(e.path()).is_ok_and(|f| f.try_lock().is_err()))
        .count()
}

fn any_instance(updates: &Path) -> bool {
    std::fs::read_dir(updates.join("instances")).into_iter().flatten().flatten().any(|e| File::open(e.path()).is_ok_and(|f| f.try_lock().is_err()))
}

// ---- health -------------------------------------------------------------------------------

/// Called by the app once its window is up: if an update helper started it, tell the helper it
/// started well.
pub fn report_healthy(version: &str) {
    if let Some(path) = std::env::var_os(HEALTH_ENV) {
        let _ = write_atomic(Path::new(&path), format!("ok {version}").as_bytes());
    }
}

// ---- the helper ---------------------------------------------------------------------------

/// Retry an operation a locked file may block (an antivirus scan, an Explorer preview), backing
/// off for up to about eight seconds.
fn retry<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut wait = Duration::from_millis(250);
    let mut last = None;
    for _ in 0..6 {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(e),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(wait);
        wait *= 2;
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("failed")))
}

/// Remove a file or folder tree, if there.
fn remove_any(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// Undo a swap as far as the journal says it got: new entries out, old entries back.
fn roll_back(root: &Path, j: &mut Journal, log: &mut Log) -> Result<(), String> {
    let previous = root.join(WORK_DIR).join("previous");
    let mut problems = Vec::new();
    for step in j.steps.iter_mut().rev() {
        let target = root.join(&step.entry);
        if step.new_placed {
            // Back into incoming (kept for diagnosis); a failure here leaves the new file, which
            // the old one then can't replace.
            let parked = j.incoming.join(&step.entry);
            remove_any(&parked);
            if let Err(e) = retry(|| std::fs::rename(&target, &parked)) {
                problems.push(format!("{}: {e}", step.entry));
                continue;
            }
            step.new_placed = false;
        }
        if step.old_moved {
            if let Err(e) = retry(|| std::fs::rename(previous.join(&step.entry), &target)) {
                problems.push(format!("{}: {e}", step.entry));
                continue;
            }
            step.old_moved = false;
        }
    }
    j.state = "rolled_back".into();
    let _ = write_journal(root, j);
    log.line(&format!("rolled back {} -> {}: {}", j.to, j.from, if problems.is_empty() { "ok".into() } else { problems.join("; ") }));
    if problems.is_empty() { Ok(()) } else { Err(problems.join("; ")) }
}

/// Swap the staged entries in. On failure the journal is rolled back before returning.
fn swap(root: &Path, j: &mut Journal, entries: &[String], log: &mut Log) -> Result<(), String> {
    let previous = root.join(WORK_DIR).join("previous");
    remove_any(&previous);
    std::fs::create_dir_all(&previous).map_err(|e| format!("{}: {e}", previous.display()))?;
    for entry in entries {
        let target = root.join(entry);
        let had_old = target.exists();
        j.steps.push(Step { entry: entry.clone(), had_old, ..Default::default() });
        write_journal(root, j)?;
        let index = j.steps.len() - 1;
        if had_old {
            if let Err(e) = retry(|| std::fs::rename(&target, previous.join(entry))) {
                let reason = format!("{entry} is in use by another program ({e})");
                log.line(&reason);
                let _ = roll_back(root, j, log);
                return Err(reason);
            }
            if let Some(s) = j.steps.get_mut(index) {
                s.old_moved = true;
            }
            write_journal(root, j)?;
        }
        if let Err(e) = retry(|| std::fs::rename(j.incoming.join(entry), &target)) {
            let reason = format!("putting the new {entry} in place failed ({e})");
            log.line(&reason);
            let _ = roll_back(root, j, log);
            return Err(reason);
        }
        if let Some(s) = j.steps.get_mut(index) {
            s.new_placed = true;
        }
        write_journal(root, j)?;
        log.line(&format!("placed {entry}"));
    }
    Ok(())
}

/// Start the program at `root/program` for the helper; `health` is where it reports its start.
fn launch(plan: &Plan, health: Option<&Path>) -> std::io::Result<std::process::Child> {
    let program = plan.root.join(&plan.program);
    let mut command = std::process::Command::new(&program);
    command.args(&plan.args).current_dir(&plan.root);
    match health {
        Some(h) => command.env(HEALTH_ENV, h),
        None => command.env_remove(HEALTH_ENV),
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Its own process group, detached from the helper.
        command.creation_flags(0x0000_0200 | 0x0000_0008);
    }
    command.spawn()
}

/// Copy the settings files aside before the new version can change them.
fn back_up_settings(plan: &Plan) -> Option<PathBuf> {
    let settings = plan.settings.as_ref()?;
    let backup = plan.updates.join("backup").join(&plan.from_version);
    let _ = std::fs::create_dir_all(&backup);
    for f in &plan.settings_files {
        let src = settings.join(f);
        if src.is_file() {
            let _ = std::fs::copy(&src, backup.join(f));
        }
    }
    Some(backup)
}

/// Put the settings back as they were before the new version ran (rollback).
fn restore_settings(plan: &Plan, backup: &Path, log: &mut Log) {
    let Some(settings) = &plan.settings else { return };
    for f in &plan.settings_files {
        let saved = backup.join(f);
        if saved.is_file() {
            match std::fs::copy(&saved, settings.join(f)) {
                Ok(_) => log.line(&format!("restored settings file {f}")),
                Err(e) => log.line(&format!("could not restore settings file {f}: {e}")),
            }
        }
    }
}

/// Wait for the started program to report `ok <version>`, or to end, or for the time limit.
fn wait_healthy(child: &mut std::process::Child, health: &Path, version: &str, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if std::fs::read_to_string(health).is_ok_and(|s| s.trim() == format!("ok {version}")) {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("the new version closed as it started ({status})"));
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("the new version didn't finish starting within {} s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Run the helper for the plan at `plan_path`. Returns the process exit code.
pub fn run_helper(plan_path: &Path) -> i32 {
    let Some(plan) = std::fs::read(plan_path).ok().and_then(|b| serde_json::from_slice::<Plan>(&b).ok()) else {
        return 2;
    };
    let mut log = Log::open(&plan.updates);
    log.line(&format!("helper: {} -> {} in {}", plan.from_version, plan.to_version, plan.root.display()));
    // One helper at a time.
    let Ok(lock) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(plan.updates.join("apply.lock")) else { return 3 };
    if lock.try_lock().is_err() {
        log.line("another update helper is running");
        return 3;
    }
    let outcome = apply(&plan, &mut log);
    let mut state = State::load(&plan.updates);
    match &outcome {
        Ok(()) => {
            state.attempts.remove(&plan.to_version);
        }
        Err(_) => {
            *state.attempts.entry(plan.to_version.clone()).or_default() += 1;
        }
    }
    let (result, reason) = match &outcome {
        Ok(()) => ("installed".to_string(), String::new()),
        Err((r, why)) => (r.to_string(), why.clone()),
    };
    log.line(&format!("helper: {result} {reason}"));
    state.last = Some(Outcome { result, from: plan.from_version.clone(), to: plan.to_version.clone(), reason, at: unix_now(), reported: false });
    state.save(&plan.updates);
    let _ = std::fs::remove_file(plan_path);
    i32::from(outcome.is_err())
}

/// The helper's work. Err: (`rolled_back` | `failed`, why); the previous version has been started.
fn apply(plan: &Plan, log: &mut Log) -> Result<(), (&'static str, String)> {
    let failed = |log: &mut Log, why: String| {
        // Nothing was changed: start the version the user had.
        if let Err(e) = launch(plan, None) {
            log.line(&format!("could not start the previous version: {e}"));
        }
        Err(("failed", why))
    };
    // Loop protection: the same update failing again and again is not retried.
    if State::load(&plan.updates).attempts.get(&plan.to_version).copied().unwrap_or(0) >= MAX_ATTEMPTS {
        return failed(log, format!("the update to {} already failed {MAX_ATTEMPTS} times", plan.to_version));
    }
    // Wait for every Nuclear to close (this one is closing now).
    let start = Instant::now();
    while any_instance(&plan.updates) {
        if start.elapsed() > Duration::from_secs(120) {
            return failed(log, "Nuclear was still running two minutes later".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // A journal left by an interrupted helper is settled first.
    if let Some(j) = read_journal(&plan.root).filter(|j| j.state == "swapping" || j.state == "starting") {
        let mut j = j;
        log.line("an earlier update was interrupted; undoing it first");
        if let Err(e) = roll_back(&plan.root, &mut j, log) {
            return failed(log, format!("an earlier interrupted update couldn't be undone: {e}"));
        }
    }
    let backup = back_up_settings(plan);
    // The staged files must be on the installation's file system for the swap to be renames.
    let work = plan.root.join(WORK_DIR);
    let incoming = if plan.payload.starts_with(&work) {
        plan.payload.clone()
    } else {
        let incoming = work.join(format!("incoming-{}", plan.to_version));
        remove_any(&incoming);
        if let Err(e) =
            std::fs::create_dir_all(&work).map_err(|e| e.to_string()).and_then(|()| copy_tree(&plan.payload, &incoming).map_err(|f| f.detail))
        {
            remove_any(&incoming);
            return failed(log, format!("staging the update next to Nuclear failed: {e}"));
        }
        incoming
    };
    let mut journal = Journal { from: plan.from_version.clone(), to: plan.to_version.clone(), state: "swapping".into(), steps: Vec::new(), incoming };
    if let Err(e) = write_journal(&plan.root, &journal) {
        return failed(log, e);
    }
    if let Err(why) = swap(&plan.root, &mut journal, &plan.entries, log) {
        return failed(log, why);
    }
    journal.state = "starting".into();
    let _ = write_journal(&plan.root, &journal);
    // Start the new version and wait for it to say it is up.
    let health = plan.updates.join(format!("health-{}", std::process::id()));
    let _ = std::fs::remove_file(&health);
    let started = launch(plan, Some(&health))
        .map_err(|e| format!("the new version couldn't be started: {e}"))
        .and_then(|mut child| wait_healthy(&mut child, &health, &plan.to_version, Duration::from_secs(plan.health_timeout_s.clamp(5, 600))));
    let _ = std::fs::remove_file(&health);
    match started {
        Ok(()) => {
            journal.state = "committed".into();
            let _ = write_journal(&plan.root, &journal);
            remove_any(&work.join("previous"));
            remove_any(&journal.incoming);
            log.line(&format!("{} started and reported healthy", plan.to_version));
            Ok(())
        }
        Err(why) => {
            log.line(&why);
            let undone = roll_back(&plan.root, &mut journal, log);
            if let Some(b) = &backup {
                restore_settings(plan, b, log);
            }
            if let Err(e) = launch(plan, None) {
                log.line(&format!("could not start the previous version: {e}"));
            }
            match undone {
                Ok(()) => {
                    // Everything is back: the moved-aside folder is empty and the staged copy
                    // isn't needed (the download is kept for a retry).
                    remove_any(&work.join("previous"));
                    remove_any(&journal.incoming);
                    Err(("rolled_back", why))
                }
                Err(e) => Err(("rolled_back", format!("{why}; restoring the previous version also reported: {e}"))),
            }
        }
    }
}

/// At start: an update journal that says a swap was interrupted (no helper is running) is
/// settled. When this program is the new version and the swap was complete, the update went
/// through: it is committed. When it is the previous version, the swap is undone. Returns a line for the log, if anything was done.
pub fn recover(root: &Path, updates: &Path, running_version: &str) -> Option<String> {
    let mut j = read_journal(root)?;
    if j.state != "swapping" && j.state != "starting" {
        return None;
    }
    // A helper still at work holds this lock.
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(updates.join("apply.lock")).ok()?;
    if lock.try_lock().is_err() {
        return None;
    }
    let mut log = Log::open(updates);
    if j.state == "starting" && running_version == j.to {
        j.state = "committed".into();
        let _ = write_journal(root, &j);
        remove_any(&root.join(WORK_DIR).join("previous"));
        remove_any(&j.incoming);
        log.line(&format!("recovered: {} started without its helper; committed", j.to));
        return Some(format!("update to {} committed", j.to));
    }
    // The previous version is running: undo the rest. (A new version running from a swap that
    // never reached `starting` is left for the next helper, which settles the journal first.)
    if running_version != j.from {
        return None;
    }
    let result = roll_back(root, &mut j, &mut log);
    Some(match result {
        Ok(()) => format!("an interrupted update to {} was undone", j.to),
        Err(e) => format!("an interrupted update to {} could only partly be undone: {e}", j.to),
    })
}
