//! Self-update: fetch the channel's `latest.json` from GitHub Releases,
//! download and verify the zipped app, and swap it in for the running bundle.
//! Blocking I/O; the UI runs these on a background thread. Whether to update
//! is decided by `domain::update`.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::domain::update::{Channel, Manifest};

/// Where releases are published.
pub const REPO: &str = "wkkny/celer";

/// The fixed URL of a channel's manifest: stable is GitHub's "latest release"
/// (which skips prereleases), dev is the rolling `dev` prerelease.
pub fn manifest_url(channel: Channel) -> String {
    match channel {
        Channel::Stable => {
            format!("https://github.com/{REPO}/releases/latest/download/latest.json")
        }
        Channel::Dev => format!("https://github.com/{REPO}/releases/download/dev/latest.json"),
    }
}

/// Downloads and parses the channel's manifest.
pub fn fetch_manifest(channel: Channel) -> Result<Manifest, String> {
    let url = manifest_url(channel);
    let mut response = ureq::get(&url)
        .header("User-Agent", "Celer-updater")
        .call()
        .map_err(|e| format!("fetching manifest: {e}"))?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("reading manifest body: {e}"))?;
    serde_json::from_str(&body).map_err(|e| format!("parsing manifest: {e}"))
}

/// Downloads the zip into the data folder's `updates/`, checks its SHA-256
/// against the manifest, unpacks it, and returns the path of the unpacked
/// `Celer.app`, ready for `install`.
/// How far a download has got. Written by the download thread, read by the
/// UI to draw progress.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicU64,
    /// 0 until the server says how big the file is.
    total: AtomicU64,
}

impl Progress {
    /// 0..=1, or `None` while the size is unknown.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.done.load(Ordering::Relaxed) as f64 / total as f64).min(1.) as f32)
    }
}

/// Copies `reader` into `writer`, counting bytes into `progress`.
fn copy_counting(reader: &mut impl Read, writer: &mut impl Write, progress: &Progress) -> io::Result<()> {
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        writer.write_all(&buf[..n])?;
        progress.done.fetch_add(n as u64, Ordering::Relaxed);
    }
}

pub fn download(manifest: &Manifest, progress: &Progress) -> Result<PathBuf, String> {
    let updates = crate::storage::paths::data_dir().join("updates");
    if updates.exists() {
        fs::remove_dir_all(&updates).map_err(|e| format!("clearing updates dir: {e}"))?;
    }
    fs::create_dir_all(&updates).map_err(|e| format!("creating updates dir: {e}"))?;

    let zip_path = updates.join("Celer.zip");
    {
        let mut response = ureq::get(&manifest.url)
            .header("User-Agent", "Celer-updater")
            .call()
            .map_err(|e| format!("downloading update: {e}"))?;
        progress.total.store(response.body().content_length().unwrap_or(0), Ordering::Relaxed);
        let mut reader = response.body_mut().as_reader();
        let mut file =
            File::create(&zip_path).map_err(|e| format!("creating zip file: {e}"))?;
        copy_counting(&mut reader, &mut file, progress).map_err(|e| format!("writing zip: {e}"))?;
        file.flush().map_err(|e| format!("flushing zip: {e}"))?;
    }

    if let Err(e) = verify_sha256(&zip_path, &manifest.sha256) {
        let _ = fs::remove_file(&zip_path);
        return Err(e);
    }

    let status = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&zip_path)
        .arg(&updates)
        .status()
        .map_err(|e| format!("running ditto: {e}"))?;
    if !status.success() {
        return Err(format!("ditto unzip failed with {status}"));
    }

    let app = updates.join("Celer.app");
    if !app.is_dir() {
        return Err("unpacked update is missing Celer.app".into());
    }
    Ok(app)
}

/// Verify `path`'s contents against a hex SHA-256 (case-insensitive).
fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    let mut file = File::open(path).map_err(|e| format!("opening file for hash: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("reading file for hash: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(format!(
            "SHA-256 mismatch: expected {expected_hex}, got {actual}"
        ))
    }
}

/// The `.app` bundle the running binary lives in, or `None` when running
/// outside one (e.g. `cargo run`), in which case updates can't be installed.
pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    find_app_bundle(&exe)
}

/// Walk up from `exe` to an ancestor whose name ends in `.app` and that has
/// `Contents/MacOS`. Pure path walk aside from the directory check.
fn find_app_bundle(exe: &Path) -> Option<PathBuf> {
    for ancestor in exe.ancestors() {
        let name = ancestor.file_name()?.to_str()?;
        if !name.ends_with(".app") {
            continue;
        }
        if ancestor.join("Contents").join("MacOS").is_dir() {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

/// Replaces the running bundle with `staged` and relaunches it once this
/// process has quit. The caller quits the app right after this returns Ok.
pub fn install_and_relaunch(staged: &Path) -> Result<(), String> {
    let bundle = current_bundle().ok_or_else(|| {
        "not running from a .app bundle; can't install an update".to_string()
    })?;
    // Install over whatever the running bundle is called (an older name
    // included), so a rename of the app never breaks updating.
    let old = aside_path(&bundle);

    if old.exists() {
        fs::remove_dir_all(&old)
            .map_err(|e| format!("removing stale {}: {e}", old.display()))?;
    }

    fs::rename(&bundle, &old).map_err(|e| format!("moving current bundle aside: {e}"))?;

    let placed = match fs::rename(staged, &bundle) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc_exdev()) || is_cross_device(&e) => {
            let status = Command::new("/usr/bin/ditto")
                .arg(staged)
                .arg(&bundle)
                .status()
                .map_err(|e| format!("ditto install: {e}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("ditto install failed with {status}"))
            }
        }
        Err(e) => Err(format!("moving staged bundle into place: {e}")),
    };

    if let Err(err) = placed {
        let _ = fs::rename(&old, &bundle);
        return Err(err);
    }

    let _ = Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&bundle)
        .status();

    Command::new("/bin/sh")
        .arg("-c")
        // Wait for this process to exit first: while it runs, `open` would
        // just bring the old copy to the front instead of launching the new one.
        .arg("while /bin/kill -0 \"$2\" 2>/dev/null; do sleep 0.2; done; /usr/bin/open \"$0\"; rm -rf \"$1\"")
        .arg(&bundle)
        .arg(&old)
        .arg(std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("scheduling relaunch: {e}"))?;

    Ok(())
}

/// Where the running bundle is moved during an install: `<bundle>.old`.
fn aside_path(bundle: &Path) -> PathBuf {
    let mut name = bundle.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    bundle.with_file_name(name)
}

fn is_cross_device(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::CrossesDevices
}

/// `EXDEV` — rename across volumes. Hard-coded so we don't pull in `libc`.
fn libc_exdev() -> i32 {
    18
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn manifest_url_stable_and_dev() {
        assert_eq!(
            manifest_url(Channel::Stable),
            "https://github.com/wkkny/celer/releases/latest/download/latest.json"
        );
        assert_eq!(
            manifest_url(Channel::Dev),
            "https://github.com/wkkny/celer/releases/download/dev/latest.json"
        );
    }

    #[test]
    fn verify_sha256_match_mismatch_and_uppercase() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blob");
        {
            let mut f = File::create(&path).unwrap();
            f.write_all(b"hello").unwrap();
        }
        // echo -n hello | shasum -a 256
        let expected = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(verify_sha256(&path, expected).is_ok());
        assert!(verify_sha256(&path, &expected.to_uppercase()).is_ok());
        let err = verify_sha256(&path, "0000000000000000000000000000000000000000000000000000000000000000")
            .unwrap_err();
        assert!(err.contains("SHA-256 mismatch"));
    }

    #[test]
    fn aside_path_keeps_the_bundle_name() {
        assert_eq!(
            aside_path(Path::new("/Applications/Celer.app")),
            PathBuf::from("/Applications/Celer.app.old")
        );
        assert_eq!(
            aside_path(Path::new("/Applications/WPUI.app")),
            PathBuf::from("/Applications/WPUI.app.old")
        );
    }

    #[test]
    fn find_app_bundle_walks_to_dot_app() {
        let root = tempfile::tempdir().unwrap();
        let macos = root
            .path()
            .join("Celer.app")
            .join("Contents")
            .join("MacOS");
        fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("Celer");
        File::create(&exe).unwrap();

        assert_eq!(
            find_app_bundle(&exe),
            Some(root.path().join("Celer.app"))
        );

        // No Contents/MacOS → None.
        let bare = root.path().join("Other.app").join("MacOS").join("bin");
        fs::create_dir_all(bare.parent().unwrap()).unwrap();
        File::create(&bare).unwrap();
        assert_eq!(find_app_bundle(&bare), None);

        // cargo-style path with no .app ancestor.
        let cargo_exe = root.path().join("target").join("debug").join("celer");
        fs::create_dir_all(cargo_exe.parent().unwrap()).unwrap();
        File::create(&cargo_exe).unwrap();
        assert_eq!(find_app_bundle(&cargo_exe), None);
    }

    #[test]
    fn progress_counts_bytes_against_the_total() {
        let progress = Progress::default();
        assert_eq!(progress.fraction(), None);
        progress.total.store(4, Ordering::Relaxed);
        let mut out = Vec::new();
        copy_counting(&mut &b"ab"[..], &mut out, &progress).unwrap();
        assert_eq!(out, b"ab");
        assert_eq!(progress.fraction(), Some(0.5));
    }
}
