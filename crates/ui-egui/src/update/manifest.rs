//! Signed release metadata (docs/nuclear/updates.md): what the Nuclear update endpoint publishes,
//! how it is authenticated, and which package fits this computer.
//!
//! The endpoint is a plain HTTPS static host. For each release channel it serves
//! `v1/<channel>.json` (the manifest of the newest release on that channel) and
//! `v1/<channel>.json.minisig`, a minisign signature over the manifest's exact bytes made with the
//! release key, whose *trusted comment* (covered by the signature) repeats the product, channel and
//! version. The public half of that key is compiled into the app; the private half never leaves
//! the release machine. Packages are listed in the signed manifest with their size and SHA-256, so
//! a package is trusted because the signed manifest names its hash, never because a checksum file
//! sits next to it on the same server.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The manifest format this build reads.
pub const SCHEMA: u32 = 1;
/// The product a manifest must be for.
pub const PRODUCT: &str = "nuclear";
/// The channel builds follow unless Preferences says otherwise.
pub const DEFAULT_CHANNEL: &str = "stable";
/// Channels a user can choose.
pub const CHANNELS: [&str; 2] = ["stable", "beta"];
/// A manifest is a few KB; more is refused.
pub const MAX_MANIFEST: usize = 256 * 1024;
/// No package is larger than this.
pub const MAX_PACKAGE: u64 = 1 << 30;
/// Release notes per language are cut to this many bytes.
const MAX_NOTES: usize = 16 * 1024;

/// Where updates come from, fixed when the release is built (`NUCLEAR_UPDATE_URL`,
/// `NUCLEAR_UPDATE_PUBLIC_KEY`). A build without both never checks: it says updates aren't set
/// up, and never shows "up to date".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// The endpoint's base address, ending in `/`.
    pub base: String,
    /// The minisign public key (the base64 line of `nuclear-update.pub`).
    pub key: String,
}

impl Endpoint {
    /// The endpoint compiled into this build, if any.
    pub fn built_in() -> Option<Endpoint> {
        Endpoint::new(option_env!("NUCLEAR_UPDATE_URL")?, option_env!("NUCLEAR_UPDATE_PUBLIC_KEY")?)
    }

    /// An endpoint from its address and key: HTTPS, or plain HTTP to this computer only (the local
    /// staging server, docs/nuclear/updates.md), and a key that parses.
    pub fn new(base: &str, key: &str) -> Option<Endpoint> {
        let base = base.trim();
        let key = key.trim();
        if !endpoint_allowed(base) || minisign_verify::PublicKey::from_base64(key).is_err() {
            return None;
        }
        let base = if base.ends_with('/') { base.to_string() } else { format!("{base}/") };
        Some(Endpoint { base, key: key.to_string() })
    }

    /// The manifest of `channel`.
    pub fn manifest_url(&self, channel: &str) -> String {
        format!("{}v1/{channel}.json", self.base)
    }

    /// Its signature.
    pub fn signature_url(&self, channel: &str) -> String {
        format!("{}v1/{channel}.json.minisig", self.base)
    }

    /// A package's address: its manifest path under `v1/` of this endpoint, so downloads never
    /// leave the Nuclear endpoint.
    pub fn package_url(&self, package: &Package) -> String {
        format!("{}v1/{}", self.base, package.file)
    }
}

/// `https://…`, or `http://127.0.0.1…`/`http://localhost…` (a staging server on this computer).
pub fn endpoint_allowed(url: &str) -> bool {
    let rest = if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else if let Some(rest) = url.strip_prefix("http://") {
        let host = rest.split(['/', ':']).next().unwrap_or_default();
        if host != "127.0.0.1" && host != "localhost" {
            return false;
        }
        rest
    } else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    !host.is_empty() && !host.contains('@') && url.chars().all(|c| c.is_ascii_graphic())
}

/// One release package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    /// `windows`, `macos` or `linux` (`std::env::consts::OS`).
    pub os: String,
    /// `x86_64`, `aarch64` or `universal` (macOS, both).
    pub arch: String,
    /// Its path under the endpoint's `v1/` (`packages/0.27.0/nuclear-0.27.0-windows-x86_64.zip`).
    pub file: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// A release, as the signed manifest describes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub product: String,
    pub channel: String,
    pub version: String,
    /// When it was published (Unix seconds); a manifest older than one already seen is refused.
    pub published: u64,
    /// Short user-facing release notes (Markdown) by language (`en`, `pt-BR`, `ru`, …).
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    /// The oldest installed version that may update straight to this one (for example when
    /// settings or designs need a migration an older version can't take back). Older installs are
    /// told to update in steps.
    #[serde(default)]
    pub min_version: Option<String>,
    pub packages: Vec<Package>,
}

impl Manifest {
    /// The notes in `language` (`pt-BR` falls back to `pt`, then English).
    pub fn notes_for(&self, language: &str) -> &str {
        let base = language.split('-').next().unwrap_or(language);
        self.notes.get(language).or_else(|| self.notes.get(base)).or_else(|| self.notes.get("en")).map_or("", String::as_str)
    }

    /// The package for this operating system and processor: an exact match, else (macOS) the
    /// universal one.
    pub fn package_for(&self, os: &str, arch: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.os == os && p.arch == arch).or_else(|| self.packages.iter().find(|p| p.os == os && p.arch == "universal"))
    }
}

/// A version as Nuclear's builds spell it: `0.27.0`, `v0.28.0-beta.1`, `0.27.0-nightly.20261105.1`.
pub fn parse_version(v: &str) -> Option<semver::Version> {
    let v = v.trim();
    semver::Version::parse(v.strip_prefix('v').unwrap_or(v)).ok()
}

/// What an installed build counts as: a nightly is built after the release it is numbered from,
/// so it compares as that release; build metadata never counts.
pub fn comparable(v: &semver::Version) -> semver::Version {
    let mut v = v.clone();
    if v.pre.as_str().starts_with("nightly") {
        v.pre = semver::Prerelease::EMPTY;
    }
    v.build = semver::BuildMetadata::EMPTY;
    v
}

/// What a verified manifest means for the installed `current` version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// A newer release this computer can install.
    Newer,
    /// The installed version is the newest (or newer: never a downgrade).
    Current,
    /// Newer, but not installable here; the reason is for the user.
    Incompatible(Incompatible),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Incompatible {
    /// No package for this operating system and processor.
    NoPackage,
    /// Installed versions older than this must update in steps.
    TooOld(String),
}

/// Whether `manifest` offers an update to `current` on `os`/`arch`. Semantic-version order, so
/// `0.28.0-beta.2` > `0.28.0-beta.1` and `0.28.0` > `0.28.0-beta.2`; never an older version.
pub fn offer(manifest: &Manifest, current: &str, os: &str, arch: &str) -> Offer {
    let (Some(latest), Some(installed)) = (parse_version(&manifest.version), parse_version(current)) else { return Offer::Current };
    if latest <= comparable(&installed) {
        return Offer::Current;
    }
    if let Some(min) = manifest.min_version.as_deref().and_then(parse_version)
        && comparable(&installed) < min
    {
        return Offer::Incompatible(Incompatible::TooOld(min.to_string()));
    }
    if manifest.package_for(os, arch).is_none() {
        return Offer::Incompatible(Incompatible::NoPackage);
    }
    Offer::Newer
}

/// The trusted comment a release signature carries: `nuclear-update channel=<c> version=<v>`.
pub fn trusted_comment(channel: &str, version: &str) -> String {
    format!("{PRODUCT}-update channel={channel} version={version}")
}

/// Authenticate and read a manifest: `bytes` must be signed by `key` (`signature` is the
/// `.minisig` file), the signature's trusted comment must name this product, `channel` and the
/// manifest's own version, and the manifest must be well formed. Anything else is refused.
pub fn verify(bytes: &[u8], signature: &str, key: &str, channel: &str) -> Result<Manifest, String> {
    if bytes.len() > MAX_MANIFEST {
        return Err("the release information is too large".into());
    }
    let key = minisign_verify::PublicKey::from_base64(key.trim()).map_err(|e| format!("the update key in this build is invalid: {e}"))?;
    let sig = minisign_verify::Signature::decode(signature).map_err(|e| format!("the release signature is unreadable: {e}"))?;
    key.verify(bytes, &sig, false).map_err(|_| "the release information isn't signed by Nuclear's release key".to_string())?;
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|e| format!("the release information is malformed: {e}"))?;
    let comment = sig.trusted_comment();
    let words: Vec<&str> = comment.split_whitespace().collect();
    let want = trusted_comment(channel, &manifest.version);
    if want.split_whitespace().any(|w| !words.contains(&w)) {
        return Err(format!("the release signature is for `{}`, not {want}", comment.chars().take(120).collect::<String>()));
    }
    check(&manifest, channel)?;
    Ok(clean(manifest))
}

/// The manifest's own rules, after its signature.
fn check(m: &Manifest, channel: &str) -> Result<(), String> {
    if m.schema != SCHEMA {
        return Err(format!("the release information has format {} (this version reads {SCHEMA})", m.schema));
    }
    if m.product != PRODUCT {
        return Err("the release information is for another product".into());
    }
    if m.channel != channel {
        return Err(format!("the release information is for the {} channel, not {channel}", m.channel.chars().take(20).collect::<String>()));
    }
    let version = parse_version(&m.version).ok_or("the release version isn't a version")?;
    if channel == "stable" && !version.pre.is_empty() {
        return Err("the stable channel offered a prerelease".into());
    }
    if m.min_version.as_deref().is_some_and(|v| parse_version(v).is_none()) {
        return Err("the release's minimum version isn't a version".into());
    }
    if m.packages.is_empty() || m.packages.len() > 32 {
        return Err("the release lists no packages".into());
    }
    for p in &m.packages {
        let name_ok = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        if !name_ok(&p.os, 16) || !name_ok(&p.arch, 16) {
            return Err("a package names an unknown system".into());
        }
        if !safe_relative(&p.file) {
            return Err(format!("a package path is not allowed: {}", p.file.chars().take(80).collect::<String>()));
        }
        if p.size == 0 || p.size > MAX_PACKAGE {
            return Err("a package has an impossible size".into());
        }
        if p.sha256.len() != 64 || !p.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("a package has no valid SHA-256".into());
        }
    }
    Ok(())
}

/// A path under the endpoint: plain names separated by `/`, no `..`, no scheme, no leading `/`.
pub fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 200
        && !path.starts_with('/')
        && path.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
        })
}

/// Bounded notes, lowercase hashes.
fn clean(mut m: Manifest) -> Manifest {
    m.notes = m
        .notes
        .into_iter()
        .take(64)
        .filter(|(lang, _)| lang.len() <= 16)
        .map(|(lang, mut text)| {
            if text.len() > MAX_NOTES {
                let mut cut = MAX_NOTES;
                while !text.is_char_boundary(cut) {
                    cut -= 1;
                }
                text.truncate(cut);
                text.push('…');
            }
            (lang, text)
        })
        .collect();
    for p in &mut m.packages {
        p.sha256 = p.sha256.to_ascii_lowercase();
    }
    m
}

/// This computer, as packages name it.
pub fn platform() -> (&'static str, &'static str) {
    (std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(version: &str) -> Manifest {
        Manifest {
            schema: SCHEMA,
            product: PRODUCT.into(),
            channel: "stable".into(),
            version: version.into(),
            published: 1_800_000_000,
            notes: [("en".to_string(), "Faster fillets".to_string()), ("pt-BR".to_string(), "Arredondamentos mais rápidos".to_string())].into(),
            min_version: None,
            packages: vec![
                Package { os: "windows".into(), arch: "x86_64".into(), file: "packages/1/w.zip".into(), size: 10, sha256: "a".repeat(64) },
                Package { os: "macos".into(), arch: "universal".into(), file: "packages/1/m.zip".into(), size: 10, sha256: "b".repeat(64) },
            ],
        }
    }

    #[test]
    fn versions_order_prereleases_and_never_offer_a_downgrade() {
        let m = |v: &str| manifest(v);
        assert_eq!(offer(&m("0.27.0"), "0.26.1", "windows", "x86_64"), Offer::Newer);
        assert_eq!(offer(&m("0.27.0"), "0.27.0", "windows", "x86_64"), Offer::Current);
        assert_eq!(offer(&m("0.26.0"), "0.27.0", "windows", "x86_64"), Offer::Current, "never a downgrade");
        assert_eq!(offer(&m("0.28.0-beta.2"), "0.28.0-beta.1", "windows", "x86_64"), Offer::Newer);
        assert_eq!(offer(&m("0.28.0"), "0.28.0-beta.2", "windows", "x86_64"), Offer::Newer, "a release follows its betas");
        assert_eq!(offer(&m("0.28.0-beta.1"), "0.28.0", "windows", "x86_64"), Offer::Current);
        assert_eq!(offer(&m("0.27.0"), "0.27.0-nightly.20261105.1", "windows", "x86_64"), Offer::Current, "a nightly counts as its release");
        assert_eq!(offer(&m("0.27.0"), "v0.26.9+build.7", "windows", "x86_64"), Offer::Newer);
        assert_eq!(offer(&m("0.27.0"), "0.26.1", "macos", "aarch64"), Offer::Newer, "the universal package fits");
        assert_eq!(offer(&m("0.27.0"), "0.26.1", "linux", "x86_64"), Offer::Incompatible(Incompatible::NoPackage));
        let mut stepped = m("0.30.0");
        stepped.min_version = Some("0.28.0".into());
        assert_eq!(offer(&stepped, "0.27.5", "windows", "x86_64"), Offer::Incompatible(Incompatible::TooOld("0.28.0".into())));
        assert_eq!(offer(&stepped, "0.29.0", "windows", "x86_64"), Offer::Newer);
        assert_eq!(offer(&m("not a version"), "0.26.1", "windows", "x86_64"), Offer::Current);
    }

    #[test]
    fn notes_fall_back_to_english() {
        let m = manifest("0.27.0");
        assert_eq!(m.notes_for("pt-BR"), "Arredondamentos mais rápidos");
        assert_eq!(m.notes_for("ru"), "Faster fillets");
    }

    #[test]
    fn endpoints_are_https_or_this_computer() {
        let keys = crate::update::tests::Keys::new();
        let key = keys.public.as_str();
        assert!(Endpoint::new("https://updates.example.org/nuclear", key).is_some_and(|e| e.base == "https://updates.example.org/nuclear/"));
        assert!(Endpoint::new("http://127.0.0.1:8765/", key).is_some());
        assert!(Endpoint::new("http://localhost:8765", key).is_some());
        for bad in ["http://updates.example.org/", "http://127.0.0.1.evil.example/", "ftp://x/", "https://", "https://user@host/", "https://a b/"] {
            assert!(Endpoint::new(bad, key).is_none(), "{bad}");
        }
        assert!(Endpoint::new("https://updates.example.org/", "not a key").is_none());
        let e = Endpoint::new("https://u.example/n/", key).unwrap();
        assert_eq!(e.manifest_url("stable"), "https://u.example/n/v1/stable.json");
        assert_eq!(e.signature_url("beta"), "https://u.example/n/v1/beta.json.minisig");
    }

    #[test]
    fn package_paths_stay_under_the_endpoint() {
        assert!(safe_relative("packages/0.27.0/nuclear-0.27.0-windows-x86_64.zip"));
        for bad in ["", "/etc/passwd", "../x.zip", "packages/../../x", "https://evil.example/x.zip", "a//b", "a/./b", "a\\b"] {
            assert!(!safe_relative(bad), "{bad}");
        }
    }
}
