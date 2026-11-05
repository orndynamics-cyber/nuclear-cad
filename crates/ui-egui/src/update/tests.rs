//! Updates (docs/nuclear/updates.md): signed release information, the top-right status, staging a
//! package, and the helper that swaps it in and rolls it back.

use super::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

// ---- fixtures ---------------------------------------------------------------------------------

/// A release key made for one test (never a real one).
pub(crate) struct Keys {
    pub public: String,
    secret: minisign::SecretKey,
}

impl Keys {
    pub(crate) fn new() -> Keys {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        Keys { public: kp.pk.to_base64(), secret: kp.sk }
    }
    /// A minisign signature file over `bytes` with this trusted comment.
    pub(crate) fn sign_with(&self, bytes: &[u8], comment: &str) -> String {
        minisign::sign(None, &self.secret, std::io::Cursor::new(bytes), Some(comment), Some("test")).unwrap().into_string()
    }
    /// The manifest's bytes and its signature, as the release tool makes them.
    pub(crate) fn sign(&self, m: &manifest::Manifest) -> (Vec<u8>, String) {
        let bytes = serde_json::to_vec_pretty(m).unwrap();
        let sig = self.sign_with(&bytes, &manifest::trusted_comment(&m.channel, &m.version));
        (bytes, sig)
    }
}

/// A folder of its own under the system's temporary folder, removed afterwards.
pub(crate) struct Scratch(pub PathBuf);

impl Scratch {
    pub(crate) fn new(name: &str) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("nuclear-update-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn release(version: &str, package: Option<manifest::Package>) -> manifest::Manifest {
    let (os, arch) = manifest::platform();
    manifest::Manifest {
        schema: manifest::SCHEMA,
        product: manifest::PRODUCT.into(),
        channel: "stable".into(),
        version: version.into(),
        published: 1_800_000_000,
        notes: [("en".to_string(), "- **Faster** fillets\n- Fixed [a crash](https://example.org)".to_string())].into(),
        min_version: None,
        packages: vec![package.unwrap_or(manifest::Package {
            os: os.into(),
            arch: arch.into(),
            file: format!("packages/{version}/nuclear.zip"),
            size: 10,
            sha256: "0".repeat(64),
        })],
    }
}

/// A zip with these files (path, content, executable).
fn zip_of(path: &Path, files: &[(&str, &[u8], bool)]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, content, exec) in files {
        // Stored, not compressed: the tests count downloaded bytes.
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).unix_permissions(if *exec {
            0o755
        } else {
            0o644
        });
        w.start_file(*name, opts).unwrap();
        w.write_all(content).unwrap();
    }
    w.finish().unwrap();
}

fn package_for(zip: &Path, version: &str) -> manifest::Package {
    let (os, arch) = manifest::platform();
    manifest::Package {
        os: os.into(),
        arch: arch.into(),
        file: format!("packages/{version}/nuclear.zip"),
        size: std::fs::metadata(zip).unwrap().len(),
        sha256: stage::sha256_file(zip).unwrap(),
    }
}

/// A download that serves files from memory, continues a partial file (a range request), and can
/// be told to drop the connection after some bytes.
#[derive(Clone, Default)]
struct Server {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    cut_after: Arc<Mutex<Option<usize>>>,
    requests: Arc<Mutex<Vec<(String, u64)>>>,
}

impl Server {
    fn put(&self, url: &str, bytes: Vec<u8>) {
        self.files.lock().unwrap().insert(url.to_string(), bytes);
    }
    fn download(&self) -> stage::HttpDownload {
        let s = self.clone();
        Arc::new(move |url: &str, to: &Path, progress: &dyn Fn(u64, Option<u64>) -> bool| {
            let body = s.files.lock().unwrap().get(url).cloned().ok_or_else(|| FetchError::Failed("HTTP 404".into()))?;
            let have = std::fs::metadata(to).map(|m| m.len()).unwrap_or(0);
            s.requests.lock().unwrap().push((url.to_string(), have));
            let rest = body.get(have as usize..).unwrap_or_default();
            let cut = s.cut_after.lock().unwrap().take();
            let send = cut.map_or(rest, |n| &rest[..n.min(rest.len())]);
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(to).map_err(|e| FetchError::Failed(e.to_string()))?;
            for chunk in send.chunks(4096) {
                f.write_all(chunk).map_err(|e| FetchError::Failed(e.to_string()))?;
                if !progress(std::fs::metadata(to).map(|m| m.len()).unwrap_or(0), Some(body.len() as u64)) {
                    return Err(FetchError::Failed("cancelled".into()));
                }
            }
            if cut.is_some() {
                return Err(FetchError::Failed("connection reset".into()));
            }
            Ok(())
        })
    }
}

fn endpoint(keys: &Keys) -> Endpoint {
    Endpoint::new("https://updates.nuclear.example/", &keys.public).unwrap()
}

fn user_install(root: &Path) -> stage::Install {
    stage::Install { root: root.to_path_buf(), program: "nuclear".into(), kind: stage::InstallKind::User }
}

// ---- signed release information ---------------------------------------------------------------

#[test]
fn only_a_manifest_signed_by_the_release_key_for_its_channel_and_version_is_trusted() {
    let keys = Keys::new();
    let m = release("99.0.0", None);
    let (bytes, sig) = keys.sign(&m);
    assert_eq!(manifest::verify(&bytes, &sig, &keys.public, "stable").unwrap().version, "99.0.0");

    // One changed byte.
    let mut tampered = bytes.clone();
    let at = tampered.iter().position(|b| *b == b'9').unwrap();
    tampered[at] = b'8';
    assert!(manifest::verify(&tampered, &sig, &keys.public, "stable").is_err(), "a changed manifest");
    // Another key, even a valid one.
    assert!(manifest::verify(&bytes, &sig, &Keys::new().public, "stable").is_err(), "another key");
    assert!(manifest::verify(&bytes, &Keys::new().sign(&m).1, &keys.public, "stable").is_err(), "signed by someone else");
    // No signature, or not one.
    assert!(manifest::verify(&bytes, "", &keys.public, "stable").is_err());
    assert!(manifest::verify(&bytes, "untrusted comment: x\nnot base64\n", &keys.public, "stable").is_err());
    // A signed stable manifest offered as the beta channel, or a signature whose trusted comment
    // names another version: refused.
    assert!(manifest::verify(&bytes, &sig, &keys.public, "beta").is_err(), "another channel");
    let other = keys.sign_with(&bytes, &manifest::trusted_comment("stable", "99.0.1"));
    assert!(manifest::verify(&bytes, &other, &keys.public, "stable").is_err(), "another version in the signed comment");
    // Another product, a newer schema, or a package path leaving the endpoint.
    for broken in [
        manifest::Manifest { product: "other".into(), ..m.clone() },
        manifest::Manifest { schema: manifest::SCHEMA + 1, ..m.clone() },
        manifest::Manifest { packages: vec![manifest::Package { file: "../../evil.zip".into(), ..m.packages[0].clone() }], ..m.clone() },
        manifest::Manifest { packages: vec![manifest::Package { sha256: "xyz".into(), ..m.packages[0].clone() }], ..m.clone() },
    ] {
        let (bytes, sig) = keys.sign(&broken);
        assert!(manifest::verify(&bytes, &sig, &keys.public, "stable").is_err(), "{broken:?}");
    }
}

#[test]
fn backoff_grows_after_failures_and_never_passes_the_interval() {
    let memo = |failures| Memo { last_attempt: 1000.0, failures, ..Default::default() };
    let day = 24.0 * 3600.0;
    assert_eq!(memo(0).next_check(day), 1000.0 + day);
    assert_eq!(memo(1).next_check(day), 1000.0 + 300.0);
    assert_eq!(memo(2).next_check(day), 1000.0 + 900.0);
    assert!(memo(9).next_check(day) <= 1000.0 + 4.0 * 3600.0, "capped at a few hours");
    assert!(memo(9).next_check(1800.0) <= 1000.0 + 1800.0, "never later than the interval");
}

// ---- the status in the top-right corner ---------------------------------------------------------

/// A harness whose update endpoint is a fake server with this manifest (None: offline).
struct Online {
    h: crate::scenario::Harness,
    keys: Keys,
    answer: Arc<Mutex<Option<(Vec<u8>, String)>>>,
    _dir: Scratch,
}

impl Online {
    fn new() -> Online {
        let keys = Keys::new();
        let dir = Scratch::new("status");
        let mut h = crate::scenario::Harness::new();
        h.app.updater.endpoint = Some(Some(endpoint(&keys)));
        h.app.updater.updates_dir = Some(dir.0.clone());
        let answer: Arc<Mutex<Option<(Vec<u8>, String)>>> = Arc::new(Mutex::new(None));
        let served = answer.clone();
        h.app.services.http_get = Some(Arc::new(move |url: &str| {
            let a = served.lock().unwrap().clone().ok_or_else(|| FetchError::Failed("offline".into()))?;
            Ok(if url.ends_with(".minisig") { a.1.into_bytes() } else { a.0 })
        }));
        // Downloads aren't made in these tests; Update and Restart needs the service to be offered.
        h.app.services.http_download =
            Some(Arc::new(|_: &str, _: &Path, _: &dyn Fn(u64, Option<u64>) -> bool| Err(FetchError::Failed("not in tests".into()))));
        Online { h, keys, answer, _dir: dir }
    }
    fn serve(&self, m: Option<&manifest::Manifest>) {
        *self.answer.lock().unwrap() = m.map(|m| self.keys.sign(m));
    }
    /// Check for Updates, and wait for the answer.
    fn check(&mut self) -> Value {
        self.h.call("ui.update", json!({"action": "check"}));
        for _ in 0..500 {
            self.h.frame();
            if self.h.app.updater.checking.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(self.h.app.updater.checking.is_none(), "the check didn't finish");
        self.h.frames(2);
        self.h.call("ui.update", json!({}))["result"].clone()
    }
}

#[test]
fn a_build_without_an_update_endpoint_never_says_up_to_date() {
    let mut h = crate::scenario::Harness::new();
    h.app.updater.endpoint = Some(None);
    h.frames(2);
    let v = h.call("ui.update", json!({"action": "check"}))["result"].clone();
    assert_eq!(v["status"], "NotConfigured");
    assert_eq!(v["configured"], false);
    assert!(h.app.updater.checking.is_none(), "nothing is asked");
    assert!(crate::scenario::rect_of("titlebar:update_status").is_some(), "the status is still shown");
    assert!(crate::scenario::handle_at("titlebar:version").is_some(), "and the version");
}

#[test]
fn the_status_shows_up_to_date_available_and_offline_from_real_answers() {
    let mut o = Online::new();
    assert_eq!(o.h.call("ui.update", json!({}))["result"].clone()["status"], "Unknown", "nothing checked yet: no checkmark");

    // The newest release is this one: up to date, with the time of the check.
    o.serve(Some(&release(current_version(), None)));
    let v = o.check();
    assert_eq!(v["status"], "UpToDate");
    assert_eq!(v["text"], "You're up to date.");
    assert!(v["last_success"].as_f64().unwrap() > 0.0);

    // Offline: never the checkmark after a failed check.
    o.serve(None);
    let v = o.check();
    assert_eq!(v["status"], "Offline");
    assert!(v["last_error"].as_str().unwrap().contains("offline"));
    assert_ne!(v["text"], "You're up to date.");

    // A newer release: the amber alert, once announced in the status line.
    let newer = release("99.0.0", None);
    o.serve(Some(&newer));
    let v = o.check();
    assert_eq!(v["status"], "Available");
    assert_eq!(v["text"], "Update available.");
    assert_eq!(v["available"], "99.0.0");
    assert_eq!(v["open"], true, "Check for Updates opens the panel when it finds one");
    assert_eq!(o.h.app.preferences.update.notified, "99.0.0");
    assert!(o.h.widget("Update and Restart").is_some(), "the panel offers the one action");
    assert!(o.h.widget("Faster fillets").is_some(), "with the release notes");
    assert!(o.h.widget("https://example.org").is_none(), "links in notes are text, never opened");
    o.h.app.status = None;
    o.check();
    assert!(o.h.app.status.is_none(), "the same release isn't announced again");

    // Offline again: the update stays known, and the panel says downloading needs a connection.
    o.serve(None);
    let v = o.check();
    assert_eq!(v["status"], "Available");
    assert_eq!(v["text"], crate::i18n::tr("updater.status.available_offline"));
    assert!(o.h.widget("Update and Restart").is_none(), "no download offline");
    assert!(o.h.widget(crate::i18n::tr("updater.offline_download")).is_some());
}

#[test]
fn a_tampered_or_replayed_answer_is_refused() {
    let mut o = Online::new();
    let mut m = release("99.0.0", None);
    m.published = 2_000_000_000;
    o.serve(Some(&m));
    assert_eq!(o.check()["status"], "Available");

    // An older (replayed) signed manifest that says there is nothing new: refused.
    let mut old = release(current_version(), None);
    old.published = 1_900_000_000;
    o.serve(Some(&old));
    let v = o.check();
    assert_ne!(v["status"], "UpToDate");
    assert!(v["last_error"].as_str().unwrap().contains("older"));
    assert_eq!(v["available"], "99.0.0", "the newer release stays known");

    // A manifest whose signature doesn't match.
    let (bytes, _) = o.keys.sign(&m);
    *o.answer.lock().unwrap() = Some((bytes, Keys::new().sign(&m).1));
    let v = o.check();
    assert_eq!(v["status"], "Available", "the earlier verified release, not the forged answer");
    assert!(!v["last_error"].is_null());
}

#[test]
fn a_found_update_is_remembered_and_verified_again_at_the_next_start() {
    let mut o = Online::new();
    o.serve(Some(&release("99.0.0", None)));
    o.check();
    let memo = o.h.app.preferences.update.clone();
    // The next start, offline: the update is still known, from the remembered signed manifest.
    let mut h = crate::scenario::Harness::new();
    h.app.updater.endpoint = Some(Some(endpoint(&o.keys)));
    h.app.preferences.update = memo.clone();
    h.app.updater.started = false;
    h.frames(2);
    assert_eq!(h.call("ui.update", json!({}))["result"].clone()["available"], "99.0.0");
    // With another key compiled in, the remembered manifest doesn't verify: forgotten.
    let mut h = crate::scenario::Harness::new();
    h.app.updater.endpoint = Some(Some(endpoint(&Keys::new())));
    h.app.preferences.update = memo;
    h.app.updater.started = false;
    h.frames(2);
    assert!(h.call("ui.update", json!({}))["result"].clone()["available"].is_null());
}

#[test]
fn the_status_and_panel_read_in_portuguese_and_russian() {
    for (lang, up_to_date, title) in [("pt-BR", "Você está atualizado.", "Atualizações"), ("ru", "У вас последняя версия.", "Обновления")]
    {
        let mut o = Online::new();
        o.h.call("ui.prefs", json!({"language": lang}));
        o.serve(Some(&release(current_version(), None)));
        assert_eq!(o.check()["status"], "UpToDate");
        o.h.call("ui.update", json!({"action": "open"}));
        o.h.frames(2);
        // Drawn in the user's language (the control channel itself answers outside a frame).
        assert!(o.h.widget(title).is_some(), "{lang}: the panel's title");
        assert!(o.h.widget(up_to_date).is_some(), "{lang}: the status");
        o.h.call("ui.prefs", json!({"language": "en"}));
    }
}

// ---- staging -------------------------------------------------------------------------------------

#[test]
fn install_kinds_are_told_apart() {
    let yes = |_: &Path| true;
    let no = |_: &Path| false;
    let win = stage::detect(Path::new("C:/Users/me/Nuclear/nuclear.exe"), "windows", &yes);
    assert_eq!(win.kind, stage::InstallKind::User, "a portable folder");
    assert_eq!(win.program, "nuclear.exe");
    assert_eq!(stage::detect(Path::new("C:/Program Files/Nuclear/nuclear.exe"), "windows", &no).kind, stage::InstallKind::Elevated);
    let mac = stage::detect(Path::new("/Applications/Nuclear.app/Contents/MacOS/nuclear"), "macos", &yes);
    assert_eq!((mac.root.as_path(), mac.program.as_str()), (Path::new("/Applications"), "Nuclear.app/Contents/MacOS/nuclear"));
    assert!(matches!(
        stage::detect(Path::new("/Applications/Nuclear.app/Contents/MacOS/nuclear"), "macos", &no).kind,
        stage::InstallKind::Unsupported(_)
    ));
    assert!(matches!(stage::detect(Path::new("/usr/bin/nuclear"), "linux", &yes).kind, stage::InstallKind::Unsupported(_)));
    assert_eq!(stage::detect(Path::new("/home/me/nuclear/nuclear"), "linux", &yes).kind, stage::InstallKind::User);
}

/// A package served at the endpoint, and the release that lists it.
fn served_package(server: &Server, keys: &Keys, version: &str, files: &[(&str, &[u8], bool)], dir: &Path) -> manifest::Manifest {
    let zip = dir.join(format!("pkg-{version}.zip"));
    zip_of(&zip, files);
    let package = package_for(&zip, version);
    server.put(&endpoint(keys).package_url(&package), std::fs::read(&zip).unwrap());
    release(version, Some(package))
}

#[test]
fn a_verified_package_is_staged_beside_the_installation_without_touching_it() {
    let dir = Scratch::new("stage");
    let (root, updates) = (dir.0.join("app"), dir.0.join("updates"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("nuclear"), "old").unwrap();
    let (server, keys) = (Server::default(), Keys::new());
    let m = served_package(&server, &keys, "99.0.0", &[("nuclear", b"new", true), ("licences/LICENSE", b"MIT", false)], &dir.0);
    let progress = stage::Progress::default();
    let staged = stage::prepare(&m, &m.packages[0], &endpoint(&keys), &server.download(), &user_install(&root), &updates, &progress).unwrap();
    assert_eq!(staged.version, "99.0.0");
    assert_eq!(staged.payload, root.join(stage::WORK_DIR).join("incoming-99.0.0"));
    let mut entries = staged.entries.clone();
    entries.sort();
    assert_eq!(entries, vec!["licences".to_string(), "nuclear".to_string()]);
    assert_eq!(std::fs::read_to_string(staged.payload.join("nuclear")).unwrap(), "new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(std::fs::metadata(staged.payload.join("nuclear")).unwrap().permissions().mode() & 0o111 != 0, "the program stays executable");
    }
    assert_eq!(std::fs::read_to_string(root.join("nuclear")).unwrap(), "old", "the installation is untouched");
}

#[test]
fn a_corrupt_package_is_rejected_and_removed() {
    let dir = Scratch::new("corrupt");
    let (root, updates) = (dir.0.join("app"), dir.0.join("updates"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("nuclear"), "old").unwrap();
    let (server, keys) = (Server::default(), Keys::new());
    let m = served_package(&server, &keys, "99.0.0", &[("nuclear", b"new", true)], &dir.0);
    let url = endpoint(&keys).package_url(&m.packages[0]);
    // The same size, one byte changed on the server (or on the way).
    let mut bytes = server.files.lock().unwrap()[&url].clone();
    let last = bytes.len() - 30;
    bytes[last] ^= 0xff;
    server.put(&url, bytes);
    let err =
        stage::prepare(&m, &m.packages[0], &endpoint(&keys), &server.download(), &user_install(&root), &updates, &Default::default()).unwrap_err();
    assert_eq!(err.key, "updater.err.verify_failed");
    assert!(!updates.join("downloads/99.0.0/nuclear.zip.part").exists(), "the bad download is deleted");
    assert!(!root.join(stage::WORK_DIR).join("incoming-99.0.0").exists());
    assert_eq!(std::fs::read_to_string(root.join("nuclear")).unwrap(), "old");

    // More data than the signed size: stopped.
    let mut long = server.files.lock().unwrap()[&url].clone();
    long.extend(vec![0u8; 100_000]);
    server.put(&url, long);
    let err =
        stage::prepare(&m, &m.packages[0], &endpoint(&keys), &server.download(), &user_install(&root), &updates, &Default::default()).unwrap_err();
    assert!(err.key == "updater.err.too_much_data" || err.key == "updater.err.verify_failed", "{err}");
}

#[test]
fn a_package_that_escapes_its_folder_or_lacks_the_program_is_refused() {
    let dir = Scratch::new("escape");
    let (root, updates) = (dir.0.join("app"), dir.0.join("updates"));
    std::fs::create_dir_all(&root).unwrap();
    let (server, keys) = (Server::default(), Keys::new());
    for (version, files) in [
        ("99.0.1", vec![("nuclear", &b"x"[..], true), ("../outside.txt", &b"x"[..], false)]),
        ("99.0.2", vec![("readme.txt", &b"x"[..], false)]),
        ("99.0.3", vec![("nuclear", &b"x"[..], true), (".nuclear-update/journal.json", &b"{}"[..], false)]),
    ] {
        let m = served_package(&server, &keys, version, &files, &dir.0);
        let err = stage::prepare(&m, &m.packages[0], &endpoint(&keys), &server.download(), &user_install(&root), &updates, &Default::default())
            .unwrap_err();
        assert_eq!(err.key, "updater.err.bad_package", "{version}: {err}");
    }
    assert!(!dir.0.join("outside.txt").exists());
}

#[test]
fn an_interrupted_download_continues_and_the_installation_is_never_harmed() {
    let dir = Scratch::new("resume");
    let (root, updates) = (dir.0.join("app"), dir.0.join("updates"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("nuclear"), "old").unwrap();
    let (server, keys) = (Server::default(), Keys::new());
    let big: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let m = served_package(&server, &keys, "99.0.0", &[("nuclear", b"new", true), ("data.bin", &big, false)], &dir.0);
    *server.cut_after.lock().unwrap() = Some(50_000);
    let err =
        stage::prepare(&m, &m.packages[0], &endpoint(&keys), &server.download(), &user_install(&root), &updates, &Default::default()).unwrap_err();
    assert_eq!(err.key, "updater.err.interrupted");
    assert_eq!(std::fs::read_to_string(root.join("nuclear")).unwrap(), "old");
    let part = updates.join("downloads/99.0.0/nuclear.zip.part");
    assert_eq!(std::fs::metadata(&part).unwrap().len(), 50_000, "the part downloaded is kept");
    // Next time it continues from there and the result verifies.
    let staged =
        stage::prepare(&m, &m.packages[0], &endpoint(&keys), &server.download(), &user_install(&root), &updates, &Default::default()).unwrap();
    assert_eq!(server.requests.lock().unwrap().last().map(|r| r.1), Some(50_000), "a range request from 50 000 bytes");
    assert_eq!(std::fs::read(staged.payload.join("data.bin")).unwrap(), big);
}

#[test]
fn preparing_can_be_cancelled() {
    let dir = Scratch::new("cancel");
    let (root, updates) = (dir.0.join("app"), dir.0.join("updates"));
    std::fs::create_dir_all(&root).unwrap();
    let (server, keys) = (Server::default(), Keys::new());
    let big = vec![7u8; 300_000];
    let m = served_package(&server, &keys, "99.0.0", &[("nuclear", &big, true)], &dir.0);
    let progress = stage::Progress::default();
    progress.cancel.store(true, Ordering::Relaxed);
    let err = stage::prepare(&m, &m.packages[0], &endpoint(&keys), &server.download(), &user_install(&root), &updates, &progress).unwrap_err();
    assert!(err.is_cancelled());
    assert!(!root.join(stage::WORK_DIR).join("incoming-99.0.0").exists());
}

// ---- the helper: swap, health check, rollback --------------------------------------------------

#[cfg(unix)]
mod helper {
    use super::*;

    /// A program that reports a healthy start as `version` (or fails at start), and notes that it ran.
    /// Started by the helper, it also changes the settings, as a new version may.
    fn program(version: &str, healthy: bool, settings: &Path) -> Vec<u8> {
        let report = if healthy { format!("printf 'ok {version}' > \"$NUCLEAR_UPDATE_HEALTH\"") } else { "exit 1".into() };
        let settings = settings.join("app.ron");
        format!(
            "#!/bin/sh\nprintf '{version}\\n' >> \"$(dirname \"$0\")/ran.log\"\n[ -n \"$NUCLEAR_UPDATE_HEALTH\" ] && {{ printf 'changed by {version}' > '{}'; {report}; }}\nexit 0\n",
            settings.display()
        )
        .into_bytes()
    }

    struct Fixture {
        dir: Scratch,
        root: PathBuf,
        updates: PathBuf,
        settings: PathBuf,
    }

    impl Fixture {
        fn new() -> Fixture {
            let dir = Scratch::new("helper");
            let (root, updates, settings) = (dir.0.join("app"), dir.0.join("updates"), dir.0.join("settings"));
            for d in [&root, &updates, &settings] {
                std::fs::create_dir_all(d).unwrap();
            }
            write_exec(&root.join("nuclear"), &program("1.0.0", true, &settings));
            std::fs::create_dir_all(root.join("licences")).unwrap();
            std::fs::write(root.join("licences/LICENSE"), "old licence").unwrap();
            // Things that are not part of the package: never touched.
            std::fs::write(root.join("my design.solidcraft"), "the user's design").unwrap();
            std::fs::write(root.join("portable.ini"), "portable data").unwrap();
            std::fs::write(settings.join("app.ron"), "the user's settings").unwrap();
            Fixture { dir, root, updates, settings }
        }

        /// Stage version `to` (its program healthy or not) and run the helper as Nuclear would.
        fn update(&self, to: &str, healthy: bool, entries: &[&str]) -> (i32, apply::State) {
            let incoming = self.root.join(stage::WORK_DIR).join(format!("incoming-{to}"));
            std::fs::create_dir_all(incoming.join("licences")).unwrap();
            write_exec(&incoming.join("nuclear"), &program(to, healthy, &self.settings));
            std::fs::write(incoming.join("licences/LICENSE"), "new licence").unwrap();
            let plan = apply::Plan {
                from_version: "1.0.0".into(),
                to_version: to.into(),
                root: self.root.clone(),
                program: "nuclear".into(),
                payload: incoming,
                entries: entries.iter().map(|e| e.to_string()).collect(),
                updates: self.updates.clone(),
                settings: Some(self.settings.clone()),
                settings_files: vec!["app.ron".into()],
                args: Vec::new(),
                health_timeout_s: 20,
                elevated: false,
            };
            let path = self.updates.join("plan.json");
            std::fs::write(&path, serde_json::to_vec(&plan).unwrap()).unwrap();
            let code = apply::run_helper(&path);
            (code, apply::State::load(&self.updates))
        }

        /// What ran, once `last` has (the started program is detached from the helper).
        fn ran_until(&self, last: &str) -> String {
            let mut s = String::new();
            for _ in 0..500 {
                s = std::fs::read_to_string(self.root.join("ran.log")).unwrap_or_default();
                if s.trim_end().ends_with(last) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            s
        }

        fn assert_untouched_user_files(&self) {
            assert_eq!(std::fs::read_to_string(self.root.join("my design.solidcraft")).unwrap(), "the user's design");
            assert_eq!(std::fs::read_to_string(self.root.join("portable.ini")).unwrap(), "portable data");
        }
    }

    fn write_exec(path: &Path, bytes: &[u8]) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_healthy_new_version_is_kept_and_the_old_one_removed() {
        let f = Fixture::new();
        let (code, state) = f.update("2.0.0", true, &["nuclear", "licences"]);
        assert_eq!(code, 0, "{state:?}");
        assert_eq!(state.last.as_ref().map(|l| l.result.as_str()), Some("installed"));
        assert!(std::fs::read_to_string(f.root.join("nuclear")).unwrap().contains("2.0.0"));
        assert_eq!(std::fs::read_to_string(f.root.join("licences/LICENSE")).unwrap(), "new licence");
        assert_eq!(apply::read_journal(&f.root).unwrap().state, "committed");
        assert!(!f.root.join(stage::WORK_DIR).join("previous").exists(), "the previous version goes once the new one started");
        assert!(f.ran_until("2.0.0").starts_with("2.0.0"), "the new version was started");
        f.assert_untouched_user_files();
        assert_eq!(std::fs::read_to_string(f.settings.join("app.ron")).unwrap(), "changed by 2.0.0", "the new version's settings stay");
        let _ = &f.dir;
    }

    #[test]
    fn a_new_version_that_fails_to_start_is_rolled_back_with_its_settings() {
        let f = Fixture::new();
        let (code, state) = f.update("2.0.0", false, &["nuclear", "licences"]);
        assert_eq!(code, 1);
        let last = state.last.clone().unwrap();
        assert_eq!(last.result, "rolled_back");
        assert!(last.reason.contains("closed as it started"), "{}", last.reason);
        assert!(std::fs::read_to_string(f.root.join("nuclear")).unwrap().contains("1.0.0"), "the previous program is back");
        assert_eq!(std::fs::read_to_string(f.root.join("licences/LICENSE")).unwrap(), "old licence");
        assert_eq!(std::fs::read_to_string(f.settings.join("app.ron")).unwrap(), "the user's settings", "settings as they were");
        assert_eq!(apply::read_journal(&f.root).unwrap().state, "rolled_back");
        let ran = f.ran_until("1.0.0");
        assert!(ran.contains("2.0.0") && ran.trim_end().ends_with("1.0.0"), "the new one tried, then the previous one started: {ran}");
        f.assert_untouched_user_files();
        assert_eq!(state.attempts.get("2.0.0"), Some(&1));
    }

    #[test]
    fn an_update_that_keeps_failing_is_not_tried_again_in_a_loop() {
        let f = Fixture::new();
        let mut state = apply::State::default();
        state.attempts.insert("2.0.0".into(), apply::MAX_ATTEMPTS);
        state.save(&f.updates);
        let (code, state) = f.update("2.0.0", true, &["nuclear", "licences"]);
        assert_eq!(code, 1);
        assert_eq!(state.last.unwrap().result, "failed");
        assert!(std::fs::read_to_string(f.root.join("nuclear")).unwrap().contains("1.0.0"), "nothing changed");
        assert!(f.ran_until("1.0.0").starts_with("1.0.0"), "the version the user had starts again");
    }

    #[test]
    fn an_install_failure_midway_puts_everything_back() {
        let f = Fixture::new();
        // The second entry isn't in the staged package: placing it fails after the first was swapped.
        let (code, state) = f.update("2.0.0", true, &["nuclear", "missing-part"]);
        assert_eq!(code, 1);
        assert_eq!(state.last.unwrap().result, "failed");
        assert!(std::fs::read_to_string(f.root.join("nuclear")).unwrap().contains("1.0.0"));
        assert_eq!(std::fs::read_to_string(f.root.join("licences/LICENSE")).unwrap(), "old licence");
        f.assert_untouched_user_files();
    }

    #[test]
    fn an_interrupted_swap_is_undone_by_the_previous_version_at_its_next_start() {
        let f = Fixture::new();
        // A helper killed after moving the old program aside and placing the new one.
        let work = f.root.join(stage::WORK_DIR);
        let incoming = work.join("incoming-2.0.0");
        std::fs::create_dir_all(work.join("previous")).unwrap();
        std::fs::create_dir_all(&incoming).unwrap();
        std::fs::rename(f.root.join("nuclear"), work.join("previous/nuclear")).unwrap();
        write_exec(&f.root.join("nuclear"), &program("2.0.0", true, &f.settings));
        let journal = apply::Journal {
            from: "1.0.0".into(),
            to: "2.0.0".into(),
            state: "swapping".into(),
            steps: vec![apply::Step { entry: "nuclear".into(), had_old: true, old_moved: true, new_placed: true }],
            incoming,
        };
        std::fs::write(work.join("journal.json"), serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(apply::recover(&f.root, &f.updates, "3.0.0").is_none(), "an unrelated version leaves it alone");
        let line = apply::recover(&f.root, &f.updates, "1.0.0").unwrap();
        assert!(line.contains("undone"), "{line}");
        assert!(std::fs::read_to_string(f.root.join("nuclear")).unwrap().contains("1.0.0"));
        assert_eq!(apply::read_journal(&f.root).unwrap().state, "rolled_back");
    }

    #[test]
    fn a_new_version_started_without_its_helper_commits_the_update() {
        let f = Fixture::new();
        let work = f.root.join(stage::WORK_DIR);
        std::fs::create_dir_all(work.join("previous")).unwrap();
        let journal = apply::Journal {
            from: "1.0.0".into(),
            to: "2.0.0".into(),
            state: "starting".into(),
            steps: Vec::new(),
            incoming: work.join("incoming-2.0.0"),
        };
        std::fs::write(work.join("journal.json"), serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(apply::recover(&f.root, &f.updates, "2.0.0").unwrap().contains("committed"));
        assert!(!work.join("previous").exists());
    }

    #[test]
    fn the_helper_waits_for_every_running_instance() {
        let f = Fixture::new();
        let lock = apply::register_instance(&f.updates).unwrap();
        assert_eq!(apply::other_instances(&f.updates), 0, "this process doesn't count itself");
        // Another instance: its lock file held by another handle (as another process would).
        let other = f.updates.join("instances/999999.lock");
        let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&other).unwrap();
        held.lock().unwrap();
        assert_eq!(apply::other_instances(&f.updates), 1);
        drop(held);
        assert_eq!(apply::other_instances(&f.updates), 0, "a closed instance no longer counts");
        drop(lock);
    }
}

// ---- the session an update closes and reopens --------------------------------------------------

#[test]
fn unsaved_designs_survive_an_update_as_recovery_checkpoints_not_versions() {
    let dir = Scratch::new("session");
    let updates = dir.0.join("updates");
    let mut h = crate::scenario::Harness::new();
    crate::recovery_ui::start(&mut h.app, &dir.0.join("recovery"), std::time::Duration::from_secs(3600));
    let saved = dir.0.join("saved.solidcraft");
    h.app.run("solid.box", json!({"length": 10, "width": 10, "height": 10})).unwrap();
    h.app.session.doc_mut().name = "Bracket".into();
    h.app.session.path = Some(saved.to_string_lossy().into_owned());
    // Unsaved: no file was written, and no version.
    assert!(h.app.session.is_dirty());

    let kept = session::protect(&mut h.app, &updates, "99.0.0").unwrap();
    assert_eq!(kept.tabs.len(), 1);
    let tab = &kept.tabs[0];
    assert_eq!(tab.path.as_deref(), Some(saved.to_string_lossy().as_ref()));
    let id = tab.recovery.clone().expect("a checkpoint for the unsaved design");
    assert!(solidcraft_engine::recovery::load(&kept.recovery_dir, &id).is_ok(), "the checkpoint opens");
    assert!(!saved.exists(), "the design's own file isn't written by the update");
    assert_eq!(session::describe(&kept)["unsaved"], 1);

    // Another version's start doesn't take it; the new version does, once.
    assert!(session::take(&updates, "50.0.0").is_none());
    assert!(!updates.join("session.json").exists(), "a session for another version is dropped");
    session::protect(&mut h.app, &updates, "99.0.0").unwrap();
    assert!(session::pending(&updates, "99.0.0"));
    let back = session::take(&updates, "99.0.0").unwrap();
    assert!(session::take(&updates, "99.0.0").is_none(), "read once");

    // Restored into a fresh app: the design with its changes, still unsaved, at its path.
    let mut fresh = crate::scenario::Harness::new();
    assert_eq!(session::restore(&mut fresh.app, &back), 1);
    for _ in 0..400 {
        fresh.frame();
        if fresh.app.session.doc.name == "Bracket" && !fresh.app.file_load.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(fresh.app.session.doc.name, "Bracket");
    assert!(fresh.app.session.is_dirty(), "the changes come back unsaved");
    assert_eq!(fresh.app.session.path.as_deref(), Some(saved.to_string_lossy().as_ref()));
    assert!(!fresh.app.session.doc.features.is_empty(), "with the box");
}

#[test]
fn without_autosave_unsaved_work_stops_the_update() {
    let dir = Scratch::new("noautosave");
    let mut h = crate::scenario::Harness::new();
    h.app.autosave = None;
    h.app.run("solid.box", json!({"length": 10, "width": 10, "height": 10})).unwrap();
    let err = session::protect(&mut h.app, &dir.0, "99.0.0").unwrap_err();
    assert!(err.contains("autosave"), "{err}");
    assert!(!dir.0.join("session.json").exists(), "nothing is handed over");
}

// ---- release notes ------------------------------------------------------------------------------

#[test]
fn release_notes_are_simple_markdown_without_links() {
    let blocks = parse_markdown("## New\n- **Bold** and `code`\n- a [link](https://x.example)\n\nText");
    assert!(matches!(&blocks[0], Block::Heading(_)));
    let text = format!("{blocks:?}");
    assert!(text.contains("link") && !text.contains("https://x.example"), "{text}");
}
