//! One measurement run: ordered samples on a monotonic time base and explicit gaps.

use std::fmt;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, Local};

use crate::device::{LinkStatus, Sample, Update};
use crate::equilibrium::{Criteria, Detector, Equilibrium, METHOD_VERSION, Stability};
use crate::protocol::Reading;

/// The probe refreshes about once per second, and the worker polls at that rate.
pub const EXPECTED_INTERVAL: Duration = Duration::from_secs(1);

/// A recorded reading and its time since the run start.
///
/// The reading has no raw reply fields (`fields` is empty): the file does not store
/// them, and a long run would keep about 1 KB of them per sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSample {
    pub elapsed: Duration,
    pub reading: Reading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GapCause {
    /// The port stayed open, but an exchange gave no valid reading.
    Fault(String),
    /// The port failed and closed.
    Disconnected(String),
    /// No fault was reported, but valid samples were too far apart.
    MissedSamples,
    /// The computer was suspended.
    Suspended,
}

/// The longest sample interval that is not a gap.
pub fn longest_interval(expected_interval: Duration, gap_intervals: u32) -> Duration {
    expected_interval.saturating_mul(gap_intervals)
}

/// A period without valid samples. The trace breaks across it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// Time of the first fault or disconnect, or of the last sample before missed
    /// samples or a suspend.
    pub start: Duration,
    /// Time of the next valid sample. `None` while the gap is open.
    pub end: Option<Duration>,
    /// The first cause. Later faults inside an open gap do not replace it.
    pub cause: GapCause,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    /// The event happened before the run started, for example a sample decoded before Start.
    BeforeStart,
    /// The event is older than an event already recorded.
    OutOfOrder,
    /// The sample comes from another probe than the run's first sample. The sample is
    /// not recorded; the run records an interruption instead.
    OtherProbe { run: String, sample: String },
    /// The sample has no probe serial, but the run is bound to one. The sample is not
    /// recorded; the run records an interruption instead.
    UnknownProbe { run: String },
    /// The sample has a probe serial, but the run already has samples without one, so
    /// the program cannot know that they come from the same probe. The sample is not
    /// recorded; the run records an interruption instead.
    UnidentifiedRun { sample: String },
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BeforeStart => write!(f, "event before the run start"),
            Self::OutOfOrder => write!(f, "event older than the last recorded event"),
            Self::OtherProbe { run, sample } => write!(
                f,
                "probe {sample} is not the probe of this measurement ({run}); \
                 reconnect probe {run} or start a new measurement"
            ),
            Self::UnknownProbe { run } => write!(
                f,
                "a reading without a probe serial is not recorded; \
                 this measurement uses probe {run}"
            ),
            Self::UnidentifiedRun { sample } => write!(
                f,
                "probe {sample} is not recorded: this measurement has readings \
                 without a probe serial; start a new measurement"
            ),
        }
    }
}

impl std::error::Error for RecordError {}

/// A run in recording order. All times are offsets from one monotonic start.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    started_wall: DateTime<FixedOffset>,
    started: Instant,
    expected_interval: Duration,
    samples: Vec<RunSample>,
    gaps: Vec<Gap>,
    last_event: Duration,
    detector: Detector,
    /// Device name and probe serial of the first sample that reports them.
    device_name: Option<String>,
    probe_serial: Option<String>,
    /// [`crate::clock::suspended_total`] at the start.
    suspended_at_start: Duration,
    /// Suspended time since the start. The run time includes it.
    suspended: Duration,
}

impl Run {
    /// Starts a run now, with the local wall-clock time and its UTC offset.
    pub fn start_now() -> Self {
        let started = Instant::now();
        Self::start(started, Local::now().fixed_offset(), EXPECTED_INTERVAL)
            .with_suspended_total(crate::clock::suspended_total())
    }

    /// Sets [`crate::clock::suspended_total`] at the start of the run. Only a suspend
    /// after it adds to the run time.
    pub fn with_suspended_total(mut self, total: Duration) -> Self {
        self.suspended_at_start = total;
        self
    }

    /// Starts a run with the default equilibrium criteria.
    pub fn start(
        started: Instant,
        started_wall: DateTime<FixedOffset>,
        expected_interval: Duration,
    ) -> Self {
        Self::with_criteria(
            started,
            started_wall,
            expected_interval,
            Criteria::default(),
        )
    }

    pub fn with_criteria(
        started: Instant,
        started_wall: DateTime<FixedOffset>,
        expected_interval: Duration,
        criteria: Criteria,
    ) -> Self {
        Self {
            started_wall,
            started,
            expected_interval,
            samples: Vec::new(),
            gaps: Vec::new(),
            last_event: Duration::ZERO,
            detector: Detector::new(criteria),
            device_name: None,
            probe_serial: None,
            suspended_at_start: Duration::ZERO,
            suspended: Duration::ZERO,
        }
    }

    pub fn criteria(&self) -> &Criteria {
        self.detector.criteria()
    }

    /// Stability at the latest sample.
    pub fn stability(&self) -> &Stability {
        self.detector.current()
    }

    /// The first qualifying equilibrium. Later drift does not clear it.
    pub fn first_equilibrium(&self) -> Option<Equilibrium> {
        self.detector.first()
    }

    pub fn started_wall(&self) -> DateTime<FixedOffset> {
        self.started_wall
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    pub fn expected_interval(&self) -> Duration {
        self.expected_interval
    }

    pub fn samples(&self) -> &[RunSample] {
        &self.samples
    }

    pub fn gaps(&self) -> &[Gap] {
        &self.gaps
    }

    pub fn last_sample(&self) -> Option<&RunSample> {
        self.samples.last()
    }

    /// The probe serial the run is bound to: that of the first sample that reports one.
    pub fn probe_serial(&self) -> Option<&str> {
        self.probe_serial.as_deref()
    }

    /// The open gap, if the run currently has no valid samples.
    pub fn open_gap(&self) -> Option<&Gap> {
        self.gaps.last().filter(|g| g.end.is_none())
    }

    /// Suspended time since the start, as far as the worker reported it.
    pub fn suspended(&self) -> Duration {
        self.suspended
    }

    /// Elapsed run time at `now`. Time advances during a gap and during a suspend.
    pub fn elapsed_at(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.started) + self.suspended
    }

    /// Records one worker update. Link states other than a lost port do not change the run.
    pub fn record(&mut self, update: &Update) -> Result<(), RecordError> {
        match update {
            Update::Sample(sample) => self.record_sample(sample),
            Update::Fault { at, error } => self.interrupt(*at, GapCause::Fault(error.clone())),
            Update::Status(LinkStatus::Lost { at, error, .. }) => {
                self.interrupt(*at, GapCause::Disconnected(error.clone()))
            }
            Update::Suspended { at, total } => self.record_suspend(*at, *total),
            Update::Status(_) => Ok(()),
        }
    }

    fn elapsed_of(&self, at: Instant) -> Result<Duration, RecordError> {
        let elapsed = at
            .checked_duration_since(self.started)
            .ok_or(RecordError::BeforeStart)?
            + self.suspended;
        if elapsed < self.last_event {
            return Err(RecordError::OutOfOrder);
        }
        Ok(elapsed)
    }

    fn record_sample(&mut self, sample: &Sample) -> Result<(), RecordError> {
        let elapsed = self.elapsed_of(sample.at)?;
        // A bound run takes only samples with the same serial, so a sample without
        // one cannot end an interruption or reach the detector.
        if let Some(run) = &self.probe_serial
            && sample.reading.probe_serial.as_ref() != Some(run)
        {
            let error = match &sample.reading.probe_serial {
                Some(other) => RecordError::OtherProbe {
                    run: run.clone(),
                    sample: other.clone(),
                },
                None => RecordError::UnknownProbe { run: run.clone() },
            };
            self.interrupt(sample.at, GapCause::Fault(error.to_string()))?;
            return Err(error);
        }
        if self.probe_serial.is_none()
            && !self.samples.is_empty()
            && let Some(serial) = &sample.reading.probe_serial
        {
            let error = RecordError::UnidentifiedRun {
                sample: serial.clone(),
            };
            self.interrupt(sample.at, GapCause::Fault(error.to_string()))?;
            return Err(error);
        }
        if self.probe_serial.is_none() {
            self.probe_serial.clone_from(&sample.reading.probe_serial);
        }
        if self.device_name.is_none() {
            self.device_name = sample.reading.device_name().map(str::to_owned);
        }
        let previous = self.samples.last().map_or(Duration::ZERO, |s| s.elapsed);
        let longest = longest_interval(self.expected_interval, self.criteria().gap_intervals);
        let after_gap = match self.gaps.last_mut() {
            Some(gap) if gap.end.is_none() => {
                gap.end = Some(elapsed);
                true
            }
            _ if elapsed - previous > longest => {
                self.gaps.push(Gap {
                    start: previous,
                    end: Some(elapsed),
                    cause: GapCause::MissedSamples,
                });
                true
            }
            _ => false,
        };
        self.detector.push(
            self.samples.len(),
            elapsed,
            sample.reading.aw.to_f64(),
            sample.reading.temperature_c.to_f64(),
            after_gap,
        );
        let reading = &sample.reading;
        self.samples.push(RunSample {
            elapsed,
            reading: Reading {
                address: reading.address.clone(),
                aw: reading.aw,
                temperature_c: reading.temperature_c,
                humidity_raw: reading.humidity_raw.clone(),
                temperature_raw: reading.temperature_raw.clone(),
                probe_serial: reading.probe_serial.clone(),
                fields: Vec::new(),
            },
        });
        self.last_event = elapsed;
        Ok(())
    }

    fn interrupt(&mut self, at: Instant, cause: GapCause) -> Result<(), RecordError> {
        let elapsed = self.elapsed_of(at)?;
        if self.open_gap().is_none() {
            self.gaps.push(Gap {
                start: elapsed,
                end: None,
                cause,
            });
        }
        self.last_event = elapsed;
        Ok(())
    }

    /// Adds a suspend that ended at or before `at` to the run time and records it as a
    /// gap. An open gap keeps its cause and becomes longer.
    fn record_suspend(&mut self, at: Instant, total: Duration) -> Result<(), RecordError> {
        let suspended = total.saturating_sub(self.suspended_at_start);
        if suspended <= self.suspended {
            return Ok(());
        }
        let elapsed = self.elapsed_of(at)? + (suspended - self.suspended);
        if self.open_gap().is_none() {
            self.gaps.push(Gap {
                start: self.last_event,
                end: None,
                cause: GapCause::Suspended,
            });
        }
        self.suspended = suspended;
        self.last_event = elapsed;
        Ok(())
    }
}

/// An immutable copy of a run up to one instant, for saving or reporting.
#[derive(Debug, Clone, PartialEq)]
pub struct RunSnapshot {
    pub name: String,
    pub started_wall: DateTime<FixedOffset>,
    pub expected_interval: Duration,
    /// Elapsed run time at the snapshot instant. The trace ends here.
    pub end: Duration,
    /// Samples recorded at or before `end`.
    pub samples: Vec<RunSample>,
    /// Gaps that started at or before `end`. A gap still open at `end` has `end: None`.
    pub gaps: Vec<Gap>,
    /// Device name of the run, for example `HC2-AW-USB`.
    pub device_name: Option<String>,
    /// Probe serial of the run. Every sample comes from this probe.
    pub probe_serial: Option<String>,
    /// Equilibrium method that produced `first_equilibrium`.
    pub method_version: String,
    pub criteria: Criteria,
    /// The first equilibrium, if it qualified at or before `end`.
    pub first_equilibrium: Option<Equilibrium>,
    /// Whether the samples support `first_equilibrium`.
    pub marker_check: MarkerCheck,
}

/// The result of running the detector again over the samples of an opened file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerCheck {
    /// Recorded live, or the samples give the stored marker within
    /// [`MARKER_TOLERANCE`] samples.
    Confirmed,
    /// The file uses another method version, which this program cannot run.
    Unchecked,
    /// The samples give this result, which differs from the stored marker.
    Differs(Option<Equilibrium>),
}

/// Samples by which a recomputed marker may differ from the stored one. A file
/// stores times in whole milliseconds, rounded down, so a time limit that a live
/// sample met by less than 1 ms can move the marker by a sample.
pub const MARKER_TOLERANCE: usize = 2;

impl RunSnapshot {
    /// The latest valid sample, the "current" pair for a report.
    pub fn last_sample(&self) -> Option<&RunSample> {
        self.samples.last()
    }
}

impl Run {
    /// Copies the run as it was at `at`. Events after `at` are left out.
    pub fn snapshot(&self, name: &str, at: Instant) -> RunSnapshot {
        let end = self.elapsed_at(at);
        RunSnapshot {
            name: name.to_owned(),
            started_wall: self.started_wall,
            expected_interval: self.expected_interval,
            end,
            samples: self
                .samples
                .iter()
                .take_while(|s| s.elapsed <= end)
                .cloned()
                .collect(),
            gaps: self
                .gaps
                .iter()
                .take_while(|g| g.start <= end)
                .map(|g| Gap {
                    end: g.end.filter(|&e| e <= end),
                    ..g.clone()
                })
                .collect(),
            device_name: self.device_name.clone(),
            probe_serial: self.probe_serial.clone(),
            method_version: METHOD_VERSION.to_owned(),
            criteria: *self.criteria(),
            first_equilibrium: self.first_equilibrium().filter(|e| e.elapsed <= end),
            marker_check: MarkerCheck::Confirmed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No run. The app shows the connected preview.
    Idle,
    Recording,
    /// The inline name and actions row is open. Acquisition continues.
    Naming,
    /// A saved run, frozen at its final sample.
    Review,
    /// An unsaved run that was restored from a recovery file, frozen at its last event.
    Recovered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransitionError {
    /// A live run exists. Start cannot replace it.
    ActiveRun,
    NotRecording,
    NotNaming,
    /// Save needs a sample name that is not blank.
    NameRequired,
    /// Save and report need at least one valid reading.
    NoSamples,
    /// No live or reviewed run to snapshot.
    NoRun,
    /// Start needs an open probe port.
    NotConnected,
    /// Only a run without samples can be discarded.
    HasSamples,
    /// A restored run is not saved. Start and open cannot replace it.
    UnsavedRun,
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ActiveRun => "a measurement is in progress",
            Self::NotRecording => "no measurement is recording",
            Self::NotNaming => "the sample name row is not open",
            Self::NameRequired => "enter a sample name",
            Self::NoSamples => "no valid reading yet",
            Self::NoRun => "no measurement to report",
            Self::NotConnected => "connect the probe to start a measurement",
            Self::HasSamples => "the measurement has readings",
            Self::UnsavedRun => "save or discard the restored measurement first",
        })
    }
}

impl std::error::Error for TransitionError {}

#[derive(Debug, Clone, PartialEq)]
enum State {
    Idle,
    Live {
        run: Run,
        name: String,
        naming: bool,
    },
    Review(RunSnapshot),
    Recovered(RunSnapshot),
}

/// The measurement workflow independent of the GUI.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    state: State,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self { state: State::Idle }
    }

    pub fn phase(&self) -> Phase {
        match &self.state {
            State::Idle => Phase::Idle,
            State::Live { naming: false, .. } => Phase::Recording,
            State::Live { naming: true, .. } => Phase::Naming,
            State::Review(_) => Phase::Review,
            State::Recovered(_) => Phase::Recovered,
        }
    }

    /// The live run, while recording or naming.
    pub fn run(&self) -> Option<&Run> {
        match &self.state {
            State::Live { run, .. } => Some(run),
            _ => None,
        }
    }

    /// The frozen run: saved and under review, or restored and not saved.
    pub fn reviewed(&self) -> Option<&RunSnapshot> {
        match &self.state {
            State::Review(snapshot) | State::Recovered(snapshot) => Some(snapshot),
            _ => None,
        }
    }

    pub fn name(&self) -> Option<&str> {
        match &self.state {
            State::Idle => None,
            State::Live { name, .. } => Some(name),
            State::Review(snapshot) | State::Recovered(snapshot) => Some(&snapshot.name),
        }
    }

    /// A live run or an unsaved restored run cannot be replaced.
    fn check_replaceable(&self) -> Result<(), TransitionError> {
        match self.state {
            State::Live { .. } => Err(TransitionError::ActiveRun),
            State::Recovered(_) => Err(TransitionError::UnsavedRun),
            State::Idle | State::Review(_) => Ok(()),
        }
    }

    /// Opens a run that was restored from a recovery file and is not saved.
    pub fn recover(&mut self, restored: RunSnapshot) -> Result<(), TransitionError> {
        self.check_replaceable()?;
        self.state = State::Recovered(restored);
        Ok(())
    }

    /// Discards the restored run and returns to idle.
    pub fn discard_recovered(&mut self) -> Result<(), TransitionError> {
        match self.state {
            State::Recovered(_) => {
                self.state = State::Idle;
                Ok(())
            }
            _ => Err(TransitionError::NoRun),
        }
    }

    /// Starts `run`. Allowed without a run and during review of a saved run.
    pub fn start(&mut self, run: Run) -> Result<(), TransitionError> {
        self.check_replaceable()?;
        self.state = State::Live {
            run,
            name: String::new(),
            naming: false,
        };
        Ok(())
    }

    /// Records a worker update into the live run. Without a live run it does nothing.
    pub fn record(&mut self, update: &Update) -> Result<(), RecordError> {
        match &mut self.state {
            State::Live { run, .. } => run.record(update),
            _ => Ok(()),
        }
    }

    /// Complete measurement: opens the name row. Acquisition continues.
    pub fn complete(&mut self) -> Result<(), TransitionError> {
        match &mut self.state {
            State::Live { naming, .. } if !*naming => {
                *naming = true;
                Ok(())
            }
            _ => Err(TransitionError::NotRecording),
        }
    }

    /// Discards a live run that has no samples and returns to idle. A run with samples
    /// cannot be discarded here.
    pub fn discard_empty(&mut self) -> Result<(), TransitionError> {
        match &self.state {
            State::Live { run, .. } if run.samples().is_empty() => {
                self.state = State::Idle;
                Ok(())
            }
            State::Live { .. } => Err(TransitionError::HasSamples),
            _ => Err(TransitionError::NotRecording),
        }
    }

    /// Cancel on the name row: returns to recording with the samples and the typed name.
    pub fn cancel_naming(&mut self) -> Result<(), TransitionError> {
        match &mut self.state {
            State::Live { naming, .. } if *naming => {
                *naming = false;
                Ok(())
            }
            _ => Err(TransitionError::NotNaming),
        }
    }

    pub fn set_name(&mut self, text: &str) -> Result<(), TransitionError> {
        match &mut self.state {
            State::Live {
                name, naming: true, ..
            } => {
                text.clone_into(name);
                Ok(())
            }
            State::Recovered(snapshot) => {
                text.clone_into(&mut snapshot.name);
                Ok(())
            }
            _ => Err(TransitionError::NotNaming),
        }
    }

    /// Snapshot for a report: the live run at `at` while naming, or the frozen run.
    pub fn snapshot(&self, at: Instant) -> Result<RunSnapshot, TransitionError> {
        let snapshot = match &self.state {
            State::Live {
                run,
                name,
                naming: true,
            } => run.snapshot(name, at),
            State::Live { .. } => return Err(TransitionError::NotNaming),
            State::Review(snapshot) | State::Recovered(snapshot) => snapshot.clone(),
            State::Idle => return Err(TransitionError::NoRun),
        };
        if snapshot.samples.is_empty() {
            return Err(TransitionError::NoSamples);
        }
        Ok(snapshot)
    }

    /// Save measurement: the snapshot to write. The session stays in naming until
    /// [`Session::save_succeeded`]; a failed or canceled save needs no call.
    pub fn begin_save(&self, at: Instant) -> Result<RunSnapshot, TransitionError> {
        match &self.state {
            State::Live { naming: true, .. } | State::Recovered(_) => {}
            _ => return Err(TransitionError::NotNaming),
        }
        let snapshot = self.snapshot(at)?;
        if snapshot.name.trim().is_empty() {
            return Err(TransitionError::NameRequired);
        }
        Ok(snapshot)
    }

    /// Opens a saved run for review. A run that is not saved cannot be replaced.
    pub fn open(&mut self, saved: RunSnapshot) -> Result<(), TransitionError> {
        self.check_replaceable()?;
        self.state = State::Review(saved);
        Ok(())
    }

    /// The snapshot is written. Freeze the run at its final sample and enter review.
    pub fn save_succeeded(&mut self, saved: RunSnapshot) -> Result<(), TransitionError> {
        match self.state {
            State::Live { naming: true, .. } | State::Recovered(_) => {
                self.state = State::Review(saved);
                Ok(())
            }
            _ => Err(TransitionError::NotNaming),
        }
    }
}
