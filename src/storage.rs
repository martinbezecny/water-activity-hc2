//! Saved runs: JSON schema versions 1 and 2 (`docs/FILE-FORMAT.md`).

use std::fmt;
use std::time::Duration;

use chrono::DateTime;
use serde::{Deserialize, Serialize};

use crate::equilibrium::{Criteria, Equilibrium, METHOD_VERSION, recompute};
use crate::measurement::{
    Gap, GapCause, MARKER_TOLERANCE, MarkerCheck, RunSample, RunSnapshot, longest_interval,
};
use crate::protocol::{Decimal, RawValue, Reading};

pub const SCHEMA: &str = "water-activity-run";
/// The newest version that this program reads and writes.
pub const SCHEMA_VERSION: u64 = 2;
/// Version 2 adds the gap cause `suspended`. A run without such a gap is written as
/// version 1, so that program version 1.0.0 can open it.
const FIRST_VERSION: u64 = 1;

/// Upper limits of the method values. They are far above any useful setting and keep
/// the calculations with them in range.
const MAX_METHOD_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_GAP_INTERVALS: u32 = 1000;
/// Longest accepted run: 10 years.
const MAX_ELAPSED_MS: u64 = 3650 * MAX_METHOD_MS;

const OUTCOME_REACHED: &str = "equilibrium_reached";
const OUTCOME_NOT_REACHED: &str = "equilibrium_not_reached";

#[derive(Debug)]
pub enum StorageError {
    /// The text is not JSON, or a field has the wrong type.
    Json(serde_json::Error),
    /// Valid JSON, but not a Water Activity run file.
    NotARunFile,
    /// Written by a newer program.
    UnsupportedVersion(u64),
    /// The fields contradict each other or hold impossible values.
    Invalid(String),
    /// The file cannot be read from the disk.
    Io(std::io::Error),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(e) => write!(f, "the file is not a valid run file: {e}"),
            Self::NotARunFile => write!(f, "the file is not a Water Activity run file"),
            Self::UnsupportedVersion(found) => write!(
                f,
                "the file uses run format version {found}, written by a newer program; \
                 this program reads versions up to {SCHEMA_VERSION}"
            ),
            Self::Invalid(reason) => write!(f, "the run file is damaged: {reason}"),
            Self::Io(e) => write!(f, "the file cannot be read: {e}"),
        }
    }
}

impl std::error::Error for StorageError {}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileV1 {
    schema: String,
    schema_version: u64,
    app_version: String,
    sample_name: String,
    started_at: String,
    elapsed_end_ms: u64,
    device: DeviceV1,
    method: MethodV1,
    outcome: String,
    first_equilibrium_index: Option<usize>,
    samples: Vec<SampleV1>,
    gaps: Vec<GapV1>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceV1 {
    device_name: Option<String>,
    probe_serial: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodV1 {
    method_version: String,
    aw_per_minute: f64,
    temperature_c_per_minute: f64,
    window_ms: u64,
    hold_ms: u64,
    gap_intervals: u32,
    expected_interval_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SampleV1 {
    elapsed_ms: u64,
    aw: String,
    temperature_c: String,
    humidity_raw: String,
    humidity_unit: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GapV1 {
    start_ms: u64,
    end_ms: Option<u64>,
    cause: CauseV1,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum CauseV1 {
    Fault {
        message: String,
    },
    Disconnected {
        message: String,
    },
    MissedSamples,
    /// Since version 2.
    Suspended,
}

/// Only the fields that decide how to read the rest.
#[derive(Deserialize)]
struct Header {
    schema: Option<String>,
    schema_version: Option<u64>,
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The humidity unit as stored: `Aw` or `%RH`, whatever case and spaces the probe sent.
fn canonical_unit(unit: &str) -> String {
    let unit = unit.trim_matches(' ');
    if unit.eq_ignore_ascii_case("%rh") {
        "%RH".to_owned()
    } else {
        unit.to_owned()
    }
}

/// Serializes a snapshot. Times are stored in whole milliseconds, rounded down.
pub fn to_json(snapshot: &RunSnapshot) -> String {
    let suspended = |g: &Gap| g.cause == GapCause::Suspended;
    let file = FileV1 {
        schema: SCHEMA.to_owned(),
        schema_version: if snapshot.gaps.iter().any(suspended) {
            SCHEMA_VERSION
        } else {
            FIRST_VERSION
        },
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        sample_name: snapshot.name.clone(),
        started_at: snapshot.started_wall.to_rfc3339(),
        elapsed_end_ms: ms(snapshot.end),
        device: DeviceV1 {
            device_name: snapshot.device_name.clone(),
            probe_serial: snapshot.probe_serial.clone(),
        },
        method: MethodV1 {
            method_version: snapshot.method_version.clone(),
            aw_per_minute: snapshot.criteria.aw_per_minute,
            temperature_c_per_minute: snapshot.criteria.temperature_c_per_minute,
            window_ms: ms(snapshot.criteria.window),
            hold_ms: ms(snapshot.criteria.hold),
            gap_intervals: snapshot.criteria.gap_intervals,
            expected_interval_ms: ms(snapshot.expected_interval),
        },
        outcome: if snapshot.first_equilibrium.is_some() {
            OUTCOME_REACHED
        } else {
            OUTCOME_NOT_REACHED
        }
        .to_owned(),
        first_equilibrium_index: snapshot.first_equilibrium.map(|e| e.index),
        samples: snapshot
            .samples
            .iter()
            .map(|s| SampleV1 {
                elapsed_ms: ms(s.elapsed),
                aw: s.reading.aw.to_string(),
                temperature_c: s.reading.temperature_c.to_string(),
                humidity_raw: s.reading.humidity_raw.value.trim_matches(' ').to_owned(),
                humidity_unit: canonical_unit(&s.reading.humidity_raw.unit),
            })
            .collect(),
        gaps: snapshot
            .gaps
            .iter()
            .map(|g| GapV1 {
                start_ms: ms(g.start),
                end_ms: g.end.map(ms),
                cause: match &g.cause {
                    GapCause::Fault(message) => CauseV1::Fault {
                        message: message.clone(),
                    },
                    GapCause::Disconnected(message) => CauseV1::Disconnected {
                        message: message.clone(),
                    },
                    GapCause::MissedSamples => CauseV1::MissedSamples,
                    GapCause::Suspended => CauseV1::Suspended,
                },
            })
            .collect(),
    };
    let mut text = serde_json::to_string_pretty(&file).expect("a run serializes");
    text.push('\n');
    text
}

/// Parses and validates a run file.
pub fn from_json(text: &str) -> Result<RunSnapshot, StorageError> {
    let header: Header = serde_json::from_str(text).map_err(StorageError::Json)?;
    if header.schema.as_deref() != Some(SCHEMA) {
        return Err(StorageError::NotARunFile);
    }
    match header.schema_version {
        Some(FIRST_VERSION..=SCHEMA_VERSION) => {}
        Some(found) if found > SCHEMA_VERSION => {
            return Err(StorageError::UnsupportedVersion(found));
        }
        _ => return Err(invalid("schema_version is missing or not supported")),
    }
    let file: FileV1 = serde_json::from_str(text).map_err(StorageError::Json)?;
    validate(file)
}

fn invalid(reason: impl Into<String>) -> StorageError {
    StorageError::Invalid(reason.into())
}

fn validate(file: FileV1) -> Result<RunSnapshot, StorageError> {
    if file.sample_name.trim().is_empty() {
        return Err(invalid("the sample name is empty"));
    }
    let started_wall = DateTime::parse_from_rfc3339(&file.started_at)
        .map_err(|e| invalid(format!("started_at {:?}: {e}", file.started_at)))?;
    if file.elapsed_end_ms > MAX_ELAPSED_MS {
        return Err(invalid("elapsed_end_ms is too large"));
    }
    let end = Duration::from_millis(file.elapsed_end_ms);

    let m = &file.method;
    let positive = |v: f64| v.is_finite() && v > 0.0;
    if !positive(m.aw_per_minute)
        || !positive(m.temperature_c_per_minute)
        || m.window_ms == 0
        || m.expected_interval_ms == 0
        || m.gap_intervals == 0
        || m.method_version.trim().is_empty()
    {
        return Err(invalid(
            "the method settings are incomplete or not positive",
        ));
    }
    if [m.window_ms, m.hold_ms, m.expected_interval_ms]
        .iter()
        .any(|&ms| ms > MAX_METHOD_MS)
        || m.gap_intervals > MAX_GAP_INTERVALS
    {
        return Err(invalid("the method settings are too large"));
    }
    let criteria = Criteria {
        aw_per_minute: m.aw_per_minute,
        temperature_c_per_minute: m.temperature_c_per_minute,
        window: Duration::from_millis(m.window_ms),
        hold: Duration::from_millis(m.hold_ms),
        gap_intervals: m.gap_intervals,
    };

    if file.samples.is_empty() {
        return Err(invalid("the run has no samples"));
    }
    let mut samples = Vec::with_capacity(file.samples.len());
    let mut previous = 0;
    for (i, s) in file.samples.iter().enumerate() {
        if s.elapsed_ms < previous || s.elapsed_ms > file.elapsed_end_ms {
            return Err(invalid(format!(
                "sample {i} at {} ms is out of order or after the end",
                s.elapsed_ms
            )));
        }
        previous = s.elapsed_ms;
        let number = |field: &str, text: &str| {
            Decimal::parse(text)
                .ok_or_else(|| invalid(format!("sample {i}: {field} {text:?} is not a decimal")))
        };
        let aw = number("aw", &s.aw)?;
        let temperature_c = number("temperature_c", &s.temperature_c)?;
        let humidity = number("humidity_raw", &s.humidity_raw)?;
        let expected = match s.humidity_unit.as_str() {
            "Aw" => Some(humidity),
            "%RH" => humidity.percent_to_fraction(),
            other => return Err(invalid(format!("sample {i}: unknown unit {other:?}"))),
        };
        if expected != Some(aw) {
            return Err(invalid(format!(
                "sample {i}: aw {} does not match {} {}",
                s.aw, s.humidity_raw, s.humidity_unit
            )));
        }
        samples.push(RunSample {
            elapsed: Duration::from_millis(s.elapsed_ms),
            reading: Reading {
                address: String::new(),
                aw,
                temperature_c,
                humidity_raw: RawValue {
                    value: s.humidity_raw.clone(),
                    unit: s.humidity_unit.clone(),
                },
                temperature_raw: RawValue {
                    value: s.temperature_c.clone(),
                    unit: "°C".to_owned(),
                },
                probe_serial: file.device.probe_serial.clone(),
                fields: Vec::new(),
            },
        });
    }

    // A closed gap ends at a sample, with no sample strictly between its start and
    // end. Times are stored in whole milliseconds, rounded down, so the recovery
    // sample can share the start's millisecond. An open gap has no sample after its
    // start. Gaps do not overlap.
    let times: Vec<u64> = file.samples.iter().map(|s| s.elapsed_ms).collect();
    let mut gaps = Vec::with_capacity(file.gaps.len());
    let mut previous_end = 0;
    for (i, g) in file.gaps.iter().enumerate() {
        let after_start = times.get(times.partition_point(|&t| t <= g.start_ms));
        let ordered = g.start_ms >= previous_end
            && g.start_ms <= file.elapsed_end_ms
            && match g.end_ms {
                Some(e) => {
                    e >= g.start_ms
                        && times.binary_search(&e).is_ok()
                        && after_start.is_none_or(|&t| t >= e)
                }
                None => after_start.is_none(),
            };
        if !ordered || (g.end_ms.is_none() && i + 1 != file.gaps.len()) {
            return Err(invalid(format!("gap {i} has impossible times")));
        }
        if matches!(g.cause, CauseV1::Suspended) && file.schema_version < 2 {
            return Err(invalid(format!(
                "gap {i} has a cause that version 1 does not have"
            )));
        }
        previous_end = g.end_ms.unwrap_or(g.start_ms);
        gaps.push(Gap {
            start: Duration::from_millis(g.start_ms),
            end: g.end_ms.map(Duration::from_millis),
            cause: match &g.cause {
                CauseV1::Fault { message } => GapCause::Fault(message.clone()),
                CauseV1::Disconnected { message } => GapCause::Disconnected(message.clone()),
                CauseV1::MissedSamples => GapCause::MissedSamples,
                CauseV1::Suspended => GapCause::Suspended,
            },
        });
    }

    let first_equilibrium = match file.first_equilibrium_index {
        Some(index) => {
            let sample = samples.get(index).ok_or_else(|| {
                invalid(format!(
                    "the equilibrium marker points to sample {index} of {}",
                    samples.len()
                ))
            })?;
            Some(Equilibrium {
                index,
                elapsed: sample.elapsed,
            })
        }
        None => None,
    };
    let expected_outcome = if first_equilibrium.is_some() {
        OUTCOME_REACHED
    } else {
        OUTCOME_NOT_REACHED
    };
    if file.outcome != expected_outcome {
        return Err(invalid(format!(
            "outcome {:?} does not match the equilibrium marker",
            file.outcome
        )));
    }

    let marker_check = check_marker(
        &file.method.method_version,
        criteria,
        Duration::from_millis(file.method.expected_interval_ms),
        &samples,
        &gaps,
        first_equilibrium,
    );

    Ok(RunSnapshot {
        name: file.sample_name,
        started_wall,
        expected_interval: Duration::from_millis(file.method.expected_interval_ms),
        end,
        samples,
        gaps,
        device_name: file.device.device_name,
        probe_serial: file.device.probe_serial,
        method_version: file.method.method_version,
        criteria,
        first_equilibrium,
        marker_check,
    })
}

/// Runs the detector over the samples of a file and compares its result with the
/// stored marker. A gap restarts qualification at the sample where it ends. As in a live
/// run, an interval that is too long is a gap, also if the file has no record of it.
fn check_marker(
    method_version: &str,
    criteria: Criteria,
    expected_interval: Duration,
    samples: &[RunSample],
    gaps: &[Gap],
    stored: Option<Equilibrium>,
) -> MarkerCheck {
    if method_version != METHOD_VERSION {
        return MarkerCheck::Unchecked;
    }
    let mut ends = gaps.iter().filter_map(|g| g.end).peekable();
    let longest = longest_interval(expected_interval, criteria.gap_intervals);
    let mut previous = Duration::ZERO;
    let points = samples.iter().map(|s| {
        // Whole milliseconds, rounded down, never make a permitted interval too long.
        let mut after_gap = s.elapsed - previous > longest;
        previous = s.elapsed;
        while ends.next_if(|&end| end <= s.elapsed).is_some() {
            after_gap = true;
        }
        (
            s.elapsed,
            s.reading.aw.to_f64(),
            s.reading.temperature_c.to_f64(),
            after_gap,
        )
    });
    let recomputed = recompute(criteria, points);
    match (stored, recomputed) {
        (None, None) => MarkerCheck::Confirmed,
        (Some(a), Some(b)) if a.index.abs_diff(b.index) <= MARKER_TOLERANCE => {
            MarkerCheck::Confirmed
        }
        _ => MarkerCheck::Differs(recomputed),
    }
}

/// Writes `snapshot` to `path` through a sibling temporary file.
///
/// The destination is replaced only after the whole file is written and flushed to
/// disk. On any error the temporary file is removed and an existing destination stays
/// unchanged. On Windows the rename replaces the destination (`MoveFileExW`).
pub fn save_file(path: &std::path::Path, snapshot: &RunSnapshot) -> std::io::Result<()> {
    write_atomic(path, to_json(snapshot).as_bytes())
}

/// Writes `bytes` to `path` through a flushed sibling temporary file that is renamed
/// over the destination. On any error the destination is unchanged. On Unix the new
/// file keeps the permissions of the file it replaces if the file system supports it,
/// and the directory is flushed after the rename.
///
/// The temporary file is new: an existing entry with its name is never opened, and
/// only the file this call created is removed after an error. Its short name does not
/// depend on the destination name, so a destination name of the maximum length works.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if path.file_name().is_none() {
        return Err(std::io::Error::other("the destination has no file name"));
    }
    let (mut file, temporary) = loop {
        let temporary = path.with_file_name(format!(
            ".wa-{}-{}.tmp",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (file, temporary),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    };

    let result = (|| {
        #[cfg(unix)]
        if let Ok(existing) = std::fs::metadata(path) {
            // Some file systems refuse the change. The content is more important.
            let _ = file.set_permissions(existing.permissions());
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    } else {
        sync_directory(path);
    }
    result
}

/// Flushes the directory entry of `path` to disk, so a power loss after the call does
/// not lose a new or renamed file. Unix only. An error is ignored: the file is
/// already written, and some file systems do not support a directory flush.
pub(crate) fn sync_directory(path: &std::path::Path) {
    #[cfg(unix)]
    {
        let directory = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => std::path::Path::new("."),
        };
        if let Ok(directory) = std::fs::File::open(directory) {
            let _ = directory.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Writes `bytes` to a new file at `path`. If an entry exists at `path`, the call
/// fails with an error of kind `AlreadyExists` and changes nothing; the check and the
/// creation are one filesystem operation. After a write error the new file is removed.
pub fn write_new(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                exists_error()
            } else {
                e
            }
        })?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    if result.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    } else {
        sync_directory(path);
    }
    result
}

fn exists_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "a file with this name exists; select that file in the dialog to replace it",
    )
}

/// Where and how to write the file for a save chooser's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub path: std::path::PathBuf,
    /// The chooser confirmed this exact path, so an existing file may be replaced.
    pub replace: bool,
}

impl Destination {
    /// Writes `bytes`: by atomic replacement for a confirmed path, otherwise with
    /// [`write_new`], which never replaces a file.
    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        if self.replace {
            write_atomic(&self.path, bytes)
        } else {
            write_new(&self.path, bytes)
        }
    }
}

/// The destination for the path that a save chooser returned.
///
/// A path whose extension is not `extension` (compared without case) gets
/// `.extension` appended: `Batch 1.5` becomes `Batch 1.5.json`. The chooser did not
/// confirm the replacement of a file at that new path, so an existing file there is
/// an error of kind `AlreadyExists`, and [`Destination::write`] never replaces it. The
/// error comes with that new path.
pub fn destination(
    chosen: &std::path::Path,
    extension: &str,
) -> Result<Destination, (std::path::PathBuf, std::io::Error)> {
    if chosen
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    {
        return Ok(Destination {
            path: chosen.to_path_buf(),
            replace: true,
        });
    }
    let mut path = chosen.as_os_str().to_owned();
    path.push(".");
    path.push(extension);
    let path = std::path::PathBuf::from(path);
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err((path, exists_error()));
    }
    Ok(Destination {
        path,
        replace: false,
    })
}

/// Reads and validates the run file at `path`.
pub fn open_file(path: &std::path::Path) -> Result<RunSnapshot, StorageError> {
    let bytes = std::fs::read(path).map_err(StorageError::Io)?;
    let text = String::from_utf8(bytes).map_err(|_| invalid("the text is not UTF-8"))?;
    from_json(&text)
}

/// A file name for `sample_name`: characters that are not allowed in file names on
/// Windows or Linux become `_`, and `.json` is added.
pub fn suggested_file_name(sample_name: &str) -> String {
    suggested_name(sample_name, "json")
}

/// [`suggested_file_name`] with another extension.
pub fn suggested_name(sample_name: &str, extension: &str) -> String {
    let cleaned: String = sample_name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        format!("measurement.{extension}")
    } else {
        format!("{cleaned}.{extension}")
    }
}
