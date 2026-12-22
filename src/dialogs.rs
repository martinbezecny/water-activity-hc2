//! File choosers. The native dialog runs on its own thread so the window keeps drawing.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogRequest {
    Save {
        file_name: String,
        directory: Option<PathBuf>,
    },
    Open {
        directory: Option<PathBuf>,
    },
    SavePdf {
        file_name: String,
        directory: Option<PathBuf>,
    },
}

/// How a file chooser ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogAnswer {
    Chosen(PathBuf),
    Canceled,
    /// No chooser could be shown. The text tells the operator what to install.
    Unavailable(String),
}

impl From<Option<PathBuf>> for DialogAnswer {
    fn from(chosen: Option<PathBuf>) -> Self {
        chosen.map_or(Self::Canceled, Self::Chosen)
    }
}

/// A chooser that ends without a path sooner than this did not appear: a person
/// cannot see a dialog and cancel it so fast. `rfd` reports a failed XDG portal and
/// a missing `zenity` only as an absent path.
pub const UNAVAILABLE_WITHIN: Duration = Duration::from_millis(500);

/// The notice for a chooser that did not appear on Linux.
pub const NO_LINUX_CHOOSER: &str = "The file dialog did not open. Install \
    xdg-desktop-portal-gtk, xdg-desktop-portal-kde or zenity, then try again.";

/// Answers a request with the chosen path, a cancel, or the reason that no chooser
/// could be shown.
pub trait FileDialogs {
    fn request(&self, request: DialogRequest) -> mpsc::Receiver<DialogAnswer>;

    /// Shows a saved file in the system file manager. The default does nothing.
    fn reveal(&self, _file: &Path) -> std::io::Result<()> {
        Ok(())
    }
}

/// Answers every request with a cancel. The default until the desktop entry point
/// installs [`NativeDialogs`], so tests never open a real dialog.
pub struct NoDialogs;

impl FileDialogs for NoDialogs {
    fn request(&self, _request: DialogRequest) -> mpsc::Receiver<DialogAnswer> {
        let (sender, receiver) = mpsc::channel();
        let _ = sender.send(DialogAnswer::Canceled);
        receiver
    }
}

/// The answer of a native chooser that returned `chosen` after `open_for`. On Linux
/// an absent path sooner than [`UNAVAILABLE_WITHIN`] means that no chooser appeared.
pub fn native_answer(chosen: Option<PathBuf>, open_for: Duration) -> DialogAnswer {
    match chosen {
        Some(path) => DialogAnswer::Chosen(path),
        None if cfg!(not(windows)) && open_for < UNAVAILABLE_WITHIN => {
            DialogAnswer::Unavailable(NO_LINUX_CHOOSER.to_owned())
        }
        None => DialogAnswer::Canceled,
    }
}

/// The operating system's file chooser (XDG portal on Linux, common dialog on Windows).
pub struct NativeDialogs;

impl FileDialogs for NativeDialogs {
    fn request(&self, request: DialogRequest) -> mpsc::Receiver<DialogAnswer> {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let (filter, extension, title, file_name, directory, save) = match request {
                DialogRequest::Save {
                    file_name,
                    directory,
                } => (
                    "Water Activity run",
                    "json",
                    "Save measurement",
                    Some(file_name),
                    directory,
                    true,
                ),
                DialogRequest::Open { directory } => (
                    "Water Activity run",
                    "json",
                    "Open JSON",
                    None,
                    directory,
                    false,
                ),
                DialogRequest::SavePdf {
                    file_name,
                    directory,
                } => (
                    "PDF report",
                    "pdf",
                    "Save PDF report",
                    Some(file_name),
                    directory,
                    true,
                ),
            };
            let mut dialog = rfd::FileDialog::new()
                .add_filter(filter, &[extension])
                .set_title(title);
            if let Some(file_name) = file_name {
                dialog = dialog.set_file_name(file_name);
            }
            if let Some(directory) = directory {
                dialog = dialog.set_directory(directory);
            }
            let started = std::time::Instant::now();
            let chosen = if save {
                dialog.save_file()
            } else {
                dialog.pick_file()
            };
            let _ = sender.send(native_answer(chosen, started.elapsed()));
        });
        receiver
    }

    /// Windows: Explorer opens the folder with the file selected. Linux: `xdg-open`
    /// opens the folder in the default file manager.
    fn reveal(&self, file: &Path) -> std::io::Result<()> {
        #[cfg(windows)]
        let mut command = {
            use std::os::windows::process::CommandExt;
            // Explorer expects `/select,"<path>"` with quotes around the path only.
            let mut argument = std::ffi::OsString::from("/select,\"");
            argument.push(file);
            argument.push("\"");
            let mut command = std::process::Command::new("explorer.exe");
            command.raw_arg(argument);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let folder = file.parent().unwrap_or(Path::new("."));
            let mut command = std::process::Command::new("xdg-open");
            command.arg(folder);
            command
        };
        let mut child = command.spawn()?;
        // Wait on another thread so the window keeps drawing and no zombie remains.
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

/// Shows `message` in a native message box and waits until the operator closes it. For
/// an error without a program window.
pub fn show_error(message: &str) {
    eprintln!("{message}");
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(crate::app::APP_TITLE)
        .set_description(message)
        .show();
}
