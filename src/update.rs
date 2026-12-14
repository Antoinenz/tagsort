//! Built-in updater. Checks the latest GitHub release, downloads the build for
//! this platform, checks it against a signed list of SHA-256 sums, installs it
//! and restarts the app.
//!
//! Every release carries `SHA256SUMS` and `SHA256SUMS.sig`: an Ed25519
//! signature made in CI with the private key held in the repo's
//! `TAGSORT_SIGNING_KEY` secret. The matching public key is built in below, so
//! a tampered download, or a tampered release, is refused.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

pub const REPO: &str = "Antoinenz/tagsort";
pub const RELEASES_PAGE: &str = "https://github.com/Antoinenz/tagsort/releases/latest";

const PUBLIC_KEY: [u8; 32] = [
    0xd6, 0x26, 0x89, 0xd6, 0xdb, 0xd8, 0x4c, 0x32, 0xf7, 0x8f, 0x84, 0x96, 0x71, 0xcd, 0x74, 0xa0,
    0x9a, 0x9f, 0x1a, 0x98, 0x80, 0x55, 0x4e, 0xf3, 0x6f, 0xb9, 0x9a, 0x6c, 0x46, 0x40, 0xce, 0x9a,
];

/// Sets up TLS for the updater: rustls with ring (pure Rust, builds everywhere
/// without a C toolchain). ring lacks post-quantum key exchange, hence the
/// deprecation; downloads are trusted through the release signature, not TLS alone.
#[allow(deprecated)]
pub fn init_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    assets: Vec<(String, String)>,
}

impl Release {
    fn asset_url(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, u)| u.as_str())
    }
}

fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split(['.', '-', '+']);
    Some((
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    ))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    ureq::get(url)
        .header("User-Agent", concat!("tagsort/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| format!("Could not reach GitHub: {e}"))
}

/// The latest release, if it is newer than this build.
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let v: serde_json::Value = serde_json::from_reader(get(&url)?.into_body().into_reader())
        .map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
    let tag = v["tag_name"].as_str().unwrap_or_default();
    if !is_newer(tag, current_version()) {
        return Ok(None);
    }
    let assets = v["assets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some((
                        x["name"].as_str()?.to_string(),
                        x["browser_download_url"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(Release {
        version: tag.trim_start_matches('v').to_string(),
        notes: v["body"].as_str().unwrap_or_default().trim().to_string(),
        page: v["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
        assets,
    }))
}

// ------------------------------------------------------------ how to install

/// How this copy of the app can be updated.
#[derive(Clone, Debug)]
pub enum Method {
    /// Replace the Tagsort.app bundle at this path.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MacBundle(PathBuf),
    /// Run the newer Windows installer silently.
    #[cfg_attr(not(windows), allow(dead_code))]
    WindowsInstaller,
    /// Swap the executable in place (portable Windows zip, Linux tarball).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    ReplaceExe,
    /// Cannot update itself: the reason, and the user downloads by hand.
    Manual(String),
}

impl Method {
    pub fn automatic(&self) -> bool {
        !matches!(self, Method::Manual(_))
    }
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".tagsort-write-test-{}", std::process::id()));
    let ok = fs::File::create(&probe).is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

pub fn method() -> Method {
    if cfg!(debug_assertions) {
        return Method::Manual("This is a development build.".into());
    }
    let Ok(exe) = std::env::current_exe() else {
        return Method::Manual("Cannot find where Tagsort is installed.".into());
    };
    let exe = exe.canonicalize().unwrap_or(exe);
    platform_method(&exe)
}

#[cfg(target_os = "macos")]
fn platform_method(exe: &Path) -> Method {
    let bundle = exe.ancestors().nth(3).map(Path::to_path_buf);
    let Some(bundle) = bundle.filter(|b| b.extension().is_some_and(|e| e == "app")) else {
        return Method::Manual("Tagsort is not running from an app bundle.".into());
    };
    if bundle.to_string_lossy().contains("/AppTranslocation/") {
        return Method::Manual(
            "Move Tagsort to your Applications folder first, then update from there.".into(),
        );
    }
    match bundle.parent() {
        Some(parent) if writable(parent) => Method::MacBundle(bundle),
        _ => Method::Manual("Tagsort's folder cannot be written to.".into()),
    }
}

#[cfg(windows)]
fn platform_method(exe: &Path) -> Method {
    let dir = exe.parent().unwrap_or(Path::new("."));
    if dir.join("unins000.exe").exists() {
        Method::WindowsInstaller
    } else if writable(dir) {
        Method::ReplaceExe
    } else {
        Method::Manual("Tagsort's folder cannot be written to.".into())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn platform_method(exe: &Path) -> Method {
    if exe.starts_with("/usr") {
        return Method::Manual(
            "Tagsort was installed as a package: install the new .deb from the release page."
                .into(),
        );
    }
    match exe.parent() {
        Some(dir) if writable(dir) => Method::ReplaceExe,
        _ => Method::Manual("Tagsort's folder cannot be written to.".into()),
    }
}

/// The release file this platform and install method needs.
fn asset_name(method: &Method) -> Option<String> {
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    match method {
        Method::MacBundle(_) => Some("Tagsort-macos-universal.zip".into()),
        Method::WindowsInstaller => Some(format!("tagsort-setup-windows-{arch}.exe")),
        Method::ReplaceExe if cfg!(windows) => Some(format!("tagsort-windows-{arch}.zip")),
        Method::ReplaceExe => Some(format!("tagsort-linux-{arch}.tar.gz")),
        Method::Manual(_) => None,
    }
}

// ------------------------------------------------------------ verification

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks the signature of a SHA256SUMS file and returns the sum listed for `name`.
fn verified_sum(sums: &[u8], sig: &[u8], name: &str) -> Result<String, String> {
    let key = VerifyingKey::from_bytes(&PUBLIC_KEY).map_err(|e| e.to_string())?;
    let sig: [u8; 64] = sig
        .try_into()
        .map_err(|_| "The release signature is malformed.".to_string())?;
    key.verify(sums, &Signature::from_bytes(&sig))
        .map_err(|_| "The release signature does not match: update refused.".to_string())?;
    String::from_utf8_lossy(sums)
        .lines()
        .find_map(|l| {
            let (hash, file) = l.split_once(char::is_whitespace)?;
            (file.trim().trim_start_matches('*') == name).then(|| hash.to_lowercase())
        })
        .ok_or_else(|| format!("{name} is not listed in the release's checksums."))
}

fn fetch_small(url: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    get(url)?
        .into_body()
        .into_reader()
        .take(1 << 20)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
}

impl Progress {
    pub fn new() -> Self {
        Progress {
            done: AtomicU64::new(0),
            total: AtomicU64::new(0),
        }
    }
}

/// Downloads `url` to `dest`, returning its SHA-256.
fn download(url: &str, dest: &Path, progress: &Progress) -> Result<String, String> {
    let resp = get(url)?;
    if let Some(len) = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse().ok())
    {
        progress.total.store(len, Ordering::Relaxed);
    }
    let mut reader = resp.into_body().into_reader();
    let mut file = fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        progress.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    file.sync_all().map_err(|e| e.to_string())?;
    Ok(hex(&hasher.finalize()))
}

// ---------------------------------------------------------------- install

/// Downloads, verifies and installs `rel`. On success the caller must quit;
/// the new version is started for it.
pub fn install(
    rel: &Release,
    method: &Method,
    progress: &Progress,
    relaunch: bool,
) -> Result<(), String> {
    let name = asset_name(method).ok_or("This copy of Tagsort cannot update itself.")?;
    let url = rel
        .asset_url(&name)
        .ok_or_else(|| format!("The release has no {name}."))?;
    let sums = fetch_small(
        rel.asset_url("SHA256SUMS")
            .ok_or("The release has no checksums.")?,
    )?;
    let sig = fetch_small(
        rel.asset_url("SHA256SUMS.sig")
            .ok_or("The release is not signed.")?,
    )?;
    let expected = verified_sum(&sums, &sig, &name)?;

    let staging = staging_dir(method)?;
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let file = staging.join(&name);
    let result = (|| {
        let got = download(url, &file, progress)?;
        if got != expected {
            return Err("The download is damaged (checksum mismatch): update refused.".into());
        }
        apply(method, &file, &staging, relaunch)
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

/// A scratch folder on the same drive as the install, so the final swap is a rename.
fn staging_dir(method: &Method) -> Result<PathBuf, String> {
    let base = match method {
        Method::MacBundle(bundle) => bundle.parent().map(Path::to_path_buf),
        Method::ReplaceExe => std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf)),
        _ => Some(std::env::temp_dir()),
    }
    .ok_or("Cannot find a folder to download into.")?;
    Ok(base.join(format!(".tagsort-update-{}", std::process::id())))
}

fn apply(method: &Method, file: &Path, staging: &Path, relaunch: bool) -> Result<(), String> {
    match method {
        Method::MacBundle(bundle) => {
            apply_mac(bundle, file, staging)?;
            if relaunch {
                relaunch_after_exit(bundle)?;
            }
            Ok(())
        }
        Method::WindowsInstaller => {
            // Detach the installer from the staging folder, which is removed on return.
            let setup = std::env::temp_dir().join("tagsort-setup.exe");
            fs::copy(file, &setup).map_err(|e| e.to_string())?;
            Command::new(&setup)
                .args([
                    "/SILENT",
                    "/SUPPRESSMSGBOXES",
                    "/NORESTART",
                    "/CLOSEAPPLICATIONS",
                ])
                .spawn()
                .map_err(|e| format!("Could not start the installer: {e}"))?;
            Ok(()) // the installer starts the new version when it is done
        }
        Method::ReplaceExe => {
            let new_exe = staging.join("tagsort-new");
            extract_exe(file, &new_exe)?;
            self_replace::self_replace(&new_exe)
                .map_err(|e| format!("Could not replace Tagsort: {e}"))?;
            if relaunch {
                relaunch_after_exit(&std::env::current_exe().map_err(|e| e.to_string())?)?;
            }
            Ok(())
        }
        Method::Manual(reason) => Err(reason.clone()),
    }
}

fn apply_mac(bundle: &Path, zip: &Path, staging: &Path) -> Result<(), String> {
    let out = staging.join("unpacked");
    let status = Command::new("ditto")
        .args(["-x", "-k"])
        .arg(zip)
        .arg(&out)
        .status()
        .map_err(|e| e.to_string())?;
    let new_app = out.join("Tagsort.app");
    if !status.success() || !new_app.join("Contents/MacOS/tagsort").exists() {
        return Err("The downloaded app could not be unpacked.".into());
    }
    let parent = bundle.parent().ok_or("No folder above the app.")?;
    let old = parent.join(format!(".Tagsort.app.old-{}", std::process::id()));
    fs::rename(bundle, &old).map_err(|e| format!("Could not move the old app aside: {e}"))?;
    if let Err(e) = fs::rename(&new_app, bundle) {
        let _ = fs::rename(&old, bundle); // put the old one back
        return Err(format!("Could not put the new app in place: {e}"));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

fn extract_exe(archive: &Path, dest: &Path) -> Result<(), String> {
    let exe_name = if cfg!(windows) {
        "tagsort.exe"
    } else {
        "tagsort"
    };
    let mut out = fs::File::create(dest).map_err(|e| e.to_string())?;
    let found = if archive.extension().is_some_and(|e| e == "zip") {
        let mut zip = zip::ZipArchive::new(fs::File::open(archive).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let mut found = false;
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
            let name = f.name().map(|n| n.to_string()).unwrap_or_default();
            if name.rsplit('/').next() == Some(exe_name) {
                io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
                found = true;
                break;
            }
        }
        found
    } else {
        let gz = flate2::read::GzDecoder::new(fs::File::open(archive).map_err(|e| e.to_string())?);
        let mut tar = tar::Archive::new(gz);
        let mut found = false;
        for entry in tar.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let is_exe = entry
                .path()
                .ok()
                .and_then(|p| p.file_name().map(|n| n == exe_name))
                .unwrap_or(false);
            if is_exe {
                io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
                found = true;
                break;
            }
        }
        found
    };
    if !found {
        return Err("The download does not contain Tagsort.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dest, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Starts `target` (an app bundle or an executable) once this process has exited.
fn relaunch_after_exit(target: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        // For a bundle: give LaunchServices a moment to forget the old
        // instance, tell it the bundle changed, then open a new instance and
        // check that it is running, trying again a couple of times if not.
        // A plain `open` right after exit sometimes only "activated" the
        // instance that was going away, so nothing came back.
        let open = if target.extension().is_some_and(|e| e == "app") {
            "sleep 1; \
             /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f \"$1\" >/dev/null 2>&1; \
             for i in 1 2 3; do \
               open -n \"$1\"; sleep 4; \
               pgrep -f \"$1/Contents/MacOS/\" >/dev/null && exit 0; \
             done"
        } else {
            "\"$1\" >/dev/null 2>&1 &"
        };
        let script = format!(
            "while kill -0 {} 2>/dev/null; do sleep 0.2; done; {open}",
            std::process::id()
        );
        Command::new("/bin/sh")
            .args(["-c", &script, "sh"])
            .arg(target)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        Command::new(target).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.3.0", "0.2.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("garbage", "0.2.0"));
    }

    /// The fixture was signed with the release key by `openssl pkeyutl -sign -rawin`,
    /// exactly as the release workflow does it.
    #[test]
    fn signature_from_openssl_verifies() {
        let sums = include_bytes!("../tests/fixtures/SHA256SUMS");
        let sig = include_bytes!("../tests/fixtures/SHA256SUMS.sig");
        let sum = verified_sum(sums, sig, "Tagsort-macos-universal.zip").unwrap();
        assert_eq!(sum.len(), 64);
        let mut tampered = sums.to_vec();
        tampered[0] ^= 1;
        assert!(verified_sum(&tampered, sig, "Tagsort-macos-universal.zip").is_err());
        assert!(verified_sum(sums, sig, "missing.zip").is_err());
    }

    #[test]
    fn extracts_exe_from_tarball() {
        let dir = std::env::temp_dir().join(format!("tagsort-tar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("pkg")).unwrap();
        fs::write(dir.join("pkg/tagsort"), b"binary").unwrap();
        fs::write(dir.join("pkg/README.md"), b"readme").unwrap();
        let tgz = dir.join("t.tar.gz");
        let enc = flate2::write::GzEncoder::new(
            fs::File::create(&tgz).unwrap(),
            flate2::Compression::default(),
        );
        let mut b = tar::Builder::new(enc);
        b.append_dir_all("tagsort-linux-x86_64", dir.join("pkg"))
            .unwrap();
        b.into_inner().unwrap().finish().unwrap();
        let out = dir.join("out");
        if !cfg!(windows) {
            extract_exe(&tgz, &out).unwrap();
            assert_eq!(fs::read(&out).unwrap(), b"binary");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod live {
    /// Talks to GitHub: run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn latest_release_is_reachable() {
        super::init_tls();
        let url = format!(
            "https://api.github.com/repos/{}/releases/latest",
            super::REPO
        );
        let v: serde_json::Value =
            serde_json::from_reader(super::get(&url).unwrap().into_body().into_reader()).unwrap();
        assert!(v["tag_name"].as_str().unwrap().starts_with('v'));
        assert!(super::check().is_ok());
    }
}
