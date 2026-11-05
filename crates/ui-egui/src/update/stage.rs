//! Before anything is replaced: find out how this copy of Nuclear is installed, download the
//! package the signed manifest names, verify it, unpack it and stage it next to the installation
//! (docs/nuclear/updates.md). All of this runs on a worker thread while the user keeps working,
//! and can be cancelled: nothing in the installation changes until the helper runs
//! ([`super::apply`]).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use super::manifest::{Endpoint, MAX_PACKAGE, Manifest, Package};

/// The folder beside the installation that holds what an update stages and what it keeps of the
/// previous version until the new one has started (`incoming-<version>`, `previous`,
/// `journal.json`). It is never part of a package.
pub const WORK_DIR: &str = ".nuclear-update";
/// No single file in a package is larger than this.
const MAX_UNPACKED_FILE: u64 = 1 << 30;
/// Nor all of them together.
const MAX_UNPACKED: u64 = 4 << 30;
/// Nor are there more files than this.
const MAX_FILES: usize = 20_000;

/// The host's download of `url` to a file: it continues a partial file that is already there
/// (HTTP range request) and calls `progress(done, total)` as it goes, stopping when that returns
/// false.
pub type HttpDownload = std::sync::Arc<dyn Fn(&str, &Path, &dyn Fn(u64, Option<u64>) -> bool) -> Result<(), super::FetchError> + Send + Sync>;

/// How this copy is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    /// The folder the update replaces files in: the program's folder (Windows, Linux), or the
    /// folder holding `Nuclear.app` (macOS).
    pub root: PathBuf,
    /// The program, relative to `root` (`nuclear.exe`, `Nuclear.app/Contents/MacOS/nuclear`).
    pub program: String,
    pub kind: InstallKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// The folder belongs to the user (a portable folder, a per-user install, an app the user
    /// copied): updated in place without asking for permission.
    User,
    /// Under Program Files or another folder only an administrator may change: Windows asks for
    /// permission when the update is applied.
    Elevated,
    /// Not updatable from inside Nuclear; the reason is for the user.
    Unsupported(String),
}

/// How the copy whose program is `exe` is installed. `writable(dir)` says whether this user can
/// create files in `dir`.
pub fn detect(exe: &Path, os: &str, writable: &dyn Fn(&Path) -> bool) -> Install {
    let (root, program) = match app_bundle(exe) {
        Some(bundle) if os == "macos" => {
            let root = bundle.parent().map(Path::to_path_buf).unwrap_or_default();
            let program = exe.strip_prefix(&root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            (root, program)
        }
        _ => (exe.parent().map(Path::to_path_buf).unwrap_or_default(), exe.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
    };
    let unsupported = |why: &str| Install { root: root.clone(), program: program.clone(), kind: InstallKind::Unsupported(why.into()) };
    if root.as_os_str().is_empty() || program.is_empty() {
        return unsupported("Nuclear couldn't tell where it is installed.");
    }
    if os == "linux"
        && (exe.starts_with("/usr") || exe.starts_with("/opt") || std::env::var_os("FLATPAK_ID").is_some() || std::env::var_os("SNAP").is_some())
    {
        return unsupported("This copy is managed by the system's package manager; update it there.");
    }
    let kind = if writable(&root) {
        InstallKind::User
    } else if os == "windows" {
        InstallKind::Elevated
    } else {
        return unsupported("Nuclear's folder can't be changed by this user. Move Nuclear to a folder you own to update it here.");
    };
    Install { root, program, kind }
}

/// The `.app` bundle an executable at `…/X.app/Contents/MacOS/x` belongs to.
fn app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

/// Whether this user can create files in `dir` (tried, then cleaned up).
pub fn can_write(dir: &Path) -> bool {
    let work = dir.join(WORK_DIR);
    if std::fs::create_dir_all(&work).is_err() {
        return false;
    }
    let probe = work.join(format!("probe-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// The steps of preparing an update, shown as they happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Downloading = 0,
    Verifying = 1,
    Unpacking = 2,
    Staging = 3,
}

impl Phase {
    fn from_u8(v: u8) -> Phase {
        match v {
            1 => Phase::Verifying,
            2 => Phase::Unpacking,
            3 => Phase::Staging,
            _ => Phase::Downloading,
        }
    }
}

/// Progress of the preparation, shared with the window.
#[derive(Default)]
pub struct Progress {
    phase: AtomicU8,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn phase(&self) -> Phase {
        Phase::from_u8(self.phase.load(Ordering::Relaxed))
    }
    fn set(&self, phase: Phase) {
        self.phase.store(phase as u8, Ordering::Relaxed);
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// A verified, unpacked update waiting for the helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    /// The unpacked package: in the installation's work folder when this user can write there,
    /// else in the updates folder (the elevated helper copies it).
    pub payload: PathBuf,
    /// The package's top-level files and folders: exactly what the helper replaces.
    pub entries: Vec<String>,
}

/// Why preparing failed: a message id for the user (`updater.err.*`) and a technical detail.
/// Nothing in the installation changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fail {
    pub key: &'static str,
    pub detail: String,
}

impl Fail {
    pub fn new(key: &'static str, detail: impl Into<String>) -> Fail {
        Fail { key, detail: detail.into() }
    }
    pub fn cancelled() -> Fail {
        Fail::new("updater.cancelled", "")
    }
    pub fn is_cancelled(&self) -> bool {
        self.key == "updater.cancelled"
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.key, self.detail)
    }
}

/// A file-system error, sorted by what the user can do about it.
pub fn describe(e: &std::io::Error, what: &Path) -> Fail {
    let detail = format!("{}: {e}", what.display());
    match e.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => Fail::new("updater.err.disk_full", detail),
        std::io::ErrorKind::PermissionDenied => Fail::new("updater.err.permission", detail),
        _ => Fail::new("updater.err.io", detail),
    }
}

/// The SHA-256 of a file, in lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String, Fail> {
    let mut f = std::fs::File::open(path).map_err(|e| describe(&e, path))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| describe(&e, path))?;
        if n == 0 {
            break;
        }
        h.update(buf.get(..n).unwrap_or_default());
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Download (or finish downloading) the package, check its size and SHA-256 against the signed
/// manifest, unpack it and stage it for the helper. `updates` is the updates folder.
pub fn prepare(
    manifest: &Manifest,
    package: &Package,
    endpoint: &Endpoint,
    download: &HttpDownload,
    install: &Install,
    updates: &Path,
    progress: &Progress,
) -> Result<Staged, Fail> {
    if package.size > MAX_PACKAGE {
        return Err(Fail::new("updater.err.bad_package", "the package is too large"));
    }
    let version = &manifest.version;
    let name = package.file.rsplit('/').next().unwrap_or("package.zip");
    let downloads = updates.join("downloads").join(version);
    std::fs::create_dir_all(&downloads).map_err(|e| describe(&e, &downloads))?;
    let file = downloads.join(name);
    let part = downloads.join(format!("{name}.part"));
    progress.total.store(package.size, Ordering::Relaxed);
    // A package downloaded and verified earlier (a cancelled restart) is used again; anything
    // else is downloaded, continuing where an interrupted download stopped.
    let cached = file.is_file() && sha256_file(&file).is_ok_and(|h| h == package.sha256);
    if !cached {
        let _ = std::fs::remove_file(&file);
        progress.set(Phase::Downloading);
        let limit = package.size;
        let report = |done: u64, _total: Option<u64>| {
            progress.done.store(done, Ordering::Relaxed);
            !progress.cancelled() && done <= limit
        };
        let result = download(&endpoint.package_url(package), &part, &report);
        if progress.cancelled() {
            return Err(Fail::cancelled());
        }
        if let Err(e) = result {
            let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if size > limit {
                let _ = std::fs::remove_file(&part);
                return Err(Fail::new("updater.err.too_much_data", format!("{size} bytes, {limit} listed")));
            }
            return Err(Fail::new("updater.err.interrupted", e.to_string()));
        }
        progress.set(Phase::Verifying);
        let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let hash = sha256_file(&part)?;
        if size != package.size || hash != package.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(Fail::new("updater.err.verify_failed", format!("{size} bytes, sha256 {hash}")));
        }
        std::fs::rename(&part, &file).map_err(|e| describe(&e, &file))?;
    }
    if progress.cancelled() {
        return Err(Fail::cancelled());
    }
    progress.set(Phase::Unpacking);
    let unpacked = updates.join("staged").join(version);
    let _ = std::fs::remove_dir_all(&unpacked);
    let entries = extract(&file, &unpacked, progress)?;
    // The program must come back where the user starts it from.
    if !unpacked.join(&install.program).is_file() {
        let _ = std::fs::remove_dir_all(&unpacked);
        return Err(Fail::new("updater.err.bad_package", format!("it has no {}", install.program)));
    }
    if progress.cancelled() {
        let _ = std::fs::remove_dir_all(&unpacked);
        return Err(Fail::cancelled());
    }
    progress.set(Phase::Staging);
    // Beside the installation (one file system: the helper's swap is a rename), when this user
    // may write there; else the elevated helper copies it.
    let payload = if install.kind == InstallKind::User {
        let incoming = install.root.join(WORK_DIR).join(format!("incoming-{version}"));
        let _ = std::fs::remove_dir_all(&incoming);
        if let Err(e) = copy_tree(&unpacked, &incoming) {
            let _ = std::fs::remove_dir_all(&incoming);
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&unpacked);
        incoming
    } else {
        unpacked
    };
    Ok(Staged { version: version.clone(), payload, entries })
}

/// Unpack `zip` into `dest`: paths stay inside `dest`, sizes are bounded, and executables keep
/// their permission. Returns the top-level names.
pub fn extract(zip: &Path, dest: &Path, progress: &Progress) -> Result<Vec<String>, Fail> {
    let bad = |detail: &str| Fail::new("updater.err.bad_package", detail);
    let file = std::fs::File::open(zip).map_err(|e| describe(&e, zip))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| bad(&e.to_string()))?;
    if archive.len() > MAX_FILES {
        return Err(bad("too many files"));
    }
    std::fs::create_dir_all(dest).map_err(|e| describe(&e, dest))?;
    let mut entries: Vec<String> = Vec::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        if progress.cancelled() {
            return Err(Fail::cancelled());
        }
        let mut entry = archive.by_index(i).map_err(|e| bad(&e.to_string()))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(bad(&format!("unsafe path {}", entry.name().unwrap_or_default().chars().take(80).collect::<String>())));
        };
        if entry.is_symlink() {
            return Err(bad("it contains a link"));
        }
        let top = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
        if top.is_empty() || top == WORK_DIR {
            return Err(bad("unsafe path"));
        }
        if !entries.contains(&top) {
            entries.push(top);
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| describe(&e, &out))?;
            continue;
        }
        if entry.size() > MAX_UNPACKED_FILE {
            return Err(bad("a file is too large"));
        }
        total += entry.size();
        if total > MAX_UNPACKED {
            return Err(bad("it unpacks to too much data"));
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| describe(&e, parent))?;
        }
        let mut f = std::fs::File::create(&out).map_err(|e| describe(&e, &out))?;
        let copied = std::io::copy(&mut (&mut entry).take(MAX_UNPACKED_FILE + 1), &mut f).map_err(|e| describe(&e, &out))?;
        if copied > MAX_UNPACKED_FILE {
            return Err(bad("a file is too large"));
        }
        f.flush().map_err(|e| describe(&e, &out))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o755));
        }
    }
    entries.sort();
    Ok(entries)
}

/// Copy a folder tree (files and folders; permissions come with each file).
pub fn copy_tree(from: &Path, to: &Path) -> Result<(), Fail> {
    std::fs::create_dir_all(to).map_err(|e| describe(&e, to))?;
    for e in std::fs::read_dir(from).map_err(|e| describe(&e, from))? {
        let e = e.map_err(|e| describe(&e, from))?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let t = e.file_type().map_err(|e| describe(&e, &src))?;
        if t.is_dir() {
            copy_tree(&src, &dst)?;
        } else if t.is_file() {
            std::fs::copy(&src, &dst).map_err(|e| describe(&e, &dst))?;
        }
    }
    Ok(())
}
