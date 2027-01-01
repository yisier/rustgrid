//! The native *open* file picker every feature goes through.
//!
//! macOS has no filename-extension matching for `NSOpenPanel`: each extension handed to `rfd` is
//! resolved through LaunchServices into a uniform type identifier, and an extension no installed
//! app declares (`.db`, `.sqlite`, `.sql`, `.rgc`, `.ncx`, ...) has no identifier to match. The
//! panel runs out of process, so it then enables no file at all — every SQLite database, script
//! file and connection bundle came up greyed out and unselectable (issue #36). Windows and Linux
//! compare the extension literally, so the filter keeps its value there and stays.
//!
//! Save dialogs do not go through here: their filter only appends the extension to the name the
//! user typed, so it never makes an existing file unselectable.

use rfd::AsyncFileDialog;

/// The file-type filters an open dialog should offer: the caller's specific type first, then an
/// "All Files" escape hatch so a valid file with an unexpected extension can still be picked.
#[cfg(any(test, not(target_os = "macos")))]
pub(super) fn open_dialog_filters<'a>(
    filter_name: &'a str,
    extensions: &'a [&'a str],
) -> Vec<(&'a str, &'a [&'a str])> {
    vec![(filter_name, extensions), ("All Files", &["*"])]
}

/// An open dialog titled `title` offering `extensions` as its only file type.
///
/// On macOS the filter is dropped (see the module comment), so any file can be picked and the
/// caller's own validation reports one that is not what it expected; on Windows and Linux the
/// dialog keeps the extension filter.
pub(super) fn open_dialog(
    title: impl Into<String>,
    filter_name: &str,
    extensions: &[&str],
) -> AsyncFileDialog {
    let dialog = AsyncFileDialog::new().set_title(title);
    #[cfg(not(target_os = "macos"))]
    let dialog = {
        let mut dialog = dialog;
        for (name, exts) in open_dialog_filters(filter_name, extensions) {
            dialog = dialog.add_filter(name, exts);
        }
        dialog
    };
    #[cfg(target_os = "macos")]
    let _ = (filter_name, extensions);
    dialog
}

#[cfg(test)]
mod tests {
    use super::open_dialog_filters;

    #[test]
    fn open_dialog_includes_all_files_filter_after_the_specific_one() {
        let filters = open_dialog_filters("SQLite", super::super::file_drop::SQLITE_EXTENSIONS);
        assert_eq!(
            filters.first(),
            Some(&("SQLite", super::super::file_drop::SQLITE_EXTENSIONS))
        );
        assert_eq!(filters.last(), Some(&("All Files", &["*"][..])));
        assert_eq!(filters.len(), 2);
    }
}
