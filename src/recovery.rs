//! The recovery file of a live measurement, for a crash, a power loss or a logout.
//!
//! While a run is live, each worker update is one JSON line in a file of its own in the
//! data directory. The file is removed after a successful save or a confirmed discard.
//! A file that remains is restored at the next start: the updates are replayed through
//! [`Run`], which gives the same samples, gaps and equilibrium.
//!
//! The program that writes or restores a file holds a lock on it, so a second window
//! does not take the file of a live measurement.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::DateTime;
use serde::{Deserialize, Serialize};

use crate::device::{LinkStatus, Sample, Update};
use crate::measurement::{Run, RunSnapshot};
use crate::protocol::{Decimal, RawValue, Reading};

const VERSION: u64 = 1;
const PREFIX: &str = "recovery-";
const EXTENSION: &str = "jsonl";

/// The folder for recovery files and the log of this user. `None` if the system does
/// not name one.
pub fn data_directory() -> Option<PathBuf> {
    let variable = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if cfg!(windows) {
        variable("LOCALAPPDATA").map(|p| p.join("Water Activity"))
    } else {
        variable("XDG_DATA_HOME")
            .or_else(|| variable("HOME").map(|home| home.join(".local/share")))
            .map(|p| p.join("water-activity"))
    }
}

/// One line. Times are nanoseconds on the monotonic clock since the start of the run.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Line {
    Start {
        version: u64,
        app_version: String,
        started_at: String,
        expected_interval_ms: u64,
    },
    Sample {
        at_ns: u64,
        aw: String,
        temperature_c: String,
        humidity_raw: (String, String),
        temperature_raw: (String, String),
        probe_serial: Option<String>,
        device_name: Option<String>,
    },
    Fault {
        at_ns: u64,
        error: String,
    },
    Lost {
        at_ns: u64,
        path: String,
        error: String,
    },
    Suspended {
        at_ns: u64,
        /// Suspended time since the start of the run.
        total_ns: u64,
    },
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// The line for `update`, which `run` recorded. `None` for an update that does not
/// change a run.
fn line_of(run: &Run, update: &Update) -> Option<Line> {
    let at_ns = |at: &Instant| nanos(at.saturating_duration_since(run.started()));
    match update {
        Update::Sample(sample) => {
            let reading = &sample.reading;
            let raw = |r: &RawValue| (r.value.clone(), r.unit.clone());
            Some(Line::Sample {
                at_ns: at_ns(&sample.at),
                aw: reading.aw.to_string(),
                temperature_c: reading.temperature_c.to_string(),
                humidity_raw: raw(&reading.humidity_raw),
                temperature_raw: raw(&reading.temperature_raw),
                probe_serial: reading.probe_serial.clone(),
                device_name: reading.device_name().map(str::to_owned),
            })
        }
        Update::Fault { at, error } => Some(Line::Fault {
            at_ns: at_ns(at),
            error: error.clone(),
        }),
        Update::Status(LinkStatus::Lost { at, path, error }) => Some(Line::Lost {
            at_ns: at_ns(at),
            path: path.clone(),
            error: error.clone(),
        }),
        Update::Suspended { at, .. } => Some(Line::Suspended {
            at_ns: at_ns(at),
            total_ns: nanos(run.suspended()),
        }),
        Update::Status(_) => None,
    }
}

/// Writes the recovery file of one live run on its own thread, so the window never
/// waits for the disk. Each line is flushed to the disk.
///
/// Dropping the log keeps the file. [`RecoveryLog::remove`] deletes it.
pub struct RecoveryLog {
    lines: Option<mpsc::Sender<Line>>,
    thread: Option<JoinHandle<io::Result<()>>>,
    remove: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
}

impl RecoveryLog {
    /// Creates the recovery file of `run` in `directory`, which is created if absent.
    pub fn create(directory: &Path, run: &Run) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(directory)?;
        let path = directory.join(format!(
            "{PREFIX}{}-{}-{}.{EXTENSION}",
            chrono::Utc::now().format("%Y%m%dT%H%M%S"),
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        // Some file systems have no locks. The file is still useful there.
        let _ = file.try_lock();
        let start = Line::Start {
            version: VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            started_at: run.started_wall().to_rfc3339(),
            expected_interval_ms: u64::try_from(run.expected_interval().as_millis())
                .unwrap_or(u64::MAX),
        };
        let (sender, receiver) = mpsc::channel::<Line>();
        let remove = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let (removed, failed) = (Arc::clone(&remove), Arc::clone(&error));
        let thread = std::thread::Builder::new()
            .name("recovery".to_owned())
            .spawn(move || {
                let mut write = |line: &Line| -> io::Result<()> {
                    let mut text = serde_json::to_string(line)?;
                    text.push('\n');
                    file.write_all(text.as_bytes())?;
                    file.sync_data()
                };
                let mut result = write(&start);
                crate::storage::sync_directory(&path);
                while result.is_ok()
                    && let Ok(line) = receiver.recv()
                {
                    result = write(&line);
                }
                if let Err(e) = result {
                    *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                    // Wait for the end of the run, so that the file can be removed.
                    while receiver.recv().is_ok() {}
                }
                // The lock is held until `file` is dropped, after the removal.
                if removed.load(Ordering::Acquire) {
                    std::fs::remove_file(&path)?;
                }
                Ok(())
            })?;
        Ok(Self {
            lines: Some(sender),
            thread: Some(thread),
            remove,
            error,
        })
    }

    /// Adds `update`, which `run` recorded.
    pub fn record(&self, run: &Run, update: &Update) {
        if let (Some(lines), Some(line)) = (&self.lines, line_of(run, update)) {
            let _ = lines.send(line);
        }
    }

    /// The write error that stopped the log. Each error is returned once.
    pub fn take_error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Deletes the file: the run is saved or discarded.
    pub fn remove(mut self) -> io::Result<()> {
        self.remove.store(true, Ordering::Release);
        self.finish()
    }

    fn finish(&mut self) -> io::Result<()> {
        self.lines = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err(io::Error::other("the recovery thread stopped")),
            None => Ok(()),
        }
    }
}

impl Drop for RecoveryLog {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// A run that was restored from a recovery file. The file stays locked and on the disk
/// until [`RestoredFile::remove`].
#[derive(Debug)]
pub struct RestoredFile {
    path: PathBuf,
    _file: File,
}

impl RestoredFile {
    /// Deletes the file: the run is saved or discarded.
    pub fn remove(self) -> io::Result<()> {
        std::fs::remove_file(&self.path)
    }
}

/// Finds the newest recovery file in `directory` that no other window uses, and
/// restores its run. The name of the run is empty.
///
/// A file without any reading is deleted. A file that this version cannot read stays.
pub fn restore(directory: &Path) -> Option<(RunSnapshot, RestoredFile)> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(directory)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with(PREFIX) && path.extension().is_some_and(|e| e == EXTENSION)
        })
        .collect();
    // The names start with the UTC time of the start of the run.
    paths.sort();
    for path in paths.into_iter().rev() {
        let Ok(mut file) = File::open(&path) else {
            continue;
        };
        if matches!(file.try_lock(), Err(TryLockError::WouldBlock)) {
            continue;
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            continue;
        }
        match parse(&String::from_utf8_lossy(&bytes)) {
            Contents::Run(snapshot) => {
                return Some((*snapshot, RestoredFile { path, _file: file }));
            }
            Contents::Empty => {
                let _ = std::fs::remove_file(&path);
            }
            Contents::Unknown => log::warn!("cannot read the recovery file {}", path.display()),
        }
    }
    None
}

enum Contents {
    Run(Box<RunSnapshot>),
    /// The run ended before its first reading.
    Empty,
    /// Damaged at the start, or written by a newer program.
    Unknown,
}

/// Replays the lines. A power loss can cut the last line, so the replay ends at the
/// first line that is not complete.
fn parse(text: &str) -> Contents {
    if !text.contains('\n') {
        return Contents::Empty;
    }
    let mut lines = text.lines().map_while(|l| serde_json::from_str(l).ok());
    let Some(Line::Start {
        version: VERSION,
        started_at,
        expected_interval_ms,
        ..
    }) = lines.next()
    else {
        return Contents::Unknown;
    };
    let Ok(wall) = DateTime::parse_from_rfc3339(&started_at) else {
        return Contents::Unknown;
    };
    let started = Instant::now();
    let mut run = Run::start(started, wall, Duration::from_millis(expected_interval_ms));
    let mut last = started;
    for line in lines {
        let Some(update) = update_of(line, started) else {
            break;
        };
        // A reading that the live run refused is refused again.
        let _ = run.record(&update.1);
        last = last.max(update.0);
    }
    if run.samples().is_empty() {
        return Contents::Empty;
    }
    Contents::Run(Box::new(run.snapshot("", last)))
}

fn update_of(line: Line, started: Instant) -> Option<(Instant, Update)> {
    let time = |ns: u64| started.checked_add(Duration::from_nanos(ns));
    Some(match line {
        Line::Start { .. } => return None,
        Line::Sample {
            at_ns,
            aw,
            temperature_c,
            humidity_raw,
            temperature_raw,
            probe_serial,
            device_name,
        } => {
            let at = time(at_ns)?;
            let raw = |(value, unit)| RawValue { value, unit };
            let reading = Reading {
                address: String::new(),
                aw: Decimal::parse(&aw)?,
                temperature_c: Decimal::parse(&temperature_c)?,
                humidity_raw: raw(humidity_raw),
                temperature_raw: raw(temperature_raw),
                probe_serial,
                fields: device_name
                    .as_deref()
                    .map(Reading::fields_with_device_name)
                    .unwrap_or_default(),
            };
            (at, Update::Sample(Sample { at, reading }))
        }
        Line::Fault { at_ns, error } => {
            let at = time(at_ns)?;
            (at, Update::Fault { at, error })
        }
        Line::Lost { at_ns, path, error } => {
            let at = time(at_ns)?;
            (at, Update::Status(LinkStatus::Lost { at, path, error }))
        }
        Line::Suspended { at_ns, total_ns } => {
            let at = time(at_ns)?;
            let total = Duration::from_nanos(total_ns);
            (at, Update::Suspended { at, total })
        }
    })
}
