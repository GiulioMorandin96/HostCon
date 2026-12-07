//! Reads and writes the catalog as `connections.toml` and the app's settings as
//! `settings.toml`, in `%APPDATA%\HostCon` (on macOS in `~/Library/Application Support/HostCon`).
//! Writes are atomic (temporary file + rename) and keep the previous file as `.bak`.
//! Also keeps the previews of the remote desktops, in `%LOCALAPPDATA%\HostCon\previews`:
//! pictures that can be thrown away, so no `.bak` for them.
//! Knows nothing about the UI or the credential store: the files never hold secrets.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::model::{Catalog, FORMAT_VERSION, Id, ModelError};
use crate::preview::{self, Thumbnail};
use crate::settings::{SETTINGS_VERSION, Settings};

const FILE_NAME: &str = "connections.toml";
const SETTINGS_FILE_NAME: &str = "settings.toml";
const APP_FOLDER: &str = "HostCon";
const PREVIEWS_FOLDER: &str = "previews";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("the folder for the data of the user (APPDATA, or HOME on macOS) is not defined")]
    NoAppData,
    #[error("the LOCALAPPDATA folder is not defined")]
    NoLocalAppData,
    #[error("cannot access {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{path} is not valid: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error(
        "{path} was written by a newer HostCon (format {found}, this one reads up to {supported})"
    )]
    UnsupportedVersion {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    #[error("the connections are inconsistent: {0}")]
    Invalid(#[from] ModelError),
    #[error("cannot serialize the connections: {0}")]
    Serialize(#[from] toml::ser::Error),
}

/// `%APPDATA%\HostCon\connections.toml` (on macOS, see `app_folder`).
pub fn default_path() -> Result<PathBuf, StoreError> {
    app_folder().map(|folder| folder.join(FILE_NAME))
}

/// `%APPDATA%\HostCon\settings.toml` (on macOS, see `app_folder`).
pub fn settings_path() -> Result<PathBuf, StoreError> {
    app_folder().map(|folder| folder.join(SETTINGS_FILE_NAME))
}

/// `%APPDATA%\HostCon`.
#[cfg(windows)]
fn app_folder() -> Result<PathBuf, StoreError> {
    let appdata = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .ok_or(StoreError::NoAppData)?;
    Ok(PathBuf::from(appdata).join(APP_FOLDER))
}

/// `~/Library/Application Support/HostCon`, where macOS apps keep their data.
#[cfg(not(windows))]
fn app_folder() -> Result<PathBuf, StoreError> {
    Ok(home()?
        .join("Library")
        .join("Application Support")
        .join(APP_FOLDER))
}

/// `%LOCALAPPDATA%\HostCon\previews`: local to this PC, like a cache.
#[cfg(windows)]
pub fn previews_folder() -> Result<PathBuf, StoreError> {
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .ok_or(StoreError::NoLocalAppData)?;
    Ok(PathBuf::from(local).join(APP_FOLDER).join(PREVIEWS_FOLDER))
}

/// `~/Library/Caches/HostCon/previews`: a cache macOS may empty.
#[cfg(not(windows))]
pub fn previews_folder() -> Result<PathBuf, StoreError> {
    Ok(home()?
        .join("Library")
        .join("Caches")
        .join(APP_FOLDER)
        .join(PREVIEWS_FOLDER))
}

#[cfg(not(windows))]
fn home() -> Result<PathBuf, StoreError> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or(StoreError::NoAppData)
}

/// Saves the preview of a host, replacing the one it had.
pub fn save_preview(folder: &Path, host: Id, thumbnail: &Thumbnail) -> Result<(), StoreError> {
    fs::create_dir_all(folder).map_err(|e| io_error(folder, e))?;
    let path = folder.join(preview::file_name(host));
    let temporary = with_suffix(&path, ".tmp");
    fs::write(&temporary, thumbnail.to_bmp()).map_err(|e| io_error(&temporary, e))?;
    fs::rename(&temporary, &path).map_err(|e| io_error(&path, e))
}

/// The previews of these hosts that are on disk. A missing or damaged file is no preview.
pub fn load_previews(folder: &Path, hosts: &[Id]) -> Vec<(Id, Thumbnail)> {
    hosts
        .iter()
        .filter_map(|&host| {
            let bytes = fs::read(folder.join(preview::file_name(host))).ok()?;
            Thumbnail::from_bmp(&bytes).ok().map(|t| (host, t))
        })
        .collect()
}

/// Removes the preview of a host; one that is not there is not an error.
pub fn delete_preview(folder: &Path, host: Id) -> Result<(), StoreError> {
    let path = folder.join(preview::file_name(host));
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(io_error(&path, error)),
        _ => Ok(()),
    }
}

/// Removes the previews of every host but these. Other files in the folder are left alone.
pub fn prune_previews(folder: &Path, keep: &[Id]) -> Result<(), StoreError> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error(folder, error)),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let host = name
            .to_str()
            .and_then(|n| n.strip_suffix(".bmp"))
            .and_then(|n| n.parse::<Id>().ok());
        if let Some(host) = host
            && !keep.contains(&host)
        {
            delete_preview(folder, host)?;
        }
    }
    Ok(())
}

/// Removes every preview, with their folder.
pub fn delete_previews(folder: &Path) -> Result<(), StoreError> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(io_error(folder, error)),
        _ => Ok(()),
    }
}

/// Loads the settings. A missing file gives the defaults; a missing value takes its default.
pub fn load_settings(path: &Path) -> Result<Settings, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(source) => return Err(io_error(path, source)),
    };
    let settings: Settings = toml::from_str(&text).map_err(|source| StoreError::Parse {
        path: path.to_owned(),
        source: Box::new(source),
    })?;
    if settings.version() > SETTINGS_VERSION {
        return Err(StoreError::UnsupportedVersion {
            path: path.to_owned(),
            found: settings.version(),
            supported: SETTINGS_VERSION,
        });
    }
    Ok(settings)
}

/// Saves the settings, atomically like the connections.
pub fn save_settings(path: &Path, settings: &Settings) -> Result<(), StoreError> {
    write_atomic(path, &toml::to_string_pretty(settings)?)
}

/// Where the previous version of `path` is kept.
pub fn backup_path(path: &Path) -> PathBuf {
    with_suffix(path, ".bak")
}

/// Loads the catalog. A missing file is not an error: it is an empty catalog.
pub fn load(path: &Path) -> Result<Catalog, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Catalog::default()),
        Err(source) => return Err(io_error(path, source)),
    };
    let parse_error = |source| StoreError::Parse {
        path: path.to_owned(),
        source: Box::new(source),
    };

    // Read the version first, so a newer file gets a clear message instead of a parse error.
    let header: Header = toml::from_str(&text).map_err(parse_error)?;
    if header.version > FORMAT_VERSION {
        return Err(StoreError::UnsupportedVersion {
            path: path.to_owned(),
            found: header.version,
            supported: FORMAT_VERSION,
        });
    }
    // Format 1 is the only one so far: migrations from older formats go here.
    let catalog: Catalog = toml::from_str(&text).map_err(parse_error)?;
    catalog.validate()?;
    Ok(catalog)
}

/// Saves the catalog. The file on disk is either the old one or the new one, never half of it.
pub fn save(path: &Path, catalog: &Catalog) -> Result<(), StoreError> {
    catalog.validate()?;
    write_atomic(path, &toml::to_string_pretty(catalog)?)
}

/// Writes `text` to a temporary file, keeps the old file as `.bak`, then renames.
fn write_atomic(path: &Path, text: &str) -> Result<(), StoreError> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|e| io_error(folder, e))?;
    }
    let temporary = with_suffix(path, ".tmp");
    {
        let mut file = fs::File::create(&temporary).map_err(|e| io_error(&temporary, e))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| io_error(&temporary, e))?;
    }
    if path.exists() {
        let backup = backup_path(path);
        fs::copy(path, &backup).map_err(|e| io_error(&backup, e))?;
    }
    fs::rename(&temporary, path).map_err(|e| io_error(path, e))
}

#[derive(serde::Deserialize)]
struct Header {
    version: u32,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn io_error(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FolderIcon, Host, Protocol};

    /// A fresh folder under the system temp dir, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("hostcon-test-{test}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self) -> PathBuf {
            self.0.join(FILE_NAME)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> Catalog {
        let mut catalog = Catalog::default();
        let clients = catalog.add_folder("Clienti", None).unwrap();
        catalog
            .set_folder_credential(clients, Some("Admin clienti".into()))
            .unwrap();
        let mut dc = Host::new("srv-dc01", "10.0.0.5", Protocol::Rdp);
        dc.folder = Some(clients);
        dc.favorite = true;
        dc.notes = "Controller di dominio".into();
        catalog.add_host(dc).unwrap();
        let mut web = Host::new("web-01", "web.example.test", Protocol::Ssh);
        web.port = Some(2222);
        catalog.add_host(web).unwrap();
        catalog
    }

    #[test]
    fn previews_are_saved_read_back_and_removed() {
        let dir = TempDir::new("previews");
        let folder = dir.0.join("previews");
        let thumb = Thumbnail::from_bgra(2, 1, &[1, 2, 3, 0, 4, 5, 6, 0]).unwrap();
        save_preview(&folder, 7, &thumb).unwrap();
        fs::write(folder.join(preview::file_name(8)), b"rubbish").unwrap();
        // 9 has no file, 8 a damaged one: neither is a preview.
        assert_eq!(load_previews(&folder, &[7, 8, 9]), [(7, thumb.clone())]);
        delete_preview(&folder, 7).unwrap();
        delete_preview(&folder, 9).unwrap();
        assert!(load_previews(&folder, &[7]).is_empty());
        save_preview(&folder, 7, &thumb).unwrap();
        save_preview(&folder, 8, &thumb).unwrap();
        fs::write(folder.join("note.txt"), b"x").unwrap();
        prune_previews(&folder, &[8]).unwrap();
        assert_eq!(load_previews(&folder, &[7, 8]), [(8, thumb.clone())]);
        assert!(folder.join("note.txt").exists());
        delete_previews(&folder).unwrap();
        assert!(!folder.exists());
        delete_previews(&folder).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_empty_catalog() {
        let dir = TempDir::new("missing");
        let catalog = load(&dir.file()).unwrap();
        assert!(catalog.hosts().is_empty() && catalog.folders().is_empty());
        assert_eq!(catalog.version(), FORMAT_VERSION);
    }

    #[test]
    fn save_then_load_gives_back_the_same_catalog() {
        let dir = TempDir::new("roundtrip");
        let catalog = sample();
        save(&dir.file(), &catalog).unwrap();
        assert_eq!(load(&dir.file()).unwrap(), catalog);
    }

    #[test]
    fn save_creates_the_folder_and_leaves_no_temporary_file() {
        let dir = TempDir::new("mkdir");
        let path = dir.0.join("HostCon").join(FILE_NAME);
        save(&path, &sample()).unwrap();
        assert!(path.exists());
        assert!(!with_suffix(&path, ".tmp").exists());
    }

    #[test]
    fn the_previous_file_is_kept_as_backup() {
        let dir = TempDir::new("backup");
        let first = sample();
        save(&dir.file(), &first).unwrap();
        assert!(!backup_path(&dir.file()).exists());

        let mut second = first.clone();
        second
            .add_host(Host::new("nas", "nas.local", Protocol::Ssh))
            .unwrap();
        save(&dir.file(), &second).unwrap();

        assert_eq!(load(&dir.file()).unwrap(), second);
        assert_eq!(load(&backup_path(&dir.file())).unwrap(), first);
    }

    #[test]
    fn the_file_is_readable_and_starts_with_the_version() {
        let text = toml::to_string_pretty(&sample()).unwrap();
        assert!(text.starts_with("version = 1\n"), "{text}");
        assert!(text.contains("[[hosts]]") && text.contains("protocol = \"rdp\""));
    }

    #[test]
    fn a_web_host_is_saved_and_read_back() {
        let dir = TempDir::new("web");
        let mut catalog = sample();
        let mut nas = Host::new("nas", "http://nas.lab.test:5000/ui", Protocol::Web);
        nas.notes = "Pannello".into();
        catalog.add_host(nas).unwrap();
        save(&dir.file(), &catalog).unwrap();
        let text = fs::read_to_string(dir.file()).unwrap();
        assert!(text.starts_with("version = 1\n"), "{text}");
        assert!(text.contains("protocol = \"web\""), "{text}");
        assert!(
            text.contains("http = true") && text.contains("path = \"/ui\""),
            "{text}"
        );
        assert_eq!(load(&dir.file()).unwrap(), catalog);
    }

    #[test]
    fn a_damaged_file_is_reported_and_not_overwritten() {
        let dir = TempDir::new("damaged");
        fs::write(dir.file(), "version = 1\n[[hosts]\nname = ").unwrap();
        assert!(matches!(load(&dir.file()), Err(StoreError::Parse { .. })));
        assert!(fs::read_to_string(dir.file()).unwrap().contains("[[hosts]"));
    }

    #[test]
    fn a_file_from_a_newer_version_is_refused() {
        let dir = TempDir::new("newer");
        fs::write(dir.file(), "version = 99\nsomething_new = true\n").unwrap();
        assert!(matches!(
            load(&dir.file()),
            Err(StoreError::UnsupportedVersion { found: 99, .. })
        ));
    }

    #[test]
    fn a_secret_in_the_file_is_refused() {
        let dir = TempDir::new("secret");
        fs::write(
            dir.file(),
            "version = 1\n[[hosts]]\nid = 1\nname = \"srv\"\naddress = \"h\"\n\
             protocol = \"rdp\"\npassword = \"not-here\"\n",
        )
        .unwrap();
        assert!(matches!(load(&dir.file()), Err(StoreError::Parse { .. })));
    }

    #[test]
    fn rdp_options_are_saved_only_when_changed_and_older_files_still_load() {
        let mut catalog = sample();
        let text = toml::to_string_pretty(&catalog).unwrap();
        assert!(!text.contains("[hosts.rdp]"), "{text}");

        let mut dc = catalog.hosts()[0].clone();
        dc.rdp.windowed = true;
        dc.rdp.clipboard = false;
        dc.rdp.gateway = Some("gw.example.test".into());
        catalog.update_host(dc).unwrap();
        let dir = TempDir::new("rdp-options");
        save(&dir.file(), &catalog).unwrap();
        let text = fs::read_to_string(dir.file()).unwrap();
        assert!(
            text.contains("windowed = true") && !text.contains("all_screens"),
            "{text}"
        );
        assert_eq!(load(&dir.file()).unwrap(), catalog);

        // A file written before the RDP options existed (same format version).
        fs::write(
            dir.file(),
            "version = 1
[[hosts]]
id = 1
name = \"srv\"
address = \"h\"
protocol = \"rdp\"
",
        )
        .unwrap();
        let old = load(&dir.file()).unwrap();
        assert_eq!(old.hosts()[0].rdp, crate::model::RdpOptions::default());
    }

    #[test]
    fn a_folder_icon_is_saved_as_a_word_and_older_files_still_load() {
        let mut catalog = sample();
        let clients = catalog.folders()[0].id;
        catalog
            .set_folder_icon(clients, Some(FolderIcon::Linux), true)
            .unwrap();
        let dir = TempDir::new("folder-icon");
        save(&dir.file(), &catalog).unwrap();
        let text = fs::read_to_string(dir.file()).unwrap();
        assert!(
            text.starts_with("version = 1\n")
                && text.contains("icon = \"linux\"")
                && text.contains("icon_color = true"),
            "{text}"
        );
        assert_eq!(load(&dir.file()).unwrap(), catalog);

        // Colour without an icon is not kept.
        catalog.set_folder_icon(clients, None, true).unwrap();
        assert!(!catalog.folders()[0].icon_color);
        let text = toml::to_string_pretty(&catalog).unwrap();
        assert!(!text.contains("icon"), "{text}");

        // A file written before folders had icons (same format version).
        fs::write(
            dir.file(),
            "version = 1\n[[folders]]\nid = 1\nname = \"Clienti\"\n",
        )
        .unwrap();
        assert_eq!(load(&dir.file()).unwrap().folders()[0].icon, None);
    }

    #[test]
    fn settings_are_saved_and_loaded_and_default_when_missing() {
        let dir = TempDir::new("settings");
        let path = dir.0.join(SETTINGS_FILE_NAME);
        assert_eq!(load_settings(&path).unwrap(), Settings::default());

        let mut settings = Settings::default();
        settings.reachability = false;
        settings.theme = crate::settings::Theme::Light;
        save_settings(&path, &settings).unwrap();
        assert_eq!(load_settings(&path).unwrap(), settings);

        fs::write(&path, "version = 7\n").unwrap();
        assert!(matches!(
            load_settings(&path),
            Err(StoreError::UnsupportedVersion { found: 7, .. })
        ));
        fs::write(&path, "theme = \"viola\"\n").unwrap();
        assert!(matches!(
            load_settings(&path),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn an_inconsistent_file_is_refused() {
        let dir = TempDir::new("inconsistent");
        fs::write(
            dir.file(),
            "version = 1\n[[hosts]]\nid = 1\nname = \"srv\"\naddress = \"h\"\n\
             protocol = \"rdp\"\nfolder = 7\n",
        )
        .unwrap();
        assert!(matches!(
            load(&dir.file()),
            Err(StoreError::Invalid(ModelError::UnknownFolder(7)))
        ));
    }
}
