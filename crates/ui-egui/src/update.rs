//! Updates (docs/nuclear/updates.md). The installed version and an update status sit in the
//! top-right corner of the application bar: a checkmark when a check just confirmed this is the
//! newest release, an amber alert when a newer one is available, a spinner while checking, and a
//! neutral mark when updates couldn't be checked (offline, server down) or aren't set up in this
//! build. Clicking it opens the update panel: versions, size, release notes, Check for Updates and
//! one action, Update and Restart.
//!
//! Checks run on a worker thread after start and then at the interval Preferences sets, backing
//! off after failures; opening Nuclear never waits for the network. A check downloads the signed
//! release manifest from the Nuclear update endpoint compiled into the build ([`manifest`]) and
//! sends nothing about the user or their designs. Nothing is downloaded or installed until the
//! user chooses Update and Restart. Then:
//!
//! 1. the package is downloaded (an interrupted download continues later), checked against the
//!    signed manifest's size and SHA-256, unpacked and staged beside the installation
//!    ([`stage`]); the user keeps working and can cancel;
//! 2. a running operation is waited for, an open feature dialog is cancelled, and every design
//!    with unsaved changes gets a recovery checkpoint that is read back ([`session`]); no file is
//!    saved and no version is made;
//! 3. Nuclear closes and a copy of it, the helper ([`apply`]), swaps the staged files in, keeping
//!    the previous ones until the new version reports a healthy start, and rolls everything (the
//!    settings too) back if it doesn't;
//! 4. the new version reopens the designs, unsaved changes included.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{Align2, FontId, Rect, Sense, Stroke, pos2, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::SolveApp;
use crate::theme::Tokens;
use crate::ui_kit;

#[cfg(not(target_arch = "wasm32"))]
pub mod apply;
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod session;
#[cfg(not(target_arch = "wasm32"))]
pub mod stage;

use manifest::{Endpoint, Manifest, Offer};

/// Where the version text starts in the status chip, and the room after it.
pub const CHIP_TEXT_X: f32 = 30.0;
pub const CHIP_RIGHT_PAD: f32 = 10.0;
/// Check for Updates can't be pressed more often than this.
const MANUAL_COOLDOWN_S: f64 = 5.0;
/// The first automatic check waits this long after start, so it never competes with opening.
const FIRST_CHECK_DELAY_S: f64 = 3.0;
/// After failed checks, the next one waits 5 min, 15 min, 45 min, … up to this.
const MAX_BACKOFF_S: f64 = 4.0 * 3600.0;
/// A successful check older than this no longer shows "up to date".
const FRESH_S: f64 = 8.0 * 24.0 * 3600.0;
/// The intervals Preferences offers, in hours.
pub const INTERVALS: [u32; 3] = [6, 24, 168];
/// How long the new version has to start before the helper rolls back.
#[cfg(not(target_arch = "wasm32"))]
const HEALTH_TIMEOUT_S: u64 = 120;
/// Settings files the helper keeps a copy of and restores on rollback.
#[cfg(not(target_arch = "wasm32"))]
const SETTINGS_FILES: [&str; 2] = ["app.ron", "graphics.json"];

/// Why a request failed.
#[derive(Clone, Debug, PartialEq)]
pub enum FetchError {
    /// The server asked to wait this many seconds.
    RateLimited { retry_after_s: u64 },
    /// Offline, timed out, a bad answer, ...
    Failed(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::RateLimited { retry_after_s } => write!(f, "the update server asked to wait {} min", retry_after_s.div_ceil(60)),
            FetchError::Failed(e) => f.write_str(e),
        }
    }
}

/// The host's HTTP GET (HTTPS, short timeout): the body of a 200 answer, or why not.
pub type HttpGet = Arc<dyn Fn(&str) -> Result<Vec<u8>, FetchError> + Send + Sync>;

/// The host's download to a file ([`stage::HttpDownload`]).
#[cfg(not(target_arch = "wasm32"))]
pub type HttpDownload = stage::HttpDownload;
#[cfg(target_arch = "wasm32")]
pub type HttpDownload = Arc<dyn Fn(&str, &Path, &dyn Fn(u64, Option<u64>) -> bool) -> Result<(), FetchError> + Send + Sync>;

// ---- versions ---------------------------------------------------------------------------------

/// This build's version: the release workflow's `SOLIDCRAFT_VERSION` when it built this binary,
/// else the crate version.
pub fn current_version() -> &'static str {
    option_env!("SOLIDCRAFT_VERSION").filter(|v| !v.is_empty()).unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// The release workflow built this binary (`SOLIDCRAFT_VERSION` is set there, optimised).
pub fn release_build() -> bool {
    option_env!("SOLIDCRAFT_VERSION").is_some_and(|v| !v.is_empty()) && !cfg!(debug_assertions)
}

/// The version as the top-right corner shows it.
pub fn version_label() -> String {
    format!("v{}", current_version())
}

/// Now, in Unix seconds (works in the browser too).
pub fn unix_now() -> f64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

// ---- what is remembered -----------------------------------------------------------------------

/// Update bookkeeping, kept with the preferences (not a setting). Times are Unix seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memo {
    /// The last check that got a verified answer.
    pub last_success: f64,
    /// The last check, successful or not.
    pub last_attempt: f64,
    /// Failed checks in a row (the back-off).
    pub failures: u32,
    /// The last verified manifest and its signature, verified again at start: an update found
    /// earlier is still known offline.
    pub manifest: String,
    pub signature: String,
    pub channel: String,
    /// The newest `published` time seen on the channel: an older manifest (a replayed one) is
    /// refused.
    pub published_seen: u64,
    /// The version the status line last announced (once per release).
    pub notified: String,
}

impl Memo {
    /// When the next automatic check is due after the last one.
    pub fn next_check(&self, interval_s: f64) -> f64 {
        if self.failures == 0 {
            return self.last_attempt + interval_s;
        }
        let backoff = 300.0 * 3f64.powi(self.failures.saturating_sub(1).min(8) as i32);
        self.last_attempt + backoff.min(MAX_BACKOFF_S).min(interval_s)
    }
}

// ---- state ------------------------------------------------------------------------------------

/// What the top-right status shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// This build has no update endpoint.
    NotConfigured,
    /// No recent successful check, and none running.
    Unknown,
    Checking,
    /// The last check succeeded and found nothing newer.
    UpToDate,
    /// A newer release is known (perhaps from an earlier check, while offline now).
    Available,
    /// The last check failed: offline, the server didn't answer, or its answer didn't verify.
    Offline,
    /// An update is being prepared or applied.
    Updating,
}

/// The one-click update, step by step.
#[derive(Default)]
pub enum Flow {
    #[default]
    Idle,
    /// Downloading, verifying, unpacking, staging (cancellable).
    #[cfg(not(target_arch = "wasm32"))]
    Preparing(Receiver<Result<stage::Staged, stage::Fail>>, Arc<stage::Progress>),
    /// Staged: waiting for a running operation to finish before protecting the designs.
    #[cfg(not(target_arch = "wasm32"))]
    Waiting(stage::Staged, f64),
    /// Nuclear is closing; the helper takes over.
    Restarting,
    /// The last attempt stopped; nothing was changed.
    Failed { key: &'static str, detail: String },
}

#[derive(Default)]
pub struct Updater {
    /// The endpoint compiled into this build (looked up once; tests set it).
    pub endpoint: Option<Option<Endpoint>>,
    /// The verified manifest of the newest release seen on the channel.
    pub manifest: Option<Manifest>,
    /// Why the last check failed, if it did.
    pub last_error: Option<String>,
    /// The update panel is open.
    pub open: bool,
    pub flow: Flow,
    /// The host's settings folder (the helper keeps a copy of its files for a rollback).
    pub settings_dir: Option<PathBuf>,
    /// The updates folder (default: in the per-user data folder; tests set it).
    pub updates_dir: Option<PathBuf>,
    /// The program's arguments a restart passes on (a control port).
    pub restart_args: Vec<String>,
    /// What the last update did, to say once (from the helper's `state.json`).
    pub notice: Option<(bool, String)>,
    /// The check in flight, and whether Check for Updates started it.
    checking: Option<(Receiver<Result<(Manifest, String, String), String>>, bool)>,
    started: bool,
    /// Unix seconds this run started (the first check waits a moment).
    started_at: f64,
    last_manual: f64,
    /// The program for the host to start as Nuclear exits (the helper).
    launch: Option<(PathBuf, Vec<String>)>,
    /// `NUCLEAR_UPDATE_CHECK=0`: no checks at all (automation).
    off: bool,
    /// When the helper's outcome was last looked for: it writes it only after this (new) version
    /// reported a healthy start, so the first minutes after a start keep looking.
    outcome_polled: f64,
}

/// The endpoint this build updates from (None: updates aren't set up).
pub fn endpoint(app: &mut SolveApp) -> Option<Endpoint> {
    app.updater.endpoint.get_or_insert_with(|| if cfg!(target_arch = "wasm32") { None } else { Endpoint::built_in() }).clone()
}

/// The updates folder: `NUCLEAR_UPDATE_DIR`, else `updates` in the per-user data folder.
pub fn updates_dir(app: &SolveApp) -> Option<PathBuf> {
    app.updater.updates_dir.clone().or_else(default_updates_dir)
}

pub fn default_updates_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("NUCLEAR_UPDATE_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    solidcraft_engine::recovery::data_dir().map(|d| d.join("updates"))
}

fn channel(app: &SolveApp) -> String {
    let c = app.preferences.update_channel.as_str();
    if manifest::CHANNELS.contains(&c) { c.to_string() } else { manifest::DEFAULT_CHANNEL.to_string() }
}

/// What the newest known release means here.
pub fn offer(app: &SolveApp) -> Option<Offer> {
    let m = app.updater.manifest.as_ref()?;
    let (os, arch) = manifest::platform();
    Some(manifest::offer(m, current_version(), os, arch))
}

/// The newer release this computer can install, if one is known.
pub fn available(app: &SolveApp) -> Option<&Manifest> {
    matches!(offer(app), Some(Offer::Newer)).then_some(app.updater.manifest.as_ref()).flatten()
}

fn busy_flow(app: &SolveApp) -> bool {
    !matches!(app.updater.flow, Flow::Idle | Flow::Failed { .. })
}

/// The status the top-right corner shows.
pub fn status(app: &mut SolveApp) -> Status {
    if endpoint(app).is_none() {
        return Status::NotConfigured;
    }
    if busy_flow(app) {
        return Status::Updating;
    }
    if app.updater.checking.is_some() {
        return Status::Checking;
    }
    if matches!(offer(app), Some(Offer::Newer | Offer::Incompatible(_))) {
        return Status::Available;
    }
    let memo = &app.preferences.update;
    if memo.last_attempt > 0.0 && memo.last_attempt > memo.last_success {
        return Status::Offline;
    }
    if memo.last_success > 0.0 && unix_now() - memo.last_success < FRESH_S && memo.channel == channel(app) {
        return Status::UpToDate;
    }
    Status::Unknown
}

// ---- checking ---------------------------------------------------------------------------------

/// Per frame: start the automatic checks, collect a finished check, drive the update.
pub fn tick(app: &mut SolveApp, ctx: &egui::Context) {
    if !app.updater.started {
        app.updater.started = true;
        app.updater.started_at = unix_now();
        app.updater.off = std::env::var("NUCLEAR_UPDATE_CHECK").is_ok_and(|v| v == "0");
        load_cached(app);
        #[cfg(not(target_arch = "wasm32"))]
        read_outcome(app);
    }
    poll_check(app);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let now = unix_now();
        if app.updater.notice.is_none() && now - app.updater.started_at < 300.0 && now - app.updater.outcome_polled >= 1.0 {
            app.updater.outcome_polled = now;
            read_outcome(app);
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        drive(app, ctx);
    }
    if app.updater.launch.is_some() && !app.quit_requested && !matches!(app.updater.flow, Flow::Restarting) {
        app.updater.launch = None;
    }
    if app.updater.off || app.updater.checking.is_some() || !app.preferences.check_updates || busy_flow(app) {
        return;
    }
    let now = unix_now();
    let interval = f64::from(app.preferences.update_interval_hours.clamp(1, 24 * 30)) * 3600.0;
    let first = now - app.updater.started_at >= FIRST_CHECK_DELAY_S && app.preferences.update.last_attempt < app.updater.started_at;
    // A clock set back: due now.
    let due = first || now >= app.preferences.update.next_check(interval) || app.preferences.update.last_attempt > now + 60.0;
    if due && endpoint(app).is_some() && app.services.http_get.is_some() {
        start_check(app, ctx, false);
    } else if now - app.updater.started_at < FIRST_CHECK_DELAY_S + 1.0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

/// The manifest remembered from an earlier check, verified again with this build's key.
fn load_cached(app: &mut SolveApp) {
    let Some(endpoint) = endpoint(app) else { return };
    let memo = &app.preferences.update;
    if memo.manifest.is_empty() || memo.channel != channel(app) {
        return;
    }
    if let Ok(m) = manifest::verify(memo.manifest.as_bytes(), &memo.signature, &endpoint.key, &memo.channel) {
        app.updater.manifest = Some(m);
    }
}

/// Check for Updates: now, whatever the schedule (not more often than every few seconds).
pub fn check_now(app: &mut SolveApp, ctx: &egui::Context) {
    let now = unix_now();
    if app.updater.checking.is_some()
        || now - app.updater.last_manual < MANUAL_COOLDOWN_S
        || endpoint(app).is_none()
        || app.services.http_get.is_none()
    {
        return;
    }
    app.updater.last_manual = now;
    start_check(app, ctx, true);
}

fn start_check(app: &mut SolveApp, ctx: &egui::Context, manual: bool) {
    let (Some(endpoint), Some(get)) = (endpoint(app), app.services.http_get.clone()) else { return };
    let channel = channel(app);
    let (tx, rx) = std::sync::mpsc::channel();
    app.updater.checking = Some((rx, manual));
    let fetch = move || -> Result<(Manifest, String, String), String> {
        let body = get(&endpoint.manifest_url(&channel)).map_err(|e| e.to_string())?;
        let sig = get(&endpoint.signature_url(&channel)).map_err(|e| e.to_string())?;
        let sig = String::from_utf8(sig).map_err(|_| "the release signature isn't text".to_string())?;
        let m = manifest::verify(&body, &sig, &endpoint.key, &channel)?;
        Ok((m, String::from_utf8_lossy(&body).into_owned(), sig))
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("update-check".into()).spawn(move || {
            let _ = tx.send(fetch());
            ctx.request_repaint();
        });
        if spawned.is_err() {
            app.updater.checking = None;
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (ctx, tx, fetch);
        app.updater.checking = None;
    }
}

fn poll_check(app: &mut SolveApp) {
    let Some((rx, manual)) = &app.updater.checking else { return };
    let manual = *manual;
    let result = match rx.try_recv() {
        Ok(r) => r,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("the check stopped".into()),
    };
    app.updater.checking = None;
    let now = unix_now();
    let channel = channel(app);
    let memo = &mut app.preferences.update;
    memo.last_attempt = now;
    match result {
        // A release older than one already seen on this channel is a replayed answer: refused.
        Ok((m, _, _)) if memo.channel == channel && m.published < memo.published_seen => {
            memo.failures += 1;
            app.updater.last_error = Some("the update server sent older release information than before".into());
        }
        Ok((m, text, sig)) => {
            memo.last_success = now;
            memo.failures = 0;
            memo.published_seen = m.published;
            memo.manifest = text;
            memo.signature = sig;
            memo.channel = channel;
            app.updater.last_error = None;
            let (os, arch) = manifest::platform();
            let newer = manifest::offer(&m, current_version(), os, arch) == Offer::Newer;
            if newer && memo.notified != m.version {
                memo.notified = m.version.clone();
                let text = crate::i18n::format("updater.notify", &[("version", &m.version)]);
                app.updater.manifest = Some(m);
                app.set_status(text, false);
            } else {
                app.updater.manifest = Some(m);
            }
            if newer && manual {
                app.updater.open = true;
            }
        }
        Err(e) => {
            log::info!("update check: {e}");
            memo.failures += 1;
            app.updater.last_error = Some(e);
        }
    }
}

// ---- the one-click update ---------------------------------------------------------------------

/// Read what the last update did (the helper's `state.json`) and say it once; settle an update
/// journal an interrupted helper left.
#[cfg(not(target_arch = "wasm32"))]
fn read_outcome(app: &mut SolveApp) {
    let Some(updates) = updates_dir(app) else { return };
    let mut state = apply::State::load(&updates);
    let Some(last) = state.last.as_mut().filter(|l| !l.reported) else { return };
    last.reported = true;
    let text = match last.result.as_str() {
        "installed" => crate::i18n::format("updater.result.installed", &[("version", &last.to)]),
        "rolled_back" => {
            crate::i18n::format("updater.result.rolled_back", &[("version", &last.to), ("previous", &last.from), ("reason", &last.reason)])
        }
        _ => crate::i18n::format("updater.result.failed", &[("version", &last.to), ("reason", &last.reason)]),
    };
    let ok = last.result == "installed";
    state.save(&updates);
    app.updater.notice = Some((ok, text.clone()));
    app.set_status(text, !ok);
}

/// The host's start-up for updates (desktop): note the settings folder and the arguments a restart
/// passes on, register this instance, settle an interrupted update, and return the instance lock
/// to keep for the life of the process.
#[cfg(not(target_arch = "wasm32"))]
pub fn host_start(app: &mut SolveApp, settings: Option<PathBuf>, args: &[String]) -> Option<std::fs::File> {
    app.updater.settings_dir = settings;
    app.updater.restart_args = restart_args(args);
    let updates = updates_dir(app)?;
    let _ = std::fs::create_dir_all(&updates);
    if let Ok(exe) = std::env::current_exe() {
        let install = stage::detect(&exe, std::env::consts::OS, &|_| true);
        if let Some(line) = apply::recover(&install.root, &updates, current_version()) {
            log::warn!("update: {line}");
        }
    }
    apply::register_instance(&updates)
}

#[cfg(not(target_arch = "wasm32"))]
/// The arguments a restart keeps: the control port (automation), nothing else.
fn restart_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--control"
            && let Some(port) = it.next().filter(|p| p.parse::<u16>().is_ok())
        {
            out.extend([a.clone(), port.clone()]);
        }
    }
    out
}

/// The host, once its window is up: tell the update helper this start was healthy.
pub fn started_healthy() {
    #[cfg(not(target_arch = "wasm32"))]
    apply::report_healthy(current_version());
}

/// Whether an update left a session for this start to reopen.
pub fn session_pending() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        default_updates_dir().is_some_and(|d| session::pending(&d, current_version()))
    }
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
}

/// Reopen the designs an update closed (after the host started autosave). Returns how many.
pub fn restore_session(app: &mut SolveApp) -> usize {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(updates) = updates_dir(app) else { return 0 };
        let Some(kept) = session::take(&updates, current_version()) else { return 0 };
        let n = session::restore(app, &kept);
        if n > 0 {
            app.set_status(crate::i18n::format("updater.restored", &[("count", &n.to_string())]), false);
        }
        n
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = app;
        0
    }
}

/// Why Update and Restart can't run now, as a message id and its values (None: it can).
fn blocked(app: &mut SolveApp) -> Option<(String, Vec<(&'static str, String)>)> {
    if available(app).is_none() || app.services.http_download.is_none() {
        return Some(("updater.unavailable".into(), Vec::new()));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let updates = updates_dir(app)?;
        let others = apply::other_instances(&updates);
        if others > 0 {
            return Some(("updater.other_instances".into(), vec![("count", others.to_string())]));
        }
        match this_install().map(|i| i.kind) {
            Some(stage::InstallKind::Unsupported(why)) => Some(("updater.unsupported".into(), vec![("reason", why)])),
            None => Some(("updater.unsupported".into(), vec![("reason", "Nuclear couldn't tell where it is installed.".into())])),
            Some(_) => None,
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        Some(("updater.unavailable".into(), Vec::new()))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn this_install() -> Option<stage::Install> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    Some(stage::detect(&exe, std::env::consts::OS, &stage::can_write))
}

/// Update and Restart: download, verify and stage the release on a worker; the rest follows in
/// [`drive`].
pub fn start_update(app: &mut SolveApp, ctx: &egui::Context) {
    if busy_flow(app) || blocked(app).is_some() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (Some(endpoint), Some(m), Some(download), Some(updates), Some(install)) =
            (endpoint(app), available(app).cloned(), app.services.http_download.clone(), updates_dir(app), this_install())
        else {
            return;
        };
        let (os, arch) = manifest::platform();
        let Some(package) = m.package_for(os, arch).cloned() else { return };
        // Asked for by the user: an earlier failure of this version doesn't stop it.
        let mut state = apply::State::load(&updates);
        if state.attempts.remove(&m.version).is_some() {
            state.save(&updates);
        }
        let progress = Arc::new(stage::Progress::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = progress.clone();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new().name("update-prepare".into()).spawn(move || {
            let _ = tx.send(stage::prepare(&m, &package, &endpoint, &download, &install, &updates, &shared));
            ctx2.request_repaint();
        });
        app.updater.flow = match spawned {
            Ok(_) => Flow::Preparing(rx, progress),
            Err(e) => Flow::Failed { key: "updater.err.io", detail: e.to_string() },
        };
        app.updater.open = true;
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
    }
}

/// Cancel before the installation starts.
pub fn cancel(app: &mut SolveApp) {
    #[cfg(target_arch = "wasm32")]
    let _ = app;
    #[cfg(not(target_arch = "wasm32"))]
    match &app.updater.flow {
        Flow::Preparing(_, progress) => progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed),
        Flow::Waiting(staged, _) => {
            let staged = staged.clone();
            discard_staged(&staged);
            app.updater.flow = Flow::Failed { key: "updater.cancelled", detail: String::new() };
        }
        _ => {}
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn discard_staged(staged: &stage::Staged) {
    if staged.payload.components().any(|c| c.as_os_str() == stage::WORK_DIR) {
        let _ = std::fs::remove_dir_all(&staged.payload);
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Work that must finish before Nuclear may close for the update.
fn operation_running(app: &SolveApp) -> bool {
    app.file_load.busy() || app.saving.is_some() || app.applying.is_some() || app.preview.busy
}

/// Advance the update: collect the staged package, wait for running work, protect the designs,
/// hand over to the helper and close.
#[cfg(not(target_arch = "wasm32"))]
fn drive(app: &mut SolveApp, ctx: &egui::Context) {
    match std::mem::take(&mut app.updater.flow) {
        Flow::Preparing(rx, progress) => match rx.try_recv() {
            Ok(Ok(staged)) => app.updater.flow = Flow::Waiting(staged, unix_now()),
            Ok(Err(f)) => app.updater.flow = Flow::Failed { key: f.key, detail: f.detail },
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                app.updater.flow = Flow::Preparing(rx, progress);
            }
            Err(TryRecvError::Disconnected) => app.updater.flow = Flow::Failed { key: "updater.err.io", detail: "the download stopped".into() },
        },
        Flow::Waiting(staged, since) => {
            // A feature dialog that is open is cancelled (its edit isn't part of the design yet);
            // a sketch being edited is kept in the design as it is.
            if app.dialog.is_some() {
                crate::dialogs::cancel(app);
            }
            if operation_running(app) {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                app.updater.flow = Flow::Waiting(staged, since);
                return;
            }
            app.updater.flow = match hand_over(app, &staged) {
                Ok(()) => Flow::Restarting,
                Err(detail) => {
                    discard_staged(&staged);
                    Flow::Failed { key: "updater.err.protect", detail }
                }
            };
        }
        other => app.updater.flow = other,
    }
}

/// Protect the open designs, write the helper's plan, copy the helper and ask to close.
#[cfg(not(target_arch = "wasm32"))]
fn hand_over(app: &mut SolveApp, staged: &stage::Staged) -> Result<(), String> {
    let updates = updates_dir(app).ok_or("no updates folder")?;
    let install = this_install().ok_or("Nuclear couldn't tell where it is installed")?;
    if let stage::InstallKind::Unsupported(why) = &install.kind {
        return Err(why.clone());
    }
    let kept = session::protect(app, &updates, &staged.version)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let helper_dir = updates.join("helper");
    let _ = std::fs::remove_dir_all(&helper_dir);
    std::fs::create_dir_all(&helper_dir).map_err(|e| format!("{}: {e}", helper_dir.display()))?;
    let helper = helper_dir.join(if cfg!(windows) { "nuclear-update-helper.exe" } else { "nuclear-update-helper" });
    std::fs::copy(&exe, &helper).map_err(|e| format!("copying the update helper: {e}"))?;
    let elevated = install.kind == stage::InstallKind::Elevated;
    let plan = apply::Plan {
        from_version: current_version().to_string(),
        to_version: staged.version.clone(),
        root: install.root.clone(),
        program: install.program.clone(),
        payload: staged.payload.clone(),
        entries: staged.entries.clone(),
        updates: updates.clone(),
        settings: app.updater.settings_dir.clone(),
        settings_files: SETTINGS_FILES.iter().map(|s| s.to_string()).collect(),
        args: app.updater.restart_args.clone(),
        health_timeout_s: HEALTH_TIMEOUT_S,
        elevated,
    };
    let plan_path = updates.join("plan.json");
    let bytes = serde_json::to_vec_pretty(&plan).map_err(|e| e.to_string())?;
    apply::write_atomic(&plan_path, &bytes).map_err(|e| format!("{}: {e}", plan_path.display()))?;
    app.updater.launch = Some(if elevated {
        // Windows asks for permission for the helper alone; Nuclear itself never runs elevated.
        let q = |s: &Path| format!("'{}'", s.to_string_lossy().replace('\'', "''"));
        (
            PathBuf::from("powershell"),
            vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-WindowStyle".into(),
                "Hidden".into(),
                "-Command".into(),
                format!("Start-Process -FilePath {} -ArgumentList '{}',{} -Verb RunAs", q(&helper), apply::HELPER_ARG, q(&plan_path)),
            ],
        )
    } else {
        (helper, vec![apply::HELPER_ARG.to_string(), plan_path.to_string_lossy().into_owned()])
    });
    // The next start reopens these designs; the recovery checkpoints carry unsaved changes, so
    // nothing asks "save changes?" on the way out.
    app.preferences.open_designs = kept.tabs.iter().filter_map(|t| t.path.clone()).collect();
    app.docs.quitting = None;
    app.docs.closing = None;
    app.quit_requested = true;
    Ok(())
}

/// For the host, as Nuclear exits: the program to start (the update helper).
pub fn take_launch(app: &mut SolveApp) -> Option<(PathBuf, Vec<String>)> {
    app.updater.launch.take()
}

/// Help ▸ Check for Updates…: open the panel and check.
pub fn open_panel(app: &mut SolveApp, ctx: &egui::Context) {
    app.updater.open = true;
    check_now(app, ctx);
}

// ---- the top-right status ---------------------------------------------------------------------

/// The status line under the version, as the tooltip and the panel say it.
fn status_text(app: &mut SolveApp, s: Status) -> String {
    let key = match s {
        Status::NotConfigured => "updater.status.not_configured",
        Status::Unknown => "updater.status.not_checked",
        Status::Checking => "updater.status.checking",
        Status::UpToDate => "updater.status.up_to_date",
        Status::Available if app.preferences.update.last_attempt > app.preferences.update.last_success => "updater.status.available_offline",
        Status::Available => "updater.status.available",
        Status::Offline => "updater.status.offline",
        Status::Updating => "updater.status.updating",
    };
    crate::i18n::tr(key).to_string()
}

/// When the last successful check was, for the tooltip and the panel.
fn last_checked(app: &SolveApp) -> String {
    let at = app.preferences.update.last_success;
    if at <= 0.0 {
        return crate::i18n::tr("updater.never_checked").to_string();
    }
    crate::i18n::format("updater.last_checked", &[("when", &crate::recovery_ui::ago(at as u64))])
}

/// The version and update status in the top-right corner (`rect` from the toolbar's layout).
/// `version` is the laid-out version text, None on a narrow bar (the status icon alone). Clicking
/// it, or Enter/Space when it has the keyboard focus, opens the update panel.
pub fn status_chip(app: &mut SolveApp, ui: &mut egui::Ui, rect: Rect, version: Option<Arc<egui::Galley>>) {
    let t = Tokens::get();
    let s = status(app);
    let text = status_text(app, s);
    let name = format!("Nuclear {} — {text}", current_version());
    let response = ui.interact(rect, ui.id().with("sc_update_status"), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &name));
    crate::scenario::publish_target("titlebar:update_status", rect);
    let hot = response.hovered() || response.has_focus();
    ui.painter().rect_filled(rect, t.radius_sm, if hot { t.app_bar_hover_button } else { t.app_bar });
    ui.painter().rect_stroke(rect, t.radius_sm, Stroke::new(1.0, t.app_bar_separator), egui::StrokeKind::Inside);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            Tokens::outset_radius(t.radius_sm.into(), 2.0),
            Stroke::new(1.0, t.app_bar_text),
            egui::StrokeKind::Outside,
        );
    }
    let icon_x = if version.is_some() { rect.left() + 16.0 } else { rect.center().x };
    paint_status(ui, Rect::from_center_size(pos2(icon_x, rect.center().y), vec2(16.0, 16.0)), s, &t);
    if let Some(galley) = version {
        let at = pos2(rect.left() + CHIP_TEXT_X, rect.center().y - galley.size().y / 2.0);
        crate::scenario::publish_handle("titlebar:version", pos2(at.x + galley.size().x / 2.0, rect.center().y));
        ui.painter().galley(at, galley, t.app_bar_text);
    }
    let detail = match s {
        Status::NotConfigured | Status::Updating | Status::Checking => text.clone(),
        _ => format!("{text}\n{}", last_checked(app)),
    };
    let tip = format!("Nuclear {}\n{detail}", current_version());
    if matches!(s, Status::Checking | Status::Updating) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
    if response.on_hover_text(tip).clicked() {
        app.updater.open = !app.updater.open;
    }
}

/// The status icon: a checkmark (up to date), an amber alert (update available), a spinner
/// (checking, updating), or a neutral circle with a dash (unknown, not set up) or a slash
/// (couldn't check). Each also has its words, in the tooltip and the panel.
fn paint_status(ui: &egui::Ui, r: Rect, s: Status, t: &Tokens) {
    let p = ui.painter();
    let c = r.center();
    let radius = r.width() / 2.0 - 1.0;
    let neutral = t.app_bar_text.gamma_multiply(0.75);
    match s {
        Status::UpToDate => {
            p.circle_stroke(c, radius, Stroke::new(1.5, t.agent_ok));
            p.line(vec![pos2(c.x - 3.5, c.y + 0.2), pos2(c.x - 1.0, c.y + 2.8), pos2(c.x + 3.8, c.y - 2.6)], Stroke::new(1.8, t.agent_ok));
        }
        Status::Available => {
            let top = pos2(c.x, r.top() + 0.5);
            let tri = vec![top, pos2(r.right() - 0.5, r.bottom() - 1.0), pos2(r.left() + 0.5, r.bottom() - 1.0)];
            p.add(egui::Shape::convex_polygon(tri, t.warning, Stroke::NONE));
            p.line_segment([pos2(c.x, c.y - 2.5), pos2(c.x, c.y + 2.0)], Stroke::new(1.8, t.app_bar));
            p.circle_filled(pos2(c.x, c.y + 4.6), 1.1, t.app_bar);
        }
        Status::Checking | Status::Updating => {
            let time = ui.input(|i| i.time) as f32;
            let start = time * 5.0;
            let points: Vec<egui::Pos2> = (0..=20)
                .map(|k| start + k as f32 / 20.0 * std::f32::consts::PI * 1.4)
                .map(|a| pos2(c.x + radius * a.cos(), c.y + radius * a.sin()))
                .collect();
            p.circle_stroke(c, radius, Stroke::new(1.5, neutral.gamma_multiply(0.35)));
            p.line(points, Stroke::new(1.8, t.app_bar_text));
        }
        Status::Offline => {
            p.circle_stroke(c, radius, Stroke::new(1.5, neutral));
            p.line_segment([pos2(c.x - 3.5, c.y + 3.5), pos2(c.x + 3.5, c.y - 3.5)], Stroke::new(1.6, neutral));
        }
        Status::Unknown | Status::NotConfigured => {
            p.circle_stroke(c, radius, Stroke::new(1.5, neutral));
            p.line_segment([pos2(c.x - 3.0, c.y), pos2(c.x + 3.0, c.y)], Stroke::new(1.6, neutral));
        }
    }
}

// ---- the panel --------------------------------------------------------------------------------

/// A row of the panel: a label and its value.
fn row(ui: &mut egui::Ui, key: &str, label: &str, value: &str) {
    ui_kit::label_actions(ui, label, |ui| {
        ui_kit::text(ui, value, ui_kit::Text::Value(key, false));
    });
}

/// The update panel.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    if !app.updater.open {
        return;
    }
    let s = status(app);
    let text = status_text(app, s);
    let installed = current_version().to_string();
    let newest = app.updater.manifest.clone();
    let can_update = available(app).is_some();
    let why_not = if can_update { blocked(app) } else { None };
    let language = app.preferences.language.clone();
    let offline = app.preferences.update.last_attempt > app.preferences.update.last_success;
    let busy = busy_flow(app);
    let restarting = matches!(app.updater.flow, Flow::Restarting);
    let primary = if can_update && !busy && why_not.is_none() && !offline { crate::i18n::tr("updater.update_restart") } else { "" };
    let secondary = if busy && !restarting { crate::i18n::tr("ui.cancel") } else { crate::i18n::tr("ui.close") };
    let check = if busy || endpoint(app).is_none() { None } else { Some(crate::i18n::tr("updater.check_now")) };
    let checked = last_checked(app);
    let id = egui::Id::new("sc_update_panel");
    let (closed, answer) =
        ui_kit::Window::new(id, "update", crate::i18n::tr("updater.title")).cards(1.6).actions(primary, secondary, check).show(ctx, true, |ui| {
            let t = Tokens::get();
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_status_on_panel(ui, r, s, &t);
                ui_kit::text(ui, &text, ui_kit::Text::Report("status", matches!(s, Status::Offline)));
            });
            if !matches!(s, Status::NotConfigured) {
                ui_kit::text(ui, &checked, ui_kit::Text::Note("last_checked"));
            }
            row(ui, "installed", crate::i18n::tr("updater.installed_version"), &installed);
            if let Some(m) = newest.as_ref().filter(|_| matches!(s, Status::Available | Status::Updating)) {
                row(ui, "available", crate::i18n::tr("updater.available_version"), &m.version);
                let (os, arch) = manifest::platform();
                if let Some(p) = m.package_for(os, arch) {
                    row(ui, "size", crate::i18n::tr("updater.download_size"), &format!("{:.1} MB", p.size as f64 / 1_048_576.0));
                }
                let notes = m.notes_for(&language);
                if !notes.trim().is_empty() {
                    ui_kit::text(ui, crate::i18n::tr("updater.whats_new"), ui_kit::Text::Heading("whats_new"));
                    ui_kit::list_frame(ui, "release_notes", |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                            markdown(ui, notes, &t);
                        });
                    });
                }
                match manifest::offer(m, &installed, os, arch) {
                    Offer::Incompatible(manifest::Incompatible::NoPackage) => {
                        ui_kit::text(ui, crate::i18n::tr("updater.incompatible.no_package"), ui_kit::Text::Report("incompatible", true));
                    }
                    Offer::Incompatible(manifest::Incompatible::TooOld(v)) => {
                        ui_kit::text(
                            ui,
                            &crate::i18n::format("updater.incompatible.too_old", &[("version", &v)]),
                            ui_kit::Text::Report("incompatible", true),
                        );
                    }
                    _ => {}
                }
                if offline && !busy {
                    ui_kit::text(ui, crate::i18n::tr("updater.offline_download"), ui_kit::Text::Report("offline", true));
                }
            }
            if let Some((key, values)) = why_not.as_ref().filter(|_| !busy) {
                let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
                ui_kit::text(ui, &crate::i18n::format(key, &values), ui_kit::Text::Report("blocked", true));
            }
            flow_rows(app, ui);
            if can_update && !busy && why_not.is_none() && !offline {
                ui_kit::text(ui, crate::i18n::tr("updater.restart_note"), ui_kit::Text::Note("restart_note"));
            }
            if let Some((ok, notice)) = &app.updater.notice {
                ui_kit::text(ui, notice, ui_kit::Text::Report("notice", !ok));
            }
        });
    if let Some(area) = ctx.memory(|m| m.area_rect(id)) {
        crate::scenario::publish_rect("update:panel", area);
    }
    match answer {
        ui_kit::Action::Ok => start_update(app, ctx),
        ui_kit::Action::Apply => check_now(app, ctx),
        ui_kit::Action::Cancel if busy && !restarting => cancel(app),
        ui_kit::Action::Cancel => app.updater.open = false,
        ui_kit::Action::None if closed && !busy => app.updater.open = false,
        _ => {}
    }
}

fn paint_status_on_panel(ui: &egui::Ui, r: Rect, s: Status, t: &Tokens) {
    // The panel is a card, not the application bar: the same glyphs in its own colours.
    let mut tokens = *t;
    tokens.app_bar_text = ui.visuals().text_color();
    tokens.app_bar = ui.visuals().panel_fill;
    paint_status(ui, r, s, &tokens);
}

/// The progress of an update under way, or how the last attempt ended.
fn flow_rows(app: &mut SolveApp, ui: &mut egui::Ui) {
    match &app.updater.flow {
        Flow::Idle => {}
        #[cfg(not(target_arch = "wasm32"))]
        Flow::Preparing(_, progress) => {
            let done = progress.done.load(std::sync::atomic::Ordering::Relaxed);
            let total = progress.total.load(std::sync::atomic::Ordering::Relaxed).max(1);
            let mb = |b: u64| format!("{:.1}", b as f64 / 1_048_576.0);
            let line = match progress.phase() {
                stage::Phase::Downloading => crate::i18n::format("updater.phase.downloading", &[("done", &mb(done)), ("total", &mb(total))]),
                stage::Phase::Verifying => crate::i18n::tr("updater.phase.verifying").to_string(),
                stage::Phase::Unpacking => crate::i18n::tr("updater.phase.unpacking").to_string(),
                stage::Phase::Staging => crate::i18n::tr("updater.phase.staging").to_string(),
            };
            ui_kit::text(ui, &line, ui_kit::Text::Report("phase", false));
            let fraction = if progress.phase() == stage::Phase::Downloading { done as f32 / total as f32 } else { 1.0 };
            ui_kit::progress(ui, "download", fraction);
            ui_kit::text(ui, crate::i18n::tr("updater.cancel_note"), ui_kit::Text::Note("cancel_note"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        Flow::Waiting(..) => {
            ui_kit::text(ui, crate::i18n::tr("updater.phase.waiting"), ui_kit::Text::Report("phase", false));
            ui_kit::text(ui, crate::i18n::tr("updater.cancel_note"), ui_kit::Text::Note("cancel_note"));
        }
        Flow::Restarting => {
            ui_kit::text(ui, crate::i18n::tr("updater.phase.restarting"), ui_kit::Text::Report("phase", false));
        }
        Flow::Failed { key, detail } => {
            let line = if *key == "updater.cancelled" {
                crate::i18n::tr(key).to_string()
            } else {
                let what = crate::i18n::tr(key).to_string();
                if detail.is_empty() { what } else { format!("{what} ({detail})") }
            };
            ui_kit::text(ui, &line, ui_kit::Text::Report("failed", *key != "updater.cancelled"));
        }
    }
}

/// Preferences ▸ General ▸ Updates.
pub fn prefs_rows(app: &mut SolveApp, ui: &mut egui::Ui) {
    let configured = endpoint(app).is_some();
    if configured {
        ui_kit::checkbox(ui, crate::i18n::tr("update.check_automatically"), &mut app.preferences.check_updates);
        let labels: Vec<String> = INTERVALS.iter().map(|h| crate::i18n::tr(&format!("updater.interval.{h}")).to_string()).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let mut selected = INTERVALS.iter().position(|h| *h == app.preferences.update_interval_hours).unwrap_or(1);
        ui_kit::label_actions(ui, crate::i18n::tr("updater.prefs.interval"), |ui| {
            if ui_kit::segmented(ui, &mut selected, &labels, ui_kit::Segments { intrinsic: true, small: true, ..Default::default() })
                && let Some(h) = INTERVALS.get(selected)
            {
                app.preferences.update_interval_hours = *h;
            }
        });
        let channels = [crate::i18n::tr("updater.channel.stable"), crate::i18n::tr("updater.channel.beta")];
        let mut selected = manifest::CHANNELS.iter().position(|c| *c == app.preferences.update_channel).unwrap_or(0);
        ui_kit::label_actions(ui, crate::i18n::tr("updater.prefs.channel"), |ui| {
            if ui_kit::segmented(ui, &mut selected, &channels, ui_kit::Segments { intrinsic: true, small: true, ..Default::default() })
                && let Some(c) = manifest::CHANNELS.get(selected)
                && app.preferences.update_channel != *c
            {
                app.preferences.update_channel = c.to_string();
                app.updater.manifest = None;
            }
        });
        let r = ui_kit::button(ui, crate::i18n::tr("updater.check_now"), ui_kit::Button::Enabled(app.updater.checking.is_none()));
        crate::scenario::publish_rect("prefs:check_now", r.rect);
        if r.clicked() {
            let ctx = ui.ctx().clone();
            app.updater.open = true;
            check_now(app, &ctx);
        }
    }
    let note = if configured {
        crate::i18n::format("updater.prefs.note", &[("version", current_version())])
    } else {
        crate::i18n::format("updater.prefs.not_configured", &[("version", current_version())])
    };
    ui_kit::text(ui, &note, ui_kit::Text::Hint("updates"));
}

// ---- control channel --------------------------------------------------------------------------

/// `ui.update {action?: check|open|close|install|cancel}`: the update status (and an action).
pub fn control(app: &mut SolveApp, ctx: &egui::Context, p: &Value) -> Value {
    match p.get("action").and_then(Value::as_str) {
        Some("check") => {
            app.updater.last_manual = 0.0;
            check_now(app, ctx);
        }
        Some("open") => app.updater.open = true,
        Some("close") => app.updater.open = false,
        Some("install") => start_update(app, ctx),
        Some("cancel") => cancel(app),
        _ => {}
    }
    let s = status(app);
    let flow = match &app.updater.flow {
        Flow::Idle => json!({"step": "idle"}),
        #[cfg(not(target_arch = "wasm32"))]
        Flow::Preparing(_, p) => json!({
            "step": format!("{:?}", p.phase()).to_lowercase(),
            "done": p.done.load(std::sync::atomic::Ordering::Relaxed),
            "total": p.total.load(std::sync::atomic::Ordering::Relaxed),
        }),
        #[cfg(not(target_arch = "wasm32"))]
        Flow::Waiting(..) => json!({"step": "waiting"}),
        Flow::Restarting => json!({"step": "restarting"}),
        Flow::Failed { key, detail } => json!({"step": "failed", "error": key, "detail": detail}),
    };
    json!({
        "status": format!("{s:?}"),
        "text": status_text(app, s),
        "installed": current_version(),
        "available": available(app).map(|m| m.version.clone()),
        "newest": app.updater.manifest.as_ref().map(|m| m.version.clone()),
        "last_success": app.preferences.update.last_success,
        "last_attempt": app.preferences.update.last_attempt,
        "last_error": app.updater.last_error,
        "configured": endpoint(app).is_some(),
        "open": app.updater.open,
        "flow": flow,
        "notice": app.updater.notice.as_ref().map(|(ok, text)| json!({"ok": ok, "text": text})),
    })
}

// ---- release notes ----------------------------------------------------------------------------

/// A span of inline Markdown.
#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Text(String),
    Strong(String),
    Code(String),
}

/// A block of the release notes.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(Vec<Span>),
    Paragraph(Vec<Span>),
    /// A list item, at a nesting depth.
    Item(usize, Vec<Span>),
}

/// The Markdown release notes use: headings, paragraphs, `-`/`*` lists, `**strong**` and
/// `` `code` ``. Links show as their text and open nothing: notes never send the user elsewhere.
pub fn parse_markdown(src: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para = String::new();
    let mut item: Option<(usize, String)> = None;
    let flush = |blocks: &mut Vec<Block>, para: &mut String, item: &mut Option<(usize, String)>| {
        if !para.trim().is_empty() {
            blocks.push(Block::Paragraph(inline(para.trim())));
        }
        para.clear();
        if let Some((depth, text)) = item.take() {
            blocks.push(Block::Item(depth, inline(text.trim())));
        }
    };
    for line in src.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() {
            flush(&mut blocks, &mut para, &mut item);
        } else if let Some(h) = trimmed.strip_prefix('#') {
            flush(&mut blocks, &mut para, &mut item);
            blocks.push(Block::Heading(inline(h.trim_start_matches('#').trim())));
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")).or_else(|| trimmed.strip_prefix("+ ")) {
            flush(&mut blocks, &mut para, &mut item);
            item = Some((indent / 2, rest.to_string()));
        } else if let Some((_, text)) = &mut item {
            text.push(' ');
            text.push_str(trimmed);
        } else {
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(trimmed);
        }
    }
    flush(&mut blocks, &mut para, &mut item);
    blocks
}

/// Inline spans of one block's text; `[text](url)` keeps only its text.
pub fn inline(text: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    let push_plain = |out: &mut Vec<Span>, plain: &mut String| {
        if !plain.is_empty() {
            out.push(Span::Text(std::mem::take(plain)));
        }
    };
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            push_plain(&mut out, &mut plain);
            out.push(Span::Strong(after.get(..end).unwrap_or_default().to_string()));
            rest = after.get(end + 2..).unwrap_or_default();
        } else if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
        {
            push_plain(&mut out, &mut plain);
            out.push(Span::Code(after.get(..end).unwrap_or_default().to_string()));
            rest = after.get(end + 1..).unwrap_or_default();
        } else if let Some(after) = rest.strip_prefix('[')
            && let Some(close) = after.find("](")
            && let Some(end) = after.get(close + 2..).and_then(|s| s.find(')'))
        {
            plain.push_str(after.get(..close).unwrap_or_default());
            rest = after.get(close + 2 + end + 1..).unwrap_or_default();
        } else {
            plain.push(c);
            rest = rest.get(c.len_utf8()..).unwrap_or_default();
        }
    }
    push_plain(&mut out, &mut plain);
    out
}

fn markdown(ui: &mut egui::Ui, src: &str, t: &Tokens) {
    use egui::text::LayoutJob;
    let body = ui.visuals().text_color();
    let job = |spans: &[Span], size: f32, strong: bool, wrap: f32| {
        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap;
        for span in spans {
            let (text, font, color) = match span {
                Span::Text(s) => (s.as_str(), FontId::proportional(size), if strong { t.text } else { body }),
                Span::Strong(s) => (s.as_str(), FontId::proportional(size), t.text),
                Span::Code(s) => (s.as_str(), FontId::monospace(size - (t.font_body - t.font_small)), body),
            };
            job.append(text, 0.0, egui::TextFormat { font_id: font, color, ..Default::default() });
        }
        job
    };
    let width = (ui.available_width() - 2.0 * t.space_8).max(60.0);
    for block in parse_markdown(src) {
        match block {
            Block::Heading(spans) => {
                ui.add_space(4.0);
                ui.add(egui::Label::new(job(&spans, t.font_heading, true, width)).wrap());
            }
            Block::Paragraph(spans) => {
                ui.add(egui::Label::new(job(&spans, t.font_label, false, width)).wrap());
                ui.add_space(3.0);
            }
            Block::Item(depth, spans) => {
                let indent = 6.0 + 12.0 * depth.min(4) as f32;
                ui.horizontal_top(|ui| {
                    ui.add_space(indent);
                    ui.painter().text(
                        ui.cursor().min + vec2(0.0, t.font_label * 0.65),
                        Align2::LEFT_CENTER,
                        "•",
                        FontId::proportional(t.font_label),
                        body,
                    );
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(job(&spans, t.font_label, false, width - indent - 14.0)).wrap());
                });
            }
        }
    }
}

#[cfg(test)]
mod tests;
