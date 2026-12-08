//! Updates of HostCon itself (ADR-0011). Asks the public releases repository which version is the
//! latest, downloads the file for this system (the installer on Windows, the dmg on macOS),
//! checks its SHA-256 and starts the install, which waits for HostCon to close and reopens it.
//! It runs only when the user asks: nothing at rest, nothing at startup. Downloads go through
//! the system's curl, so there is no HTTP or TLS library in HostCon.
//! It does not close HostCon or decide when to: `app` does, once the install has started.

use std::io;
use std::io::Read;
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

/// Where every release is also published, so that HostCon reads it without credentials: the
/// source repository is private (ADR-0011).
pub const REPOSITORY: &str = "GiulioMorandin96/HostCon-releases";

/// The list of the release's files with their SHA-256, as `release.yml` writes it.
const SUMS: &str = "SHA256SUMS.txt";

/// The end of the name of this system's file in a release: `HostCon-<version><SUFFIX>`.
#[cfg(windows)]
const SUFFIX: &str = "-Setup.exe";
#[cfg(target_os = "macos")]
const SUFFIX: &str = "-macOS.dmg";

/// The longest a check or a download may take.
const MAX_SECONDS: &str = "600";

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("cannot start curl: {0}")]
    Curl(io::Error),
    /// curl's own words: what went wrong with the network or the server.
    #[error("download failed: {0}")]
    Download(String),
    #[error("the release has no list of files with their SHA-256")]
    NoSums,
    #[error("the release has no file for this system")]
    NoFile,
    #[error("the downloaded file does not match its SHA-256")]
    Checksum,
    #[error("{0}")]
    Disk(io::Error),
    #[error("cannot start the install: {0}")]
    Install(io::Error),
    #[error("cannot start: {0}")]
    Thread(io::Error),
}

/// A version number `major.minor.patch`; nothing else is a release of HostCon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|p| {
            (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        });
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// The version of this HostCon.
    pub fn current() -> Self {
        // `CARGO_PKG_VERSION` is always three numbers (Cargo checks it, and release.yml checks
        // it against the tag); the fallback only keeps this free of a panic.
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version(0, 0, 0))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The file of a release for this system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub file: String,
    pub sha256: [u8; 32],
}

impl Release {
    fn url(&self) -> String {
        format!(
            "https://github.com/{REPOSITORY}/releases/download/v{}/{}",
            self.version, self.file
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    UpToDate,
    Available(Release),
}

/// The page with every release, or the page of one.
pub fn releases_page(version: Option<Version>) -> String {
    match version {
        Some(v) => format!("https://github.com/{REPOSITORY}/releases/tag/v{v}"),
        None => format!("https://github.com/{REPOSITORY}/releases"),
    }
}

/// Finds this system's file in the lines `<sha256>  <file>` of `SHA256SUMS.txt`.
pub fn find_release(sums: &str, suffix: &str) -> Option<Release> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        let version = file.strip_prefix("HostCon-")?.strip_suffix(suffix)?;
        Some(Release {
            version: Version::parse(version)?,
            file: file.to_owned(),
            sha256: parse_hex(hash)?,
        })
    })
}

/// Compares the latest release with this version.
pub fn compare(current: Version, latest: Release) -> Check {
    if latest.version > current {
        Check::Available(latest)
    } else {
        Check::UpToDate
    }
}

fn parse_hex(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (byte, pair) in out.iter_mut().zip(bytes.chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// Whether the file at `path` has this SHA-256.
pub fn matches(path: &Path, sha256: &[u8; 32]) -> Result<bool, UpdateError> {
    let mut file = std::fs::File::open(path).map_err(UpdateError::Disk)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(UpdateError::Disk)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().as_slice() == sha256)
}

/// Asks the public repository for the latest release. It goes to the network: call it away from
/// the interface thread.
pub fn check() -> Result<Check, UpdateError> {
    let url = format!("https://github.com/{REPOSITORY}/releases/latest/download/{SUMS}");
    let sums = curl(&url, None)?;
    let sums = String::from_utf8_lossy(&sums);
    if sums.trim().is_empty() {
        return Err(UpdateError::NoSums);
    }
    let latest = find_release(&sums, SUFFIX).ok_or(UpdateError::NoFile)?;
    Ok(compare(Version::current(), latest))
}

/// Downloads the release into a folder of its own in the temporary folder, checks it, and
/// starts the install, which waits for HostCon to close. It goes to the network and the disk:
/// call it away from the interface thread.
pub fn download_and_install(release: &Release) -> Result<(), UpdateError> {
    let folder = std::env::temp_dir().join("HostCon-update");
    // What an earlier update left (its installer cannot remove itself while it runs).
    match std::fs::remove_dir_all(&folder) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(UpdateError::Disk(e)),
    }
    std::fs::create_dir_all(&folder).map_err(UpdateError::Disk)?;
    let path = folder.join(&release.file);
    curl(&release.url(), Some(&path))?;
    if !matches(&path, &release.sha256)? {
        // Never left where it could be opened by hand.
        let _ = std::fs::remove_file(&path);
        return Err(UpdateError::Checksum);
    }
    os::install(&path)
}

/// Whether this copy of HostCon can replace itself: the installed one on Windows (not the
/// portable zip), an app bundle on macOS. The others only get the release's page.
pub fn can_install() -> bool {
    std::env::current_exe().is_ok_and(|exe| os::installed(&exe))
}

/// Fetches `url` over HTTPS only (redirects included) into `output`, or returns its body.
fn curl(url: &str, output: Option<&Path>) -> Result<Vec<u8>, UpdateError> {
    let mut command = Command::new(os::curl());
    command.args([
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-time",
        MAX_SECONDS,
    ]);
    if let Some(output) = output {
        command.arg("--output").arg(output);
    }
    command.arg(url);
    os::hide_window(&mut command);
    let result = command.output().map_err(UpdateError::Curl)?;
    if result.status.success() {
        Ok(result.stdout)
    } else {
        let said = String::from_utf8_lossy(&result.stderr).trim().to_owned();
        Err(UpdateError::Download(if said.is_empty() {
            result.status.to_string()
        } else {
            said
        }))
    }
}

#[cfg(windows)]
mod os {
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::UpdateError;

    /// No console window for curl.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// The curl of Windows 10 (1803 and later) and 11, never one found in the `PATH`.
    pub fn curl() -> PathBuf {
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        PathBuf::from(windows).join("System32").join("curl.exe")
    }

    pub fn hide_window(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    /// The installer puts its uninstaller next to hostcon.exe; the portable zip has none.
    pub fn installed(exe: &Path) -> bool {
        exe.parent()
            .is_some_and(|dir| dir.join("uninstall.exe").is_file())
    }

    /// The installer, silent: with `/UPDATE` it waits for HostCon to close, installs where
    /// HostCon already is, and opens it again (packaging/windows/hostcon.nsi).
    pub fn install(setup: &Path) -> Result<(), UpdateError> {
        Command::new(setup)
            .args(["/S", "/UPDATE"])
            .spawn()
            .map(drop)
            .map_err(UpdateError::Install)
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::UpdateError;

    /// Waits for HostCon (`$1`, its pid) to end, opens the dmg (`$2`), puts its HostCon.app in
    /// place of the running one (`$3`), keeping the old one until the new one is complete, and
    /// opens it. curl does not mark the dmg as downloaded from the internet, so Gatekeeper does
    /// not stop the new app. [DA VERIFICARE] on a real Mac.
    const SCRIPT: &str = r#"
pid=$1 dmg=$2 app=$3
while kill -0 "$pid" 2>/dev/null; do sleep 0.5; done
mnt=$(mktemp -d) || exit 1
hdiutil attach -nobrowse -readonly -quiet -mountpoint "$mnt" "$dmg" || exit 1
rm -rf "$app.old"
if mv "$app" "$app.old" && ditto "$mnt/HostCon.app" "$app"; then
    rm -rf "$app.old"
else
    rm -rf "$app"
    mv "$app.old" "$app"
fi
hdiutil detach -quiet "$mnt"
rm -f "$dmg"
open "$app"
"#;

    pub fn curl() -> PathBuf {
        PathBuf::from("/usr/bin/curl")
    }

    pub fn hide_window(_command: &mut Command) {}

    /// The bundle around the binary: `…/HostCon.app/Contents/MacOS/hostcon`.
    fn bundle(exe: &Path) -> Option<&Path> {
        let app = exe.parent()?.parent()?.parent()?;
        (app.extension().is_some_and(|e| e == "app")).then_some(app)
    }

    pub fn installed(exe: &Path) -> bool {
        bundle(exe).is_some()
    }

    /// Starts the script in a process group of its own, so that it outlives HostCon.
    pub fn install(dmg: &Path) -> Result<(), UpdateError> {
        let exe = std::env::current_exe().map_err(UpdateError::Install)?;
        let app = bundle(&exe).ok_or_else(|| {
            UpdateError::Install(std::io::Error::other("HostCon is not in an app bundle"))
        })?;
        Command::new("/bin/sh")
            .arg("-c")
            .arg(SCRIPT)
            .arg("sh")
            .arg(std::process::id().to_string())
            .arg(dmg)
            .arg(app)
            .process_group(0)
            .spawn()
            .map(drop)
            .map_err(UpdateError::Install)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_bundle_is_three_folders_up() {
            let exe = Path::new("/Applications/HostCon.app/Contents/MacOS/hostcon");
            assert_eq!(bundle(exe), Some(Path::new("/Applications/HostCon.app")));
            assert!(!installed(Path::new("/Users/me/bin/hostcon")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sums() -> String {
        format!(
            "{HASH}  HostCon-0.3.0-macOS.dmg\n\
             {HASH}  HostCon-0.3.0-portabile.zip\n\
             {HASH}  HostCon-0.3.0-Setup.exe\n"
        )
    }

    #[test]
    fn versions_are_three_numbers() {
        assert_eq!(Version::parse("0.2.0"), Some(Version(0, 2, 0)));
        assert_eq!(Version::parse("10.20.30"), Some(Version(10, 20, 30)));
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1..3",
            "1.2.3-beta",
            "+1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
        assert_eq!(Version(1, 2, 3).to_string(), "1.2.3");
    }

    #[test]
    fn this_version_is_read_from_cargo() {
        assert_eq!(
            Version::current().to_string(),
            env!("CARGO_PKG_VERSION").to_owned()
        );
    }

    #[test]
    fn the_file_of_each_system_is_found() {
        let windows = find_release(&sums(), "-Setup.exe").unwrap();
        assert_eq!(windows.version, Version(0, 3, 0));
        assert_eq!(windows.file, "HostCon-0.3.0-Setup.exe");
        assert_eq!(windows.sha256[..2], [0x01, 0x23]);
        assert_eq!(
            windows.url(),
            format!(
                "https://github.com/{REPOSITORY}/releases/download/v0.3.0/HostCon-0.3.0-Setup.exe"
            )
        );
        let mac = find_release(&sums(), "-macOS.dmg").unwrap();
        assert_eq!(mac.file, "HostCon-0.3.0-macOS.dmg");
    }

    #[test]
    fn strange_lines_are_skipped() {
        let text = format!(
            "not a line\n\
             abc  HostCon-0.3.0-Setup.exe\n\
             {HASH}  Other-0.3.0-Setup.exe\n\
             {HASH}  HostCon-latest-Setup.exe\n\
             {HASH} *HostCon-0.4.0-Setup.exe\r\n"
        );
        let found = find_release(&text, "-Setup.exe").unwrap();
        assert_eq!(found.version, Version(0, 4, 0));
        assert_eq!(find_release("", "-Setup.exe"), None);
    }

    #[test]
    fn only_a_newer_version_is_offered() {
        let release = find_release(&sums(), "-Setup.exe").unwrap();
        assert_eq!(compare(Version(0, 3, 0), release.clone()), Check::UpToDate);
        assert_eq!(compare(Version(0, 4, 0), release.clone()), Check::UpToDate);
        assert_eq!(
            compare(Version(0, 2, 9), release.clone()),
            Check::Available(release)
        );
    }

    #[test]
    fn the_checksum_is_checked() {
        let folder =
            std::env::temp_dir().join(format!("hostcon-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("file");
        std::fs::write(&path, b"abc").unwrap();
        // SHA-256 of "abc".
        let good =
            parse_hex("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").unwrap();
        assert!(matches(&path, &good).unwrap());
        assert!(!matches(&path, &[0; 32]).unwrap());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Goes to GitHub with the system's curl, like «Cerca aggiornamenti»:
    /// `cargo test check_asks_github -- --ignored --nocapture`.
    #[test]
    #[ignore = "goes to the network"]
    fn check_asks_github() {
        let result = check();
        println!("{result:?}");
        if let Err(error) = &result {
            println!("{}", crate::text::update_failed(error));
        }
    }

    #[test]
    fn pages_of_the_public_repository() {
        assert_eq!(
            releases_page(Some(Version(0, 3, 0))),
            format!("https://github.com/{REPOSITORY}/releases/tag/v0.3.0")
        );
        assert!(releases_page(None).ends_with("/releases"));
    }
}
