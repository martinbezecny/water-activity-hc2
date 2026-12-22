//! The log file: panics, and warnings of the libraries.
//!
//! A release build on Windows has no console, so without this file an error leaves no
//! trace.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The log stops at this size, so a warning in each frame cannot fill the disk. The
/// next start moves a full log to `water-activity.old.log`.
pub const MAX_LOG_BYTES: u64 = 1_000_000;

const LOG_NAME: &str = "water-activity.log";
const OLD_LOG_NAME: &str = "water-activity.old.log";

struct FileLog {
    path: PathBuf,
}

impl log::Log for FileLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let text = format!("{} {}: {}", record.level(), record.target(), record.args());
            eprintln!("{text}");
            append(&self.path, &text);
        }
    }

    fn flush(&self) {}
}

/// Adds `text` with the time and the program version to the log at `path`. An error is
/// ignored, because there is no other place to report it.
pub fn append(path: &Path, text: &str) {
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    if file.metadata().is_ok_and(|m| m.len() >= MAX_LOG_BYTES) {
        return;
    }
    let line = format!(
        "{} [{}] {text}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z"),
        env!("CARGO_PKG_VERSION")
    );
    // One write, so lines of two threads do not mix.
    let _ = file.write_all(line.as_bytes());
}

/// Writes panics and warnings to a log file in `directory` from now on. Returns the
/// path of the file.
pub fn install(directory: &Path) -> std::io::Result<PathBuf> {
    static LOG: OnceLock<FileLog> = OnceLock::new();

    std::fs::create_dir_all(directory)?;
    let path = directory.join(LOG_NAME);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_LOG_BYTES) {
        std::fs::rename(&path, directory.join(OLD_LOG_NAME))?;
    }
    let log = LOG.get_or_init(|| FileLog { path: path.clone() });
    if log::set_logger(log).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let previous = std::panic::take_hook();
    let panic_path = path.clone();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let backtrace = std::backtrace::Backtrace::force_capture();
        append(
            &panic_path,
            &format!(
                "PANIC in thread {}: {info}\n{backtrace}",
                thread.name().unwrap_or("without a name")
            ),
        );
        previous(info);
    }));
    Ok(path)
}
