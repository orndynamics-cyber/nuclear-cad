//! `cargo xtask update-release <step>`: the release side of Nuclear's one-click updates
//! (docs/nuclear/updates.md). It turns built application folders into the files the update
//! endpoint serves, all under one site folder:
//!
//! ```text
//! <site>/v1/packages/<version>/nuclear-<version>-<os>-<arch>.zip   the packages (deterministic zips)
//! <site>/v1/<channel>.json                                          the release manifest
//! <site>/v1/<channel>.json.minisig                                  its minisign signature
//! ```
//!
//! Steps:
//! - `keygen --out DIR [--unencrypted]`: a new release key pair (`nuclear-update.key`, `.pub`).
//!   The key is encrypted with `NUCLEAR_UPDATE_SIGNING_PASSWORD`; `--unencrypted` is for a local
//!   staging key only. Prints the public key line to build the app with (`NUCLEAR_UPDATE_PUBLIC_KEY`).
//! - `package --version V --os OS --arch ARCH --input DIR --site SITE`: zip the application folder
//!   (`nuclear.exe` and its licences, or `Nuclear.app`). Debug symbols, source maps and anything
//!   that looks like a key are refused, so they never reach a public package.
//! - `manifest --version V --channel C --site SITE [--notes DIR] [--min-version V] [--published UNIX]`:
//!   write the manifest from the packages of V (sizes and SHA-256 read from the files) and the
//!   notes in `DIR/<lang>.md`.
//! - `sign --channel C --site SITE`: sign the manifest with the secret key in
//!   `NUCLEAR_UPDATE_SIGNING_KEY` (the key file's text) or `NUCLEAR_UPDATE_SIGNING_KEY_FILE`, and
//!   `NUCLEAR_UPDATE_SIGNING_PASSWORD`. The trusted comment names the channel and version.
//! - `verify --channel C --site SITE --public-key KEY`: check the signature, every package's size
//!   and hash, and that no package carries a secret, before anything is published.
//! - `serve --site SITE [--port 8765] [--cut-after BYTES]`: a local staging endpoint on
//!   `http://127.0.0.1:PORT/` (range requests included) for testing a build made with that URL.
//!   `--cut-after` drops the first package download after that many bytes, to show that an
//!   interrupted download harms nothing and continues. Never a production server.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const USAGE: &str = "usage: cargo xtask update-release keygen|package|manifest|sign|verify|serve [options] (see xtask/src/update_release.rs)";
const KEY_FILE: &str = "nuclear-update.key";
const PUB_FILE: &str = "nuclear-update.pub";
/// What a package must never contain: debugging artifacts and development files.
const PRIVATE_SUFFIXES: [&str; 8] = [".pdb", ".dwp", ".debug", ".map", ".ilk", ".exp", ".lib", ".key"];
const PRIVATE_DIRS: [&str; 4] = [".dSYM", ".git", "target", "src"];
/// Markers of key material, checked in every packaged file.
const SECRET_MARKERS: [&str; 3] = ["minisign encrypted secret key", "BEGIN PRIVATE KEY", "BEGIN OPENSSH PRIVATE KEY"];

pub fn run(args: &[&str]) -> Result<(), String> {
    let (step, rest) = args.split_first().ok_or(USAGE)?;
    let opts = Opts::parse(rest)?;
    match *step {
        "keygen" => keygen(&opts),
        "package" => package(&opts),
        "manifest" => manifest(&opts),
        "sign" => sign(&opts),
        "verify" => verify(&opts),
        "serve" => serve(&opts),
        _ => Err(USAGE.into()),
    }
}

struct Opts(BTreeMap<String, String>);

impl Opts {
    fn parse(args: &[&str]) -> Result<Opts, String> {
        let mut map = BTreeMap::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let key = a.strip_prefix("--").ok_or_else(|| format!("unexpected `{a}`\n{USAGE}"))?;
            if key == "unencrypted" {
                map.insert(key.to_string(), "1".into());
                continue;
            }
            let value = it.next().ok_or_else(|| format!("--{key} needs a value"))?;
            map.insert(key.to_string(), value.to_string());
        }
        Ok(Opts(map))
    }
    fn get(&self, k: &str) -> Result<&str, String> {
        self.0.get(k).map(String::as_str).ok_or_else(|| format!("missing --{k}\n{USAGE}"))
    }
    fn opt(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str)
    }
}

fn io(p: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", p.display())
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

fn version_ok(v: &str) -> Result<(), String> {
    let core = v.split(['-', '+']).next().unwrap_or_default();
    if name_ok(v) && core.split('.').count() == 3 && core.split('.').all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
        Ok(())
    } else {
        Err(format!("`{v}` is not a semantic version"))
    }
}

fn keygen(o: &Opts) -> Result<(), String> {
    let out = PathBuf::from(o.get("out")?);
    std::fs::create_dir_all(&out).map_err(io(&out))?;
    let (key, public) = (out.join(KEY_FILE), out.join(PUB_FILE));
    if key.exists() {
        return Err(format!("{} exists; refusing to replace a release key", key.display()));
    }
    let pair = if o.opt("unencrypted").is_some() {
        // Stored without a password (an empty one): staging only.
        minisign::KeyPair::generate_encrypted_keypair(Some(String::new()))
    } else {
        let password = std::env::var("NUCLEAR_UPDATE_SIGNING_PASSWORD")
            .map_err(|_| "set NUCLEAR_UPDATE_SIGNING_PASSWORD (or pass --unencrypted for a staging key)")?;
        minisign::KeyPair::generate_encrypted_keypair(Some(password))
    }
    .map_err(|e| e.to_string())?;
    let sk = pair.sk.to_box(Some("Nuclear update signing key")).map_err(|e| e.to_string())?;
    let pk = pair.pk.to_box().map_err(|e| e.to_string())?;
    write_private(&key, &sk.to_bytes())?;
    std::fs::write(&public, pk.to_bytes()).map_err(io(&public))?;
    println!("update-release: wrote {} (keep it secret) and {}", key.display(), public.display());
    println!("NUCLEAR_UPDATE_PUBLIC_KEY={}", pair.pk.to_base64());
    Ok(())
}

/// A file only its owner can read.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path).map_err(io(path))?;
    f.write_all(bytes).map_err(io(path))
}

/// Every file under `dir` (relative paths with `/`), sorted.
fn walk(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(io(&d))? {
            let e = e.map_err(io(&d))?;
            let p = e.path();
            let t = e.file_type().map_err(io(&p))?;
            if t.is_symlink() {
                return Err(format!("{}: symbolic links can't be packaged", p.display()));
            }
            if t.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
                out.push((rel, p));
            }
        }
    }
    out.sort();
    Ok(out)
}

fn private_path(rel: &str) -> bool {
    rel.split('/').any(|part| PRIVATE_DIRS.iter().any(|d| part.eq_ignore_ascii_case(d) || part.ends_with(d)))
        || PRIVATE_SUFFIXES.iter().any(|s| rel.to_ascii_lowercase().ends_with(s))
}

fn holds_secret(bytes: &[u8]) -> Option<&'static str> {
    SECRET_MARKERS.into_iter().find(|m| bytes.windows(m.len()).any(|w| w == m.as_bytes()))
}

fn package(o: &Opts) -> Result<(), String> {
    let (version, os, arch) = (o.get("version")?, o.get("os")?, o.get("arch")?);
    version_ok(version)?;
    if !name_ok(os) || !name_ok(arch) {
        return Err("bad --os or --arch".into());
    }
    let input = PathBuf::from(o.get("input")?);
    let files = walk(&input)?;
    if files.is_empty() {
        return Err(format!("{} is empty", input.display()));
    }
    let exe = if os == "windows" { "nuclear.exe" } else { "nuclear" };
    let has_app = files.iter().any(|(rel, _)| rel == exe || (os == "macos" && rel.starts_with("Nuclear.app/Contents/MacOS/")));
    if !has_app {
        return Err(format!("{} has no {exe} (or Nuclear.app on macOS)", input.display()));
    }
    let dir = PathBuf::from(o.get("site")?).join("v1/packages").join(version);
    std::fs::create_dir_all(&dir).map_err(io(&dir))?;
    let out = dir.join(format!("nuclear-{version}-{os}-{arch}.zip"));
    let file = std::fs::File::create(&out).map_err(io(&out))?;
    let mut zip = zip::ZipWriter::new(file);
    let mut skipped = Vec::new();
    for (rel, path) in &files {
        if private_path(rel) {
            skipped.push(rel.clone());
            continue;
        }
        let bytes = std::fs::read(path).map_err(io(path))?;
        if let Some(marker) = holds_secret(&bytes) {
            let _ = std::fs::remove_file(&out);
            return Err(format!("{rel} contains key material (`{marker}`); it must never be packaged"));
        }
        let mode = file_mode(path);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(mode);
        zip.start_file(rel.as_str(), opts).map_err(|e| e.to_string())?;
        zip.write_all(&bytes).map_err(io(&out))?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    for s in &skipped {
        println!("update-release: left out {s} (debugging or development file; keep it with the private build artifacts)");
    }
    let (size, hash) = digest(&out)?;
    println!("update-release: wrote {} ({size} bytes, sha256 {hash})", out.display());
    Ok(())
}

#[cfg(unix)]
fn file_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    let executable = std::fs::metadata(path).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false);
    if executable { 0o755 } else { 0o644 }
}

#[cfg(not(unix))]
fn file_mode(path: &Path) -> u32 {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if name.ends_with(".exe") || !name.contains('.') { 0o755 } else { 0o644 }
}

fn digest(path: &Path) -> Result<(u64, String), String> {
    let mut f = std::fs::File::open(path).map_err(io(path))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(io(path))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        h.update(&buf[..n]);
    }
    Ok((size, h.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}

fn manifest(o: &Opts) -> Result<(), String> {
    let (version, channel) = (o.get("version")?, o.get("channel")?);
    version_ok(version)?;
    if !name_ok(channel) {
        return Err("bad --channel".into());
    }
    if channel == "stable" && version.contains('-') {
        return Err("a prerelease can't go to the stable channel".into());
    }
    let site = PathBuf::from(o.get("site")?);
    let dir = site.join("v1/packages").join(version);
    let prefix = format!("nuclear-{version}-");
    let mut packages = Vec::new();
    for e in std::fs::read_dir(&dir).map_err(io(&dir))? {
        let p = e.map_err(io(&dir))?.path();
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let Some(rest) = name.strip_prefix(&prefix).and_then(|r| r.strip_suffix(".zip")) else { continue };
        let Some((os, arch)) = rest.split_once('-') else { continue };
        let (size, sha256) = digest(&p)?;
        packages.push(json!({"os": os, "arch": arch, "file": format!("packages/{version}/{name}"), "size": size, "sha256": sha256}));
    }
    if packages.is_empty() {
        return Err(format!("no packages in {}", dir.display()));
    }
    packages.sort_by(|a, b| a["file"].as_str().cmp(&b["file"].as_str()));
    let mut notes = serde_json::Map::new();
    if let Some(dir) = o.opt("notes") {
        for e in std::fs::read_dir(dir).map_err(|e| format!("{dir}: {e}"))? {
            let p = e.map_err(|e| e.to_string())?.path();
            if p.extension().is_some_and(|x| x == "md")
                && let Some(lang) = p.file_stem().map(|s| s.to_string_lossy().to_string())
            {
                notes.insert(lang, Value::String(std::fs::read_to_string(&p).map_err(io(&p))?.trim().to_string()));
            }
        }
    }
    let published = match o.opt("published") {
        Some(p) => p.parse::<u64>().map_err(|_| "--published takes Unix seconds")?,
        None => std::env::var("SOURCE_DATE_EPOCH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)),
    };
    let mut m = json!({
        "schema": 1,
        "product": "nuclear",
        "channel": channel,
        "version": version,
        "published": published,
        "notes": notes,
        "packages": packages,
    });
    if let Some(min) = o.opt("min-version") {
        version_ok(min)?;
        m["min_version"] = Value::String(min.into());
    }
    let out = site.join("v1").join(format!("{channel}.json"));
    let text = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&out, text).map_err(io(&out))?;
    let _ = std::fs::remove_file(out.with_extension("json.minisig"));
    println!("update-release: wrote {} (unsigned until `sign`)", out.display());
    Ok(())
}

fn secret_key() -> Result<minisign::SecretKey, String> {
    let text = match (std::env::var("NUCLEAR_UPDATE_SIGNING_KEY"), std::env::var("NUCLEAR_UPDATE_SIGNING_KEY_FILE")) {
        (Ok(t), _) if !t.trim().is_empty() => t,
        (_, Ok(f)) => std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?,
        _ => return Err("set NUCLEAR_UPDATE_SIGNING_KEY (the secret key file's text) or NUCLEAR_UPDATE_SIGNING_KEY_FILE".into()),
    };
    let boxed = minisign::SecretKeyBox::from_string(&text).map_err(|e| format!("the signing key: {e}"))?;
    match std::env::var("NUCLEAR_UPDATE_SIGNING_PASSWORD") {
        Ok(password) if !password.is_empty() => boxed.into_secret_key(Some(password)).map_err(|e| format!("the signing key: {e}")),
        // A staging key stored without a password.
        _ => boxed.into_secret_key(Some(String::new())).map_err(|e| format!("the signing key (set NUCLEAR_UPDATE_SIGNING_PASSWORD): {e}")),
    }
}

fn sign(o: &Opts) -> Result<(), String> {
    let channel = o.get("channel")?;
    let path = PathBuf::from(o.get("site")?).join("v1").join(format!("{channel}.json"));
    let bytes = std::fs::read(&path).map_err(io(&path))?;
    let m: Value = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let version = m["version"].as_str().ok_or("the manifest has no version")?;
    if m["channel"].as_str() != Some(channel) {
        return Err("the manifest is for another channel".into());
    }
    let sk = secret_key()?;
    let comment = format!("nuclear-update channel={channel} version={version}");
    let sig = minisign::sign(None, &sk, std::io::Cursor::new(&bytes), Some(&comment), Some("Nuclear release manifest")).map_err(|e| e.to_string())?;
    let out = path.with_extension("json.minisig");
    std::fs::write(&out, sig.to_string()).map_err(io(&out))?;
    println!("update-release: signed {} ({comment})", path.display());
    Ok(())
}

fn verify(o: &Opts) -> Result<(), String> {
    let channel = o.get("channel")?;
    let site = PathBuf::from(o.get("site")?);
    let path = site.join("v1").join(format!("{channel}.json"));
    let bytes = std::fs::read(&path).map_err(io(&path))?;
    let sig_path = path.with_extension("json.minisig");
    let sig = std::fs::read_to_string(&sig_path).map_err(io(&sig_path))?;
    let pk = minisign::PublicKey::from_base64(o.get("public-key")?.trim()).map_err(|e| format!("--public-key: {e}"))?;
    let sig_box = minisign::SignatureBox::from_string(&sig).map_err(|e| e.to_string())?;
    minisign::verify(&pk, &sig_box, std::io::Cursor::new(&bytes), true, false, false).map_err(|e| format!("signature: {e}"))?;
    let comment = sig_box.trusted_comment().map_err(|e| e.to_string())?;
    let m: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let version = m["version"].as_str().unwrap_or_default();
    if comment != format!("nuclear-update channel={channel} version={version}") {
        return Err(format!("the trusted comment `{comment}` doesn't name {channel} {version}"));
    }
    for p in m["packages"].as_array().into_iter().flatten() {
        let file = p["file"].as_str().unwrap_or_default();
        let local = site.join("v1").join(file);
        let (size, hash) = digest(&local)?;
        if Some(size) != p["size"].as_u64() || Some(hash.as_str()) != p["sha256"].as_str() {
            return Err(format!("{file} doesn't match the manifest"));
        }
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&local).map_err(io(&local))?).map_err(|e| e.to_string())?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.to_string();
            if private_path(&name) {
                return Err(format!("{file} contains {name}, a debugging or development file"));
            }
            let mut content = Vec::new();
            entry.read_to_end(&mut content).map_err(|e| e.to_string())?;
            if let Some(marker) = holds_secret(&content) {
                return Err(format!("{file}: {name} contains key material (`{marker}`)"));
            }
        }
        println!("update-release: {file}: size, hash and contents check out");
    }
    println!("update-release: {} is signed by the given key for {channel} {version}", path.display());
    Ok(())
}

/// The local staging endpoint: static files from `SITE` on 127.0.0.1 only, GET with ranges.
fn serve(o: &Opts) -> Result<(), String> {
    use std::io::BufRead;
    let site = PathBuf::from(o.get("site")?).canonicalize().map_err(|e| format!("--site: {e}"))?;
    let port: u16 = o.opt("port").unwrap_or("8765").parse().map_err(|_| "bad --port")?;
    let mut cut: Option<u64> = o.opt("cut-after").map(|v| v.parse().map_err(|_| "bad --cut-after")).transpose()?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    println!("update-release: serving {} on http://127.0.0.1:{port}/ (staging only)", site.display());
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let mut reader = std::io::BufReader::new(match stream.try_clone() {
            Ok(s) => s,
            Err(_) => continue,
        });
        let mut request = String::new();
        if reader.read_line(&mut request).is_err() {
            continue;
        }
        let mut range: Option<u64> = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).map_or(true, |n| n == 0) || line.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("range")
            {
                range = v.trim().strip_prefix("bytes=").and_then(|r| r.trim_end_matches('-').parse().ok());
            }
        }
        let path = request.split_whitespace().nth(1).unwrap_or("/");
        let rel = path.trim_start_matches('/');
        let local = site.join(rel);
        let inside = !rel.split('/').any(|p| p == ".." || p.is_empty()) && local.canonicalize().is_ok_and(|p| p.starts_with(&site) && p.is_file());
        let body = if inside { std::fs::read(&local).ok() } else { None };
        let Some(body) = body else {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            println!("404 {path}");
            continue;
        };
        let start = range.filter(|r| *r < body.len() as u64).unwrap_or(0);
        let rest = body.get(start as usize..).unwrap_or_default();
        let status = if start > 0 { "206 Partial Content" } else { "200 OK" };
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nConnection: close\r\n{}\r\n",
            rest.len(),
            if start > 0 { format!("Content-Range: bytes {start}-{}/{}\r\n", body.len() - 1, body.len()) } else { String::new() }
        );
        let _ = stream.write_all(head.as_bytes());
        let send = match cut.filter(|_| rel.ends_with(".zip")) {
            Some(n) => {
                cut = None;
                println!("{status} {path} from {start}: cut after {n} bytes (--cut-after)");
                rest.get(..(n as usize).min(rest.len())).unwrap_or_default()
            }
            None => {
                println!("{status} {path} from {start}");
                rest
            }
        };
        let _ = stream.write_all(send);
        let _ = stream.flush();
    }
    Ok(())
}
