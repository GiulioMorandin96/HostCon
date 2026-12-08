//! The «Apri» dialog, to pick one or more files, and the «Salva» dialog, to choose where one
//! goes: the common dialogs of Windows, or on macOS those of `osascript`. They block the
//! thread that calls them until the user chooses: call them away from the interface thread.
//! They do not read or write the files.
//!
//! This module declares `unsafe`: on Windows it calls the Win32 common dialog.
#![allow(unsafe_code)]

#[cfg(windows)]
use std::ffi::c_void;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use windows::Win32::Foundation::HWND;
#[cfg(windows)]
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
#[cfg(windows)]
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
    OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
#[cfg(windows)]
use windows::core::{PCWSTR, PWSTR};

/// Room for the chosen names (directory, then each file name, separated by NUL).
#[cfg(windows)]
const BUFFER: usize = 32 * 1024;

/// On macOS the «Apri» dialog of `osascript` (`choose file`), with the extensions of
/// `patterns` (`*.xml;*.rdp`) and the title as arguments of the script, never inside its text.
/// It prints one POSIX path per line; cancelling ends it with an error, so nothing is chosen.
#[cfg(not(windows))]
pub fn pick_files(
    _owner: Option<isize>,
    title: &str,
    _filter: &str,
    patterns: &str,
    start: Option<&Path>,
) -> Vec<PathBuf> {
    const SCRIPT: &str = "on run argv
activate
set exts to items 3 thru -1 of argv
if item 2 of argv is \"\" then
set chosen to choose file with prompt (item 1 of argv) of type exts with multiple selections allowed
else
set chosen to choose file with prompt (item 1 of argv) of type exts default location (POSIX file (item 2 of argv)) with multiple selections allowed
end if
set out to \"\"
repeat with f in chosen
set out to out & POSIX path of f & linefeed
end repeat
return out
end run";
    let start = start
        .filter(|dir| dir.is_dir())
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut command = std::process::Command::new("/usr/bin/osascript");
    command.args(["-e", SCRIPT, title, &start]);
    command.args(extensions(patterns));
    let Ok(output) = command.stderr(std::process::Stdio::null()).output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// `xml` and `rdp` from `*.xml;*.rdp`.
#[cfg(not(windows))]
fn extensions(patterns: &str) -> Vec<String> {
    patterns
        .split(';')
        .filter_map(|p| p.trim().strip_prefix("*."))
        .filter(|e| !e.is_empty() && !e.contains('*'))
        .map(str::to_owned)
        .collect()
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The files chosen, or none when the user cancelled. `filter` is the label of the file type
/// list and `patterns` its patterns, e.g. `*.xml;*.rdp`.
#[cfg(windows)]
pub fn pick_files(
    owner: Option<isize>,
    title: &str,
    filter: &str,
    patterns: &str,
    start: Option<&Path>,
) -> Vec<PathBuf> {
    // The dialog may load shell extensions, which want COM on this thread.
    // SAFETY: called on a thread of our own; a second call on the same thread is harmless.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let filter: Vec<u16> = format!("{filter}\0{patterns}\0\0").encode_utf16().collect();
    let title = wide(title);
    let start = start.map(|p| wide(&p.to_string_lossy()));
    let mut buffer = vec![0u16; BUFFER];
    let mut dialog = OPENFILENAMEW {
        lStructSize: u32::try_from(std::mem::size_of::<OPENFILENAMEW>()).unwrap_or(0),
        hwndOwner: HWND(owner.unwrap_or(0) as *mut c_void),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: u32::try_from(buffer.len()).unwrap_or(0),
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrInitialDir: start
            .as_ref()
            .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
        Flags: OFN_EXPLORER
            | OFN_ALLOWMULTISELECT
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: every pointer in `dialog` points into a buffer of this function (`filter`,
    // `title`, `start`, `buffer`) that lives until the call returns; `nMaxFile` is the real
    // length of `buffer`.
    let chosen = unsafe { GetOpenFileNameW(&mut dialog) }.as_bool();
    if !chosen {
        return Vec::new();
    }
    names(&buffer)
}

/// On macOS the «Salva» dialog of `osascript` (`choose file name`), with title and suggested
/// name as arguments of the script. `None` when the user cancelled. The extension is added
/// when the name has none.
#[cfg(not(windows))]
pub fn save_file(
    _owner: Option<isize>,
    title: &str,
    _filter: &str,
    extension: &str,
    name: &str,
) -> Option<PathBuf> {
    const SCRIPT: &str = "on run argv
activate
set chosen to choose file name with prompt (item 1 of argv) default name (item 2 of argv)
return POSIX path of chosen
end run";
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT, title, name])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let chosen = String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned();
    (!chosen.is_empty()).then(|| with_extension(PathBuf::from(chosen), extension))
}

/// `path`, with `.extension` added when it has none.
#[cfg_attr(windows, allow(dead_code))]
fn with_extension(path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        path.with_extension(extension)
    }
}

/// The «Salva con nome» dialog: the path chosen, or `None` when the user cancelled. It asks
/// before replacing a file; `extension` (without the dot) is added when the name has none.
#[cfg(windows)]
pub fn save_file(
    owner: Option<isize>,
    title: &str,
    filter: &str,
    extension: &str,
    name: &str,
) -> Option<PathBuf> {
    // SAFETY: as in `pick_files`.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let filter: Vec<u16> = format!("{filter}\0*.{extension}\0\0")
        .encode_utf16()
        .collect();
    let title = wide(title);
    let default_extension = wide(extension);
    let mut buffer = vec![0u16; BUFFER];
    for (slot, unit) in buffer.iter_mut().zip(name.encode_utf16()) {
        *slot = unit;
    }
    // Keep the final NUL even when the suggested name is too long.
    if let Some(last) = buffer.last_mut() {
        *last = 0;
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: u32::try_from(std::mem::size_of::<OPENFILENAMEW>()).unwrap_or(0),
        hwndOwner: HWND(owner.unwrap_or(0) as *mut c_void),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: u32::try_from(buffer.len()).unwrap_or(0),
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrDefExt: PCWSTR(default_extension.as_ptr()),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: every pointer in `dialog` points into a buffer of this function (`filter`,
    // `title`, `default_extension`, `buffer`) that lives until the call returns; `nMaxFile`
    // is the real length of `buffer`.
    let chosen = unsafe { GetSaveFileNameW(&mut dialog) }.as_bool();
    if !chosen {
        return None;
    }
    names(&buffer).into_iter().next()
}
/// One full path, or a directory followed by file names, each ended by NUL, then a final NUL.
#[cfg(windows)]
fn names(buffer: &[u16]) -> Vec<PathBuf> {
    let parts: Vec<String> = buffer
        .split(|c| *c == 0)
        .take_while(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    match parts.as_slice() {
        [] => Vec::new(),
        [one] => vec![PathBuf::from(one)],
        [dir, files @ ..] => files.iter().map(|f| Path::new(dir).join(f)).collect(),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn buffer(text: &str) -> Vec<u16> {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.extend([0, 0]);
        units
    }

    #[test]
    fn one_file_or_a_folder_with_several() {
        assert_eq!(
            names(&buffer(r"C:\dati\confCons.xml")),
            [PathBuf::from(r"C:\dati\confCons.xml")]
        );
        assert_eq!(
            names(&buffer("C:\\rdp\0a.rdp\0b.rdp")),
            [
                PathBuf::from(r"C:\rdp\a.rdp"),
                PathBuf::from(r"C:\rdp\b.rdp")
            ]
        );
        assert!(names(&[0, 0]).is_empty());
    }
}

#[cfg(all(test, not(windows)))]
mod mac_tests {
    use super::*;

    #[test]
    fn the_extensions_come_from_the_patterns() {
        assert_eq!(extensions("*.xml;*.rdp"), ["xml", "rdp"]);
        assert!(extensions("*.*").is_empty());
    }
}
