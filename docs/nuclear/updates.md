# Updates

How Nuclear finds, downloads and installs a new version, and how a release is published. The code
is `crates/ui-egui/src/update.rs` (status, panel, flow), `update/manifest.rs` (signed release
information), `update/stage.rs` (download, verify, unpack), `update/apply.rs` (the helper: swap,
health check, rollback) and `update/session.rs` (designs kept across the restart). The release
side is `cargo xtask update-release` (`xtask/src/update_release.rs`).

## What the user sees

The installed version is always in the top-right corner of the application bar, with a status
mark beside it. The mark always comes with words (tooltip, panel, screen reader name), never colour
alone, and the chip is a button reachable with the keyboard (Tab, then Enter or Space).

| Status | Mark | Words |
|---|---|---|
| Up to date (the last check succeeded, within the last eight days, and found nothing newer) | green check | "You're up to date." and the time of the last successful check |
| Update available | amber triangle | "Update available." A click opens the panel |
| Update known, but the last check failed | amber triangle | "Update available. Downloading it needs an internet connection." |
| Checking or updating | spinner | "Checking for updates…" / "Updating…" |
| Offline, server down, or an answer that didn't verify | neutral circle with a slash | why, and that Nuclear tries again later |
| Never checked | neutral circle with a dash | "Not checked yet." |
| A build without an update endpoint | neutral circle with a dash | "Updates aren't set up in this build…" |

A failed check never shows the checkmark. A newer release is announced once in the status line,
not again for the same version. On a narrow window the chip shows only the mark; the version stays
in the tooltip and the screen-reader name. At 200 % scaling the chip and the Help, Settings and
Assistant buttons keep their places (`toolbar::update_status_reserves_controls_*` test).

The panel (click the chip, or Help ▸ Check for Updates…) shows the installed and available
versions, the download size, the release notes (simple Markdown; links show as text and open
nothing), Check for Updates, and one primary action, **Update and Restart**.

Preferences ▸ General ▸ Updates: check automatically (on by default), how often (every 6 hours,
daily, weekly), the channel (stable or beta) and Check now.

## Checks

- The first check runs on a worker thread a few seconds after start; opening Nuclear never waits
  for the network and never needs it.
- Later checks follow the interval. A failed check backs off (5 min, 15 min, 45 min … at most 4 h,
  never later than the interval). `NUCLEAR_UPDATE_CHECK=0` turns checking off (automation).
- A check downloads two small files from the Nuclear endpoint, `v1/<channel>.json` and its
  signature, with a 15 s limit. It sends no identifier, no system information beyond a fixed
  `Nuclear-update` user agent, and nothing about the user's designs.
- The last verified manifest and its signature are kept with the preferences and verified again
  at every start, so a known update survives going offline, and a manifest made for another key
  is forgotten.
- Nothing is downloaded or installed until the user chooses Update and Restart.

## Security model

- **Signed metadata.** Every channel's manifest is signed with a minisign (Ed25519) key. The
  signature's trusted comment, which the signature covers, repeats `nuclear-update channel=<c>
  version=<v>`; the app refuses a manifest signed for another channel or version, for another
  product, with an unknown schema, or with a package path that leaves the endpoint.
- **Packages are trusted through the signed manifest.** Each package entry lists its size and
  SHA-256. The app downloads the package, stops reading past the signed size, and checks size and
  hash before unpacking. A checksum file next to the package is never used.
- **Replay and downgrade.** The app remembers the newest `published` time it has seen on a
  channel and refuses an older manifest. It only offers a version that is newer than the installed
  one (semantic versioning: `0.28.0-beta.2 < 0.28.0`; a nightly counts as its release), never a
  downgrade. `min_version` stops an update that can't be applied directly over an old version.
- **Transport.** HTTPS only, with the operating system's certificate store. The one exception is
  plain HTTP to `127.0.0.1`/`localhost`, for the local staging endpoint below. The endpoint and
  its public key are fixed when the release is built (`NUCLEAR_UPDATE_URL`,
  `NUCLEAR_UPDATE_PUBLIC_KEY`); a user can't redirect updates through settings.
- **No credentials in the app.** The app contains only the public key. It needs no GitHub
  account, token or private repository.
- **Unpacking.** Paths must stay inside the destination (no `..`, no absolute paths, no links),
  sizes and file counts are bounded, and the package must contain the program.

## Update and Restart, step by step

1. **Download** to the updates folder (`<data dir>/updates/downloads/<version>/…part`). An
   interrupted download keeps the part and continues later with a range request. The user can keep
   working and can cancel.
2. **Verify** size and SHA-256 against the signed manifest; a mismatch deletes the download.
3. **Unpack** and **stage** beside the installation (`<install>/.nuclear-update/incoming-<v>`, the
   same file system, so the swap is a rename). Nothing in the installation has changed yet.
4. **Finish work in progress.** A save, a file load or a feature rebuild still running is waited
   for; an open feature dialog is cancelled (its edit isn't part of the design yet).
5. **Protect the designs.** Every open design with unsaved changes gets a recovery checkpoint,
   written now and read back to check it opens. These are local recovery snapshots in the app-data
   folder: no project file is written, no version is made, nothing is uploaded. If any checkpoint
   fails, the update stops and Nuclear stays open. The open tabs are written to
   `updates/session.json`.
6. **Hand over.** Nuclear copies itself to `updates/helper/` and starts that copy with
   `--nuclear-apply-update <plan.json>`, then closes normally (its own close path, so nothing is
   killed mid-write).
7. **Apply** (the helper, no window): wait until no Nuclear instance holds its lock in
   `updates/instances/`, keep a copy of the settings files (`app.ron`, `graphics.json`), then for
   each top-level entry of the package move the old one to `.nuclear-update/previous/` and the new
   one into place, recording every step in `.nuclear-update/journal.json` first. Files the package
   doesn't contain (the user's designs in a portable folder, `portable` data) are never touched.
   A locked file is retried with back-off.
8. **Restart and health check.** The helper starts the new version with `NUCLEAR_UPDATE_HEALTH`
   set; the new version reports `ok <version>` once its window is up. Then the old files are
   deleted.
9. **Restore the session.** The new version reopens the designs, unsaved changes from their
   checkpoints (still unsaved, at their original path), the others from their files, and says the
   update succeeded.

Cancelling is possible until Nuclear closes (steps 1–4). From step 6 on the panel says the
install can't be interrupted.

## Failure handling

| What happens | Result |
|---|---|
| No network, timeout, server error | the check is marked failed (neutral mark), retried with back-off |
| Interrupted download | nothing changed; continues where it stopped next time |
| Corrupt or oversized package, wrong hash | refused, download deleted, nothing changed |
| Unsigned manifest, wrong key, wrong channel/version, replayed manifest | refused |
| Low disk space, no permission, locked file while staging | refused with the reason, nothing changed |
| Other Nuclear windows open | Update and Restart says to close them first |
| A design can't be protected | the update stops, Nuclear stays open |
| A file can't be replaced while swapping | everything already swapped is moved back, the old version is started |
| The new version exits or doesn't report healthy within 120 s | rolled back, settings files restored, the previous version started, and it tells the user why |
| Power loss or a killed helper mid-swap | the journal is settled at the next start: the previous version undoes the swap, the new version (if the swap completed) commits it |
| The same update fails twice | not tried again automatically (the user can still choose it) |
| Two helpers at once | the second exits (`updates/apply.lock`) |

**Migrations and rollback.** An update never migrates designs on install. A newer version may
write settings in a newer form; a rollback puts back the copy taken before the new version ran.
Designs saved by the new version while it was running are subject to the usual format rules
(`docs/compatibility.md`); a rollback only happens when the new version failed to start, so it
had no chance to save one.

## Install types

| Install | Updated how |
|---|---|
| Windows portable folder (current CI artifact) or per-user folder | in place, no permission prompt |
| Windows under Program Files (a future installer) | the helper alone runs elevated (UAC prompt via `Start-Process -Verb RunAs`); Nuclear itself never does |
| macOS `Nuclear.app` in a folder the user can write (`/Applications` for an admin user) | the bundle is swapped as one entry |
| macOS bundle in a read-only place, Linux under `/usr`/`/opt`, Flatpak, Snap | not updated in-app; the panel says why |

Settings live in the per-user settings folder and are never inside the package, so an update
never overwrites them. Recovery checkpoints and the updates folder live in the per-user data
folder.

**Why not an existing updater framework?** Velopack and Squirrel need their own installer
format and .NET-style package layout on Windows, and the macOS side would still need Sparkle; the
Tauri updater needs Tauri. Nuclear ships a plain folder and an `.app`, so the updater is about 2 500
lines of Rust built on audited pieces: minisign signatures (`minisign-verify`), SHA-256 (`sha2`),
`zip`, and `ureq` with rustls. The release key format is the standard minisign one, so releases
can also be checked with the `minisign` command-line tool.

## Publishing a release

Everything the endpoint serves is static. One site folder:

```text
site/v1/stable.json                                       manifest of the newest stable release
site/v1/stable.json.minisig                               its signature
site/v1/packages/<v>/nuclear-<v>-windows-x86_64.zip        packages
site/v1/packages/<v>/nuclear-<v>-macos-universal.zip
```

1. **Once:** make the release key on an offline machine and keep the secret half in a password
   manager or hardware-backed secret store, never in the repository or in the app:
   ```sh
   NUCLEAR_UPDATE_SIGNING_PASSWORD=… cargo xtask update-release keygen --out ~/nuclear-release-key
   ```
   It prints the public key line. Put it, and the endpoint URL, in the build environment.
2. **Build** each platform with the same environment so the app checks the right place:
   ```sh
   SOLIDCRAFT_VERSION=0.27.0 \
   NUCLEAR_UPDATE_URL=https://updates.<your-domain>/nuclear/ \
   NUCLEAR_UPDATE_PUBLIC_KEY=<public key line> \
   SOURCE_DATE_EPOCH=$(git log -1 --format=%ct) \
   cargo build --release -p solidcraft -p solidcraft-cli
   ```
   Then put the program in a folder as it should be installed (`nuclear.exe`, `nuclear-cli.exe` and
   the licence files; or `Nuclear.app`). Debug symbols stay out of it (`.pdb`, `.dSYM` are kept
   privately, never published).
3. **Package** each folder (deterministic zip: sorted entries, fixed timestamps; debug files and
   anything that looks like a key are refused):
   ```sh
   cargo xtask update-release package --version 0.27.0 --os windows --arch x86_64 --input dist/windows --site site
   ```
4. **Manifest** with release notes from `notes/<lang>.md` (`en.md`, `pt-BR.md`, `ru.md`, …):
   ```sh
   cargo xtask update-release manifest --version 0.27.0 --channel stable --site site --notes notes
   ```
   A prerelease (`0.28.0-beta.1`) goes to `--channel beta` only.
5. **Sign** (the secret key from the environment, never a file in the repository):
   ```sh
   NUCLEAR_UPDATE_SIGNING_KEY_FILE=~/nuclear-release-key/nuclear-update.key \
   NUCLEAR_UPDATE_SIGNING_PASSWORD=… \
   cargo xtask update-release sign --channel stable --site site
   ```
6. **Verify** before uploading (signature, every package's size and hash, no debug files or key
   material inside):
   ```sh
   cargo xtask update-release verify --channel stable --site site --public-key <public key line>
   ```
7. **Upload** `site/` to the HTTPS host: packages first, then the signature, then the manifest
   (so a client never sees a manifest whose package isn't there yet). Serve `.json` with
   `Cache-Control: max-age=300` or less.

**In GitHub Actions.** `nuclear.yml` builds with the `NUCLEAR_UPDATE_URL`,
`NUCLEAR_UPDATE_PUBLIC_KEY` and `NUCLEAR_DOCS_URL` repository variables (empty until set) and with
`--remap-path-prefix`, so runner paths aren't in the programs. `nuclear-update-release.yml`
(started by hand with a CI run id, the version and the channel) packages that run's Windows and
macOS artifacts, writes and signs the manifest with the `NUCLEAR_UPDATE_SIGNING_KEY` and
`NUCLEAR_UPDATE_SIGNING_PASSWORD` secrets, verifies it, keeps the site as an artifact, and uploads
it. Release notes go in `release-notes/<version>/<lang>.md`.

The built-in upload is a Cloudflare R2 bucket (S3-compatible, no egress fees, no per-file limit
that a 400 MB macOS package would hit; GitHub Pages can't hold files over 100 MB). It needs the
variables `NUCLEAR_R2_ACCOUNT_ID` and `NUCLEAR_R2_BUCKET` and the secrets
`NUCLEAR_R2_ACCESS_KEY_ID` and `NUCLEAR_R2_SECRET_ACCESS_KEY` (an R2 API token with Object Read &
Write on that bucket only). `NUCLEAR_UPDATE_URL` is then the bucket's public address, its
`https://pub-….r2.dev/` URL or a custom domain attached to it. Any other host works through a
`NUCLEAR_UPDATE_UPLOAD` secret holding the upload command. After uploading, the workflow fetches
the manifest back from `NUCLEAR_UPDATE_URL`.

A release is two runs: **Nuclear CI** started by hand with a `version` (it becomes
`SOLIDCRAFT_VERSION`, so the builds report it), then **Nuclear update release** with that run's id
and the same version. Builds made before the variables were set don't know the endpoint and can't
update themselves; the first release with updates must be installed by hand once.

**In GitLab CI** (`.gitlab-ci.yml`, the project's home now). The same steps in one pipeline:
`tests` (Linux), `windows` (GitLab's hosted Windows runner), `macos` (only when a macOS runner is
available: set the CI/CD variable `NUCLEAR_MACOS_RUNNER` to its tag; GitLab's hosted Mac runners
need a paid plan, a Mac of your own with `gitlab-runner` works on the free plan), then the manual
`update-release` job and `publish-update`. The variables have the same names as above, set under
Settings ▸ CI/CD ▸ Variables, the four secret ones masked and protected. A release is one
pipeline: Build ▸ Pipelines ▸ Run pipeline on the default branch with `NUCLEAR_VERSION` (and
`NUCLEAR_CHANNEL`, default `stable`), then press play on `update-release` when the builds are
green. Without a macOS build the release publishes Windows only.

The endpoint URL is fixed inside every build that has it, so pick it once. Moving to another host
later means publishing to both until the installed versions have updated.

Rotating the key: ship a release built with the new public key, signed with the old key; once
users have it, sign with the new key only.

## Local staging, end to end

This is a test setup on one computer, not a production deployment.

```sh
cargo xtask update-release keygen --out /tmp/nuclear-staging-key --unencrypted
KEY=$(cat /tmp/nuclear-staging-key/nuclear-update.pub | tail -1)
URL=http://127.0.0.1:8765/
# "Old" build, installed in a folder of its own:
SOLIDCRAFT_VERSION=0.27.0 NUCLEAR_UPDATE_URL=$URL NUCLEAR_UPDATE_PUBLIC_KEY=$KEY cargo build --release -p solidcraft
# "New" build, packaged into the site:
SOLIDCRAFT_VERSION=0.27.1 NUCLEAR_UPDATE_URL=$URL NUCLEAR_UPDATE_PUBLIC_KEY=$KEY cargo build --release -p solidcraft
cargo xtask update-release package  --version 0.27.1 --os linux --arch x86_64 --input <folder with the new build> --site /tmp/site
cargo xtask update-release manifest --version 0.27.1 --channel stable --site /tmp/site
NUCLEAR_UPDATE_SIGNING_KEY_FILE=/tmp/nuclear-staging-key/nuclear-update.key cargo xtask update-release sign --channel stable --site /tmp/site
cargo xtask update-release serve --site /tmp/site --port 8765     # add --cut-after 100000 to test an interrupted download
```

Start the old build: the chip turns amber, the panel offers 0.27.1, Update and Restart replaces the
folder's files and the window comes back as 0.27.1 with the same designs open. `NUCLEAR_UPDATE_DIR`
puts the updates folder elsewhere for a test.

## Production checklist (not done in the repository)

These need accounts or secrets only the owner has; the code is ready for them.

- **A domain and an HTTPS static host** controlled by Nuclear, for example
  `https://updates.<domain>/nuclear/` on any object store or CDN (Cloudflare R2/Pages, S3 +
  CloudFront, Bunny, a VPS with Caddy). Requirements: HTTPS with a public certificate, range
  requests, and no redirects to another scheme.
- **The release signing key** (step 1 above), generated by the owner and stored offline / in the
  CI secret store as `NUCLEAR_UPDATE_SIGNING_KEY` and `NUCLEAR_UPDATE_SIGNING_PASSWORD`.
- **Build settings** in the release workflow: `NUCLEAR_UPDATE_URL`, `NUCLEAR_UPDATE_PUBLIC_KEY`,
  `SOLIDCRAFT_VERSION`, and optionally `NUCLEAR_DOCS_URL` (a Nuclear documentation site; without it
  Help has no Documentation item). These are public values, not secrets.
- **Upload credentials** for the host, as CI secrets.
- **Code signing (recommended, separate from update signing):** a Windows Authenticode
  certificate (stops SmartScreen warnings) and an Apple Developer ID with notarization (Gatekeeper
  blocks unsigned apps downloaded from the internet, and a swapped unsigned `.app` may be
  quarantined). Updates are authenticated by the minisign signature either way.

A build made without `NUCLEAR_UPDATE_URL`/`NUCLEAR_UPDATE_PUBLIC_KEY` (every build until then,
including the CI artifacts) shows "Updates aren't set up in this build" and never a checkmark.

## What is and isn't protected

The release packages contain the compiled program, its licences and nothing else: no source,
source maps, debug symbols, `.git`, keys or build paths (the package and verify steps refuse them).
Compiled code can still be disassembled; this setup doesn't claim to prevent reverse
engineering, only that nothing beyond the program is shipped. The app's About window shows the
version, the commit it was built from and the build date as plain text, with no link to a
repository.

## Licences

Nuclear is a modified SolidCraft, licensed MIT OR Apache-2.0 like it. Releases must keep
`LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` and `THIRD-PARTY-LICENSES.txt` (the app also embeds them:
Help ▸ About ▸ Licences). The update code adds no new licence family: `minisign-verify` (MIT),
`sha2`, `zip`, `semver`, `ureq` and `rustls` (MIT and/or Apache-2.0) were already dependencies; the
release tool adds `minisign` (MIT) to `xtask` only, which isn't shipped. `cargo xtask licences
--check` lists every shipped crate. Audit of the current list (THIRD-PARTY-LICENSES.txt): MIT
and/or Apache-2.0 (the large majority), Zlib, Unicode-3.0, ISC, BSD-2/3-Clause, BSL-1.0,
Unlicense, 0BSD and CDLA-Permissive-2.0, all permissive. Three crates offer a GPL-family licence
only as one *option* of a dual or triple licence (`r-efi`: MIT OR Apache-2.0 OR LGPL-2.1+;
`self_cell`: Apache-2.0 OR GPL-2.0); Nuclear uses them under MIT/Apache-2.0, so no copyleft term
applies. No conflict with distributing Nuclear as a closed binary was found; the notices above
must ship with every release. Fonts and icons carry their own licences, listed in ATTRIBUTION.md.
