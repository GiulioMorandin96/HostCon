//! The Windows «Apri» dialog, to pick one or more files. It blocks the thread that calls it
//! until the user chooses: call it away from the interface thread. It does not read the files.
//!
//! This module declares `unsafe`: it calls the Win32 common dialog.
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
    GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
#[cfg(windows)]
use windows::core::{PCWSTR, PWSTR};

/// Room for the chosen names (directory, then each file name, separated by NUL).
#[cfg(windows)]
const BUFFER: usize = 32 * 1024;

/// No dialog on macOS yet (Issue #59): nothing is chosen. Dragging the files onto the window
/// imports them all the same.
#[cfg(not(windows))]
pub fn pick_files(
    _owner: Option<isize>,
    _title: &str,
    _filter: &str,
    _patterns: &str,
    _start: Option<&Path>,
) -> Vec<PathBuf> {
    Vec::new()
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
