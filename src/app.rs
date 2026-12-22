//! Application state and the main window.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, Color32, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, TextEdit,
    Ui, Vec2,
};

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use crate::awake::{KeepAwake, NoKeepAwake};
use crate::device::{LinkStatus, PortChoice, PortInfo, Sample, Update, Worker};
use crate::dialogs::{DialogAnswer, DialogRequest, FileDialogs, NoDialogs};
use crate::display::{aw_text, elapsed_text, temperature_text};
use crate::measurement::{
    EXPECTED_INTERVAL, MarkerCheck, Phase, RecordError, Run, RunSnapshot, Session, TransitionError,
};
use crate::plot::{self, PlotData, TimeWindow, Viewport, WheelSteps, Zoom};
use crate::protocol::Reading;
use crate::recovery::{self, RecoveryLog, RestoredFile};
use crate::report::{self, Candidate, Outcome, ReportPlan, ReportSelection, Source};
use crate::storage;
use crate::style::{self, Icon};

pub const APP_TITLE: &str = "Water Activity";
/// Smallest window, in points. Below this the name row and the toolbar cannot fit.
pub const MIN_WINDOW: Vec2 = Vec2::new(800.0, 600.0);

const TOOLBAR_HEIGHT: f32 = 56.0;
const READOUT_HEIGHT: f32 = 132.0;
const ACTION_HEIGHT: f32 = 76.0;
const MARGIN: f32 = 24.0;
const BUTTON_HEIGHT: f32 = 40.0;
/// Relative widths of the Aw, temperature, status and elapsed columns.
const COLUMNS: [f32; 4] = [0.22, 0.27, 0.31, 0.20];
/// Duration of the animated change of the visible time range after a zoom step.
pub const ZOOM_ANIMATION: Duration = Duration::from_millis(200);
/// A reading older than this is not shown as the current value.
pub const STALE_AFTER: Duration = Duration::from_secs(5);
/// The `Lost` error after the probe thread ended without a request.
pub const WORKER_STOPPED: &str = "the probe reader stopped; start the program again";

/// A message about the last file operation, shown above the plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
    /// A saved file. The notice is a link that shows it in the file manager.
    pub file: Option<PathBuf>,
}

/// The last confirmed report, without its samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastReport {
    pub name: String,
    /// Number of samples in the report.
    pub samples: usize,
    pub reading: Candidate,
    pub outcome: Outcome,
}

/// The open "PDF report" dialog with its candidates frozen at the click.
struct ReportDialog {
    snapshot: RunSnapshot,
    equilibrium: Candidate,
    current: Candidate,
    chosen: Source,
}

/// A file chooser that is open.
enum Pending {
    Save {
        snapshot: Box<RunSnapshot>,
        answer: mpsc::Receiver<DialogAnswer>,
    },
    Open {
        answer: mpsc::Receiver<DialogAnswer>,
    },
    Pdf {
        selection: Box<ReportSelection>,
        answer: mpsc::Receiver<DialogAnswer>,
    },
}

/// An animated change of the visible duration, from `from` to the viewport's target.
#[derive(Debug, Clone, Copy)]
struct Transition {
    from: Duration,
    started: Instant,
}

/// Probe link state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppState {
    pub connection: ConnectionState,
    /// Path of the open port.
    pub port: Option<String>,
    /// Why no port is open, or why the last open port closed.
    pub link_message: Option<String>,
    /// Latest reading from the open port. Cleared when the port closes.
    pub latest: Option<Sample>,
    /// Error of the last exchange, cleared by the next reading.
    pub fault: Option<String>,
    /// Candidate ports from the last ambiguous discovery.
    pub candidates: Vec<PortInfo>,
}

impl AppState {
    /// The state in which the desktop entry point starts, with or without a probe.
    pub fn startup() -> Self {
        Self {
            connection: ConnectionState::Disconnected,
            port: None,
            link_message: None,
            latest: None,
            fault: None,
            candidates: Vec::new(),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connection != ConnectionState::Disconnected
    }

    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Sample(sample) => {
                self.latest = Some(sample);
                self.fault = None;
            }
            Update::Fault { error, .. } => self.fault = Some(error),
            Update::Suspended { .. } => {}
            Update::Status(LinkStatus::Open { path }) => {
                self.connection = ConnectionState::Connected;
                self.port = Some(path);
                self.link_message = None;
                self.latest = None;
                self.fault = None;
                self.candidates.clear();
            }
            Update::Status(status) => {
                self.connection = ConnectionState::Disconnected;
                self.port = None;
                self.latest = None;
                self.fault = None;
                if let LinkStatus::Ambiguous(ports) = &status {
                    self.candidates = ports.clone();
                }
                self.link_message = Some(describe(&status));
            }
        }
    }
}

fn describe(status: &LinkStatus) -> String {
    match status {
        LinkStatus::Open { path } => format!("Connected on {path}"),
        LinkStatus::NoPort => "No Rotronic USB port found".to_owned(),
        LinkStatus::Ambiguous(_) => "Several probe ports found. Select one.".to_owned(),
        LinkStatus::ListFailed(error) => format!("Cannot list ports: {error}"),
        LinkStatus::CannotOpen { path, error } => format!("Cannot open {path}: {error}"),
        LinkStatus::Lost { path, error, .. } => format!("Connection lost on {path}: {error}"),
    }
}

/// The equilibrium status shown in the readout band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotRecording,
    WaitingForReading,
    SignalInterrupted,
    Stabilizing,
    /// Live: the first equilibrium qualified, and the readings are stable now.
    EquilibriumReached,
    /// Live: the first equilibrium qualified at this time, and a rate is above its limit
    /// now.
    EquilibriumDrifting(Duration),
    /// Live: the first equilibrium qualified at this time. The detector has restarted,
    /// after a gap or after a drift, and has no result yet.
    EquilibriumChecking(Duration),
    /// A frozen run that reached its first equilibrium at this time.
    EquilibriumReachedAt(Duration),
    EquilibriumNotReached,
    /// An opened file whose samples do not support its stored equilibrium.
    EquilibriumDisputed,
    /// An opened file with a method version that this program does not have.
    EquilibriumUnchecked,
}

impl Status {
    pub fn text(self) -> String {
        match self {
            Status::NotRecording => "Not recording".to_owned(),
            Status::WaitingForReading => "Waiting for reading".to_owned(),
            Status::SignalInterrupted => "Signal interrupted".to_owned(),
            Status::Stabilizing => "Stabilizing".to_owned(),
            Status::EquilibriumReached => "Equilibrium reached".to_owned(),
            Status::EquilibriumDrifting(at) => {
                format!("Equilibrium reached at {}, now drifting", elapsed_text(at))
            }
            Status::EquilibriumChecking(at) => {
                format!(
                    "Equilibrium reached at {}, checking again",
                    elapsed_text(at)
                )
            }
            Status::EquilibriumReachedAt(at) => {
                format!("Equilibrium reached at {}", elapsed_text(at))
            }
            Status::EquilibriumNotReached => "Equilibrium not reached".to_owned(),
            Status::EquilibriumDisputed => "Equilibrium does not match the samples".to_owned(),
            Status::EquilibriumUnchecked => "Equilibrium was not checked".to_owned(),
        }
    }

    /// The status of a frozen run.
    fn of_saved(run: &RunSnapshot) -> Self {
        match (run.marker_check, run.first_equilibrium) {
            (MarkerCheck::Differs(_), _) => Status::EquilibriumDisputed,
            (MarkerCheck::Unchecked, _) => Status::EquilibriumUnchecked,
            (MarkerCheck::Confirmed, Some(first)) => Status::EquilibriumReachedAt(first.elapsed),
            (MarkerCheck::Confirmed, None) => Status::EquilibriumNotReached,
        }
    }

    fn icon(self) -> Option<(Icon, Color32)> {
        match self {
            Status::NotRecording => None,
            Status::WaitingForReading | Status::Stabilizing => {
                Some((Icon::Hourglass, style::MUTED))
            }
            Status::SignalInterrupted => Some((Icon::CircleX, style::WARNING)),
            Status::EquilibriumReached | Status::EquilibriumReachedAt(_) => {
                Some((Icon::CircleCheck, style::RED))
            }
            Status::EquilibriumChecking(_) => Some((Icon::Hourglass, style::MUTED)),
            Status::EquilibriumDrifting(_)
            | Status::EquilibriumNotReached
            | Status::EquilibriumDisputed
            | Status::EquilibriumUnchecked => Some((Icon::CircleAlert, style::WARNING)),
        }
    }
}

pub struct WaterActivityApp {
    state: AppState,
    session: Session,
    worker: Option<Worker>,
    choice: PortChoice,
    ports: Vec<PortInfo>,
    focus_name: bool,
    styled: bool,
    viewport: Viewport,
    wheel: WheelSteps,
    /// Plot rectangle of the last frame, for wheel input.
    plot_rect: Option<Rect>,
    transition: Option<Transition>,
    dialogs: Box<dyn FileDialogs>,
    pending: Option<Pending>,
    notice: Option<Notice>,
    last_directory: Option<PathBuf>,
    report: Option<ReportDialog>,
    last_report: Option<LastReport>,
    /// The "Close without saving?" prompt is open.
    close_prompt: bool,
    /// The operator chose to discard the live run and close.
    close_confirmed: bool,
    /// The "Discard the restored measurement?" prompt is open.
    discard_prompt: bool,
    /// The folder for recovery files. `None` writes no recovery file.
    recovery_directory: Option<PathBuf>,
    /// The recovery file of the live run.
    recovery: Option<RecoveryLog>,
    /// The recovery file of the restored run.
    restored: Option<RestoredFile>,
    keep_awake: Box<dyn KeepAwake>,
    /// The request to keep the computer awake, held while a measurement is live.
    awake: Option<Box<dyn std::any::Any>>,
    /// The operator was told that the system refused the present request.
    refusal_shown: bool,
    /// Added to the system clock. Tests move the clock forward because a Windows
    /// `Instant` cannot go back further than the boot of the computer.
    clock_offset: Duration,
    /// Replaces the system clock in tests, so that a slow computer does not change the
    /// age of a reading.
    fixed_clock: Option<Instant>,
}

impl WaterActivityApp {
    /// An app without a probe worker.
    pub fn new() -> Self {
        Self {
            state: AppState::startup(),
            session: Session::new(),
            worker: None,
            choice: PortChoice::Automatic,
            ports: Vec::new(),
            focus_name: false,
            styled: false,
            viewport: Viewport::FullRun,
            wheel: WheelSteps::default(),
            plot_rect: None,
            transition: None,
            dialogs: Box::new(NoDialogs),
            pending: None,
            notice: None,
            last_directory: None,
            report: None,
            last_report: None,
            close_prompt: false,
            close_confirmed: false,
            discard_prompt: false,
            recovery_directory: None,
            recovery: None,
            restored: None,
            keep_awake: Box::new(NoKeepAwake),
            awake: None,
            refusal_shown: false,
            clock_offset: Duration::ZERO,
            fixed_clock: None,
        }
    }

    /// An app that shows the updates of `worker`. `choice` is the worker's start choice.
    pub fn with_worker(worker: Worker, choice: PortChoice, ports: Vec<PortInfo>) -> Self {
        Self {
            worker: Some(worker),
            choice,
            ports,
            ..Self::new()
        }
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Direct access to the workflow, for tests and development tools.
    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    pub fn has_active_measurement(&self) -> bool {
        matches!(self.session.phase(), Phase::Recording | Phase::Naming)
    }

    /// Applies one worker update to the link state and the live run.
    pub fn apply(&mut self, update: Update) {
        // A sample decoded before Start is not part of the run; that error needs no action.
        let recorded = self.session.record(&update);
        if let (Some(log), Some(run)) = (&self.recovery, self.session.run())
            && !matches!(
                recorded,
                Err(RecordError::BeforeStart | RecordError::OutOfOrder)
            )
        {
            log.record(run, &update);
        }
        self.state.apply(update);
        if let Err(
            e @ (RecordError::OtherProbe { .. }
            | RecordError::UnknownProbe { .. }
            | RecordError::UnidentifiedRun { .. }),
        ) = recorded
        {
            self.state.fault = Some(e.to_string());
        }
    }

    /// Start needs an open port and no live run.
    pub fn can_start(&self) -> bool {
        self.state.is_connected() && matches!(self.session.phase(), Phase::Idle | Phase::Review)
    }

    pub fn start_measurement(&mut self) -> Result<(), TransitionError> {
        if !self.state.is_connected() {
            return Err(TransitionError::NotConnected);
        }
        let run = Run::start(
            self.now(),
            chrono::Local::now().fixed_offset(),
            EXPECTED_INTERVAL,
        );
        self.start_run(run.with_suspended_total(crate::clock::suspended_total()))
    }

    /// Starts `run` without the connection check, for tests and development tools.
    pub fn start_run(&mut self, run: Run) -> Result<(), TransitionError> {
        self.session.start(run)?;
        self.viewport = Viewport::FullRun;
        self.wheel.reset();
        self.transition = None;
        self.notice = None;
        if let (Some(directory), Some(run)) = (&self.recovery_directory, self.session.run()) {
            match RecoveryLog::create(directory, run) {
                Ok(log) => self.recovery = Some(log),
                Err(e) => self.report_no_recovery(&e.to_string()),
            }
        }
        Ok(())
    }

    fn report_no_recovery(&mut self, error: &str) {
        self.set_notice(
            format!(
                "A crash or a power loss would lose this measurement: \
                 the recovery file cannot be written ({error})."
            ),
            true,
        );
    }

    /// Keeps a recovery file in `directory` while a run is live. If a file of an earlier
    /// run is there, that run is opened now, so that the operator can save it.
    pub fn enable_recovery(&mut self, directory: PathBuf) {
        if let Some((snapshot, file)) = recovery::restore(&directory) {
            let started = snapshot.started_wall.format("%Y-%m-%d %H:%M");
            let text = format!(
                "The measurement of {started} was not saved. Enter a name and save it, or discard it."
            );
            if self.session.recover(snapshot).is_ok() {
                self.restored = Some(file);
                self.focus_name = true;
                self.set_notice(text, true);
            }
        }
        self.recovery_directory = Some(directory);
    }

    /// Deletes the recovery file: the run is saved or discarded.
    fn end_recovery(&mut self) {
        let live = self.recovery.take().map(RecoveryLog::remove);
        let restored = self.restored.take().map(RestoredFile::remove);
        for result in [live, restored].into_iter().flatten() {
            if let Err(e) = result {
                log::warn!("cannot delete the recovery file: {e}");
            }
        }
    }

    /// The time that the app shows: the system clock plus the test offset.
    pub fn now(&self) -> Instant {
        self.fixed_clock.unwrap_or_else(Instant::now) + self.clock_offset
    }

    /// Moves the clock of the app forward by `by`. For tests that need a run in the past.
    pub fn advance_clock(&mut self, by: Duration) {
        self.clock_offset += by;
    }

    /// Stops the clock of the app at `at`. After that only [`Self::advance_clock`] moves
    /// it. For tests.
    pub fn fix_clock(&mut self, at: Instant) {
        self.fixed_clock = Some(at);
    }

    /// Replaces the file choosers. The desktop entry point installs the native ones.
    pub fn set_dialogs(&mut self, dialogs: Box<dyn FileDialogs>) {
        self.dialogs = dialogs;
    }

    /// Replaces the sleep inhibitor. The desktop entry point installs the system one.
    pub fn set_keep_awake(&mut self, keep_awake: Box<dyn KeepAwake>) {
        self.keep_awake = keep_awake;
    }

    /// True while the app holds a request to keep the computer awake.
    pub fn is_keeping_awake(&self) -> bool {
        self.awake.is_some()
    }

    /// Holds the sleep inhibitor while a measurement is live and releases it after.
    fn update_awake(&mut self) {
        match (self.has_active_measurement(), self.awake.is_some()) {
            (true, false) => {
                self.awake = Some(self.keep_awake.hold());
                self.refusal_shown = false;
            }
            (false, true) => self.awake = None,
            (true, true) if !self.refusal_shown && self.keep_awake.refused() => {
                self.refusal_shown = true;
                self.set_notice(
                    "The computer can go to sleep during this measurement: \
                     the system refused the request to stay awake."
                        .to_owned(),
                    true,
                );
            }
            _ => {}
        }
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    /// True while a file chooser is open.
    pub fn is_choosing_file(&self) -> bool {
        self.pending.is_some()
    }

    pub fn can_save(&self) -> bool {
        self.pending.is_none()
            && matches!(self.session.phase(), Phase::Naming | Phase::Recovered)
            && self.session.name().is_some_and(|n| !n.trim().is_empty())
            && self.unsaved_readings() > 0
    }

    pub fn can_open(&self) -> bool {
        self.pending.is_none() && matches!(self.session.phase(), Phase::Idle | Phase::Review)
    }

    /// Save measurement: snapshots the run at `now`, then asks for a file.
    pub fn save_measurement(&mut self, now: Instant) -> Result<(), TransitionError> {
        if self.pending.is_some() {
            return Ok(());
        }
        let snapshot = self.session.begin_save(now)?;
        let answer = self.dialogs.request(DialogRequest::Save {
            file_name: storage::suggested_file_name(&snapshot.name),
            directory: self.last_directory.clone(),
        });
        self.pending = Some(Pending::Save {
            snapshot: Box::new(snapshot),
            answer,
        });
        Ok(())
    }

    /// Open JSON: asks for a run file. Refused while a measurement is live or a restored
    /// measurement is not saved.
    pub fn open_json(&mut self) -> Result<(), TransitionError> {
        if self.has_active_measurement() {
            return Err(TransitionError::ActiveRun);
        }
        if self.session.phase() == Phase::Recovered {
            return Err(TransitionError::UnsavedRun);
        }
        if self.pending.is_none() {
            let answer = self.dialogs.request(DialogRequest::Open {
                directory: self.last_directory.clone(),
            });
            self.pending = Some(Pending::Open { answer });
        }
        Ok(())
    }

    /// Handles the answer of an open file chooser, if it has arrived.
    pub fn poll_file_dialog(&mut self) {
        let answer = match &self.pending {
            Some(
                Pending::Save { answer, .. }
                | Pending::Open { answer }
                | Pending::Pdf { answer, .. },
            ) => answer.try_recv(),
            None => return,
        };
        let answer = match answer {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Disconnected) => DialogAnswer::Canceled,
        };
        // Canceled or unavailable: the run and the name stay as they are.
        match (self.pending.take(), answer) {
            (Some(Pending::Save { snapshot, .. }), DialogAnswer::Chosen(path)) => {
                self.finish_save(path, *snapshot)
            }
            (Some(Pending::Open { .. }), DialogAnswer::Chosen(path)) => self.finish_open(&path),
            (Some(Pending::Pdf { selection, .. }), DialogAnswer::Chosen(path)) => {
                self.finish_pdf(path, &selection)
            }
            (_, DialogAnswer::Unavailable(reason)) => self.set_notice(reason, true),
            (_, DialogAnswer::Canceled) | (None, DialogAnswer::Chosen(_)) => {}
        }
    }

    fn finish_save(&mut self, chosen: PathBuf, snapshot: RunSnapshot) {
        let result = storage::destination(&chosen, "json").and_then(|destination| {
            destination
                .write(storage::to_json(&snapshot).as_bytes())
                .map(|()| destination.path.clone())
                .map_err(|e| (destination.path, e))
        });
        match result {
            Ok(path) => {
                self.remember_directory(&path);
                match self.session.save_succeeded(snapshot) {
                    Ok(()) => {
                        self.end_recovery();
                        self.set_saved_notice(format!("Saved as {}", file_name(&path)), &path);
                    }
                    Err(e) => self.set_notice(format!("Saved, but {e}"), true),
                }
            }
            Err((path, e)) => self.set_notice(
                format!(
                    "Not saved: {e}. The measurement is still open. File: {}",
                    file_name(&path)
                ),
                true,
            ),
        }
    }

    fn finish_open(&mut self, path: &Path) {
        match storage::open_file(path) {
            Ok(saved) => match self.session.open(saved) {
                Ok(()) => {
                    self.remember_directory(path);
                    self.viewport = Viewport::FullRun;
                    self.transition = None;
                    let name = file_name(path);
                    let check = self
                        .session
                        .reviewed()
                        .and_then(|s| crate::display::marker_warning(s.marker_check));
                    match check {
                        Some(warning) => self.set_notice(format!("{warning} File: {name}"), true),
                        None => self.set_notice(format!("Opened {name}"), false),
                    }
                }
                Err(e) => self.set_notice(format!("Cannot open: {e}"), true),
            },
            Err(e) => {
                self.set_notice(format!("Not opened: {e}. File: {}", file_name(path)), true);
            }
        }
    }

    fn finish_pdf(&mut self, chosen: PathBuf, selection: &ReportSelection) {
        let result = storage::destination(&chosen, "pdf").and_then(|destination| {
            let bytes = crate::pdf::render(selection, chrono::Local::now().fixed_offset());
            destination
                .write(&bytes)
                .map(|()| destination.path.clone())
                .map_err(|e| (destination.path, e))
        });
        match result {
            Ok(path) => {
                self.remember_directory(&path);
                self.set_saved_notice(format!("PDF saved as {}", file_name(&path)), &path);
            }
            Err((path, e)) => self.set_notice(
                format!("PDF not saved: {e}. File: {}", file_name(&path)),
                true,
            ),
        }
    }

    fn remember_directory(&mut self, path: &Path) {
        self.last_directory = path.parent().map(Path::to_path_buf);
    }

    fn set_notice(&mut self, text: String, error: bool) {
        self.notice = Some(Notice {
            text,
            error,
            file: None,
        });
    }

    fn set_saved_notice(&mut self, text: String, file: &Path) {
        self.notice = Some(Notice {
            text,
            error: false,
            file: Some(file.to_path_buf()),
        });
    }

    /// Opens the folder of the file in the last notice, as a click on it does.
    pub fn reveal_saved_file(&mut self) {
        let Some(file) = self.notice.as_ref().and_then(|n| n.file.clone()) else {
            return;
        };
        if let Err(e) = self.dialogs.reveal(&file) {
            self.set_notice(format!("Cannot open the folder: {e}"), true);
        }
    }

    /// PDF report is available in the name row with a name and a reading, and in review.
    pub fn can_report(&self) -> bool {
        self.pending.is_none()
            && self.report.is_none()
            && match self.session.phase() {
                Phase::Naming | Phase::Recovered => self.can_save(),
                Phase::Review => true,
                _ => false,
            }
    }

    /// PDF report: takes the snapshot at `now`, compares the two pairs, and either
    /// opens the dialog or selects the reading directly.
    pub fn request_report(&mut self, now: Instant) -> Result<(), TransitionError> {
        let phase = self.session.phase();
        if matches!(phase, Phase::Naming | Phase::Recovered)
            && self.session.name().is_none_or(|n| n.trim().is_empty())
        {
            return Err(TransitionError::NameRequired);
        }
        let snapshot = self.session.snapshot(now)?;
        let plan = if matches!(phase, Phase::Review | Phase::Recovered) {
            report::plan_review(snapshot)
        } else {
            report::plan(snapshot)
        };
        match plan.ok_or(TransitionError::NoSamples)? {
            ReportPlan::Direct(selection) => self.deliver(selection),
            ReportPlan::Choose {
                snapshot,
                equilibrium,
                current,
            } => {
                self.report = Some(ReportDialog {
                    snapshot,
                    equilibrium,
                    current,
                    // The later reading can be far from equilibrium.
                    chosen: equilibrium.source,
                });
            }
        }
        Ok(())
    }

    /// The candidates and the selected source while the dialog is open.
    pub fn report_dialog(&self) -> Option<(Candidate, Candidate, Source)> {
        self.report
            .as_ref()
            .map(|d| (d.equilibrium, d.current, d.chosen))
    }

    pub fn choose_report_source(&mut self, source: Source) {
        if let Some(dialog) = &mut self.report {
            dialog.chosen = source;
        }
    }

    /// Cancel, Escape or close: discards the pending export.
    pub fn cancel_report(&mut self) {
        self.report = None;
    }

    /// Generate PDF: confirms the selected pair.
    pub fn generate_report(&mut self) {
        if let Some(dialog) = self.report.take() {
            let chosen = match dialog.chosen {
                Source::AtEquilibrium => dialog.equilibrium,
                Source::AtReportRequest | Source::AtEndOfRun => dialog.current,
            };
            self.deliver(report::choose(dialog.snapshot, chosen));
        }
    }

    /// The last confirmed report.
    pub fn last_report(&self) -> Option<&LastReport> {
        self.last_report.as_ref()
    }

    /// Asks where to save the PDF for a confirmed selection. A selection that the
    /// report cannot print faithfully gets an error notice and no file chooser.
    fn deliver(&mut self, selection: ReportSelection) {
        if let Err(e) = crate::pdf::check(&selection) {
            self.set_notice(format!("Cannot make the PDF report: {e}."), true);
            return;
        }
        let answer = self.dialogs.request(DialogRequest::SavePdf {
            file_name: storage::suggested_name(&selection.snapshot.name, "pdf"),
            directory: self.last_directory.clone(),
        });
        self.last_report = Some(LastReport {
            name: selection.snapshot.name.clone(),
            samples: selection.snapshot.samples.len(),
            reading: selection.reading,
            outcome: selection.outcome,
        });
        self.pending = Some(Pending::Pdf {
            selection: Box::new(selection),
            answer,
        });
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// The plus or minus action of the buttons and the wheel, at clock time `now`.
    pub fn zoom(&mut self, direction: Zoom, now: Instant) {
        let end = self.elapsed(now).unwrap_or_default();
        self.set_viewport(self.viewport.zoom(end, direction), now);
    }

    pub fn full_run(&mut self, now: Instant) {
        self.set_viewport(Viewport::FullRun, now);
    }

    fn set_viewport(&mut self, viewport: Viewport, now: Instant) {
        if viewport != self.viewport {
            let shown = self.displayed_window(now);
            self.transition = Some(Transition {
                from: shown.end - shown.start,
                started: now,
            });
            self.viewport = viewport;
        }
    }

    /// The exact visible range of the viewport at `now`.
    pub fn target_window(&self, now: Instant) -> TimeWindow {
        self.viewport.window(self.right_edge(now))
    }

    /// The drawn range: the target, or during [`ZOOM_ANIMATION`] a duration between the
    /// previous and the target duration. The right edge is always the run's end.
    pub fn displayed_window(&self, now: Instant) -> TimeWindow {
        let target = self.target_window(now);
        let Some(transition) = self.transition else {
            return target;
        };
        let progress = now
            .saturating_duration_since(transition.started)
            .as_secs_f64()
            / ZOOM_ANIMATION.as_secs_f64();
        if progress >= 1.0 {
            return target;
        }
        let eased = 1.0 - (1.0 - progress).powi(3);
        let from = transition.from.as_secs_f64();
        let to = (target.end - target.start).as_secs_f64();
        let duration = Duration::from_secs_f64((from + (to - from) * eased).max(0.0));
        TimeWindow {
            start: target.end.saturating_sub(duration),
            end: target.end,
        }
    }

    fn right_edge(&self, now: Instant) -> Duration {
        match (self.session.run(), self.session.reviewed()) {
            (Some(run), _) => run.elapsed_at(now),
            (None, Some(saved)) => saved.end,
            (None, None) => Duration::ZERO,
        }
    }

    /// Applies wheel events: one notch over the plot is one zoom step.
    fn handle_wheel(&mut self, ctx: &egui::Context, now: Instant) {
        // The modal dialog owns input while it is open.
        let over_plot = match (self.plot_rect, ctx.pointer_hover_pos()) {
            _ if self.report.is_some() || self.close_prompt || self.discard_prompt => false,
            (Some(rect), Some(pointer)) => rect.contains(pointer),
            _ => false,
        };
        if !over_plot {
            self.wheel.reset();
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let steps = self.wheel.steps(&events);
        let direction = if steps > 0 { Zoom::In } else { Zoom::Out };
        for _ in 0..steps.unsigned_abs() {
            self.zoom(direction, now);
        }
    }

    /// Complete measurement: opens the name row. A run without any reading has
    /// nothing to save, so it is discarded and the app returns to idle.
    pub fn complete_measurement(&mut self) -> Result<(), TransitionError> {
        if self.session.run().is_some_and(|r| r.samples().is_empty()) {
            self.session.discard_empty()?;
            self.end_recovery();
            self.set_notice(
                "No reading was recorded. The measurement was discarded.".to_owned(),
                true,
            );
            return Ok(());
        }
        self.session.complete()?;
        self.focus_name = true;
        Ok(())
    }

    /// Number of readings that a window close would lose: those of a live or a restored
    /// run.
    pub fn unsaved_readings(&self) -> usize {
        match (self.session.run(), self.session.reviewed()) {
            (Some(run), _) => run.samples().len(),
            (None, Some(run)) if self.session.phase() == Phase::Recovered => run.samples.len(),
            _ => 0,
        }
    }

    /// A request to close the window. Returns `true` if the window may close. With
    /// unsaved readings it opens the "Close without saving?" prompt and returns `false`.
    pub fn request_close(&mut self) -> bool {
        if self.close_confirmed || self.unsaved_readings() == 0 {
            self.end_recovery();
            return true;
        }
        self.close_prompt = true;
        false
    }

    pub fn is_close_prompt_open(&self) -> bool {
        self.close_prompt
    }

    /// "Return to measurement" in the close prompt: the run continues unchanged.
    pub fn keep_measuring(&mut self) {
        self.close_prompt = false;
    }

    /// "Close without saving" in the close prompt: the next close request succeeds.
    pub fn discard_and_close(&mut self) {
        self.close_prompt = false;
        self.close_confirmed = true;
        self.end_recovery();
    }

    /// "Discard" for a restored run: opens the "Discard the restored measurement?" prompt.
    pub fn request_discard(&mut self) {
        self.discard_prompt = self.session.phase() == Phase::Recovered;
    }

    pub fn is_discard_prompt_open(&self) -> bool {
        self.discard_prompt
    }

    /// "Discard measurement" in the prompt: deletes the restored run and its file.
    pub fn discard_restored(&mut self) -> Result<(), TransitionError> {
        self.discard_prompt = false;
        self.session.discard_recovered()?;
        self.end_recovery();
        self.notice = None;
        self.viewport = Viewport::FullRun;
        self.transition = None;
        Ok(())
    }

    pub fn cancel_naming(&mut self) -> Result<(), TransitionError> {
        self.session.cancel_naming()
    }

    /// The pair shown in the readouts. `None` when no current valid reading exists. A
    /// reading older than [`STALE_AFTER`] is not current.
    pub fn current_reading(&self) -> Option<&Reading> {
        match self.session.phase() {
            Phase::Idle => {
                let latest = self.state.latest.as_ref()?;
                let age = self.now().saturating_duration_since(latest.at);
                (age <= STALE_AFTER).then_some(&latest.reading)
            }
            Phase::Recording | Phase::Naming => {
                let run = self.session.run()?;
                if run.open_gap().is_some() || !self.state.is_connected() || self.is_stale(run) {
                    return None;
                }
                run.last_sample().map(|s| &s.reading)
            }
            Phase::Review | Phase::Recovered => {
                self.session.reviewed()?.last_sample().map(|s| &s.reading)
            }
        }
    }

    /// True if the last sample of the live run is too old to be current. The worker sends
    /// a sample or a fault more often, unless it stopped or a driver call does not return.
    fn is_stale(&self, run: &Run) -> bool {
        run.last_sample()
            .is_some_and(|s| run.elapsed_at(self.now()).saturating_sub(s.elapsed) > STALE_AFTER)
    }

    pub fn status(&self) -> Status {
        match self.session.phase() {
            Phase::Idle => Status::NotRecording,
            Phase::Recording | Phase::Naming => {
                let Some(run) = self.session.run() else {
                    return Status::NotRecording;
                };
                if run.open_gap().is_some() || self.is_stale(run) {
                    Status::SignalInterrupted
                } else if let Some(first) = run.first_equilibrium() {
                    let now = run.stability();
                    if now.stable {
                        Status::EquilibriumReached
                    } else if now.aw_slope.is_some() && now.eligible_since.is_none() {
                        Status::EquilibriumDrifting(first.elapsed)
                    } else {
                        Status::EquilibriumChecking(first.elapsed)
                    }
                } else if run.samples().is_empty() {
                    Status::WaitingForReading
                } else if self.session.phase() == Phase::Naming {
                    Status::EquilibriumNotReached
                } else {
                    Status::Stabilizing
                }
            }
            Phase::Review | Phase::Recovered => self
                .session
                .reviewed()
                .map_or(Status::NotRecording, Status::of_saved),
        }
    }

    pub fn elapsed(&self, now: Instant) -> Option<Duration> {
        match self.session.phase() {
            Phase::Idle => None,
            Phase::Recording | Phase::Naming => self.session.run().map(|r| r.elapsed_at(now)),
            Phase::Review | Phase::Recovered => self.session.reviewed().map(|s| s.end),
        }
    }

    /// The samples, gaps, marker and displayed window for the plot.
    pub fn plot_data(&self, now: Instant) -> PlotData<'_> {
        let window = self.displayed_window(now);
        match (self.session.run(), self.session.reviewed()) {
            (Some(run), _) => PlotData {
                samples: run.samples(),
                gaps: run.gaps(),
                equilibrium: run.first_equilibrium(),
                window,
            },
            (None, Some(saved)) => PlotData {
                samples: &saved.samples,
                gaps: &saved.gaps,
                equilibrium: saved.first_equilibrium,
                window,
            },
            (None, None) => PlotData {
                samples: &[],
                gaps: &[],
                equilibrium: None,
                window,
            },
        }
    }

    fn select(&mut self, choice: PortChoice) {
        if choice != self.choice {
            if let Some(worker) = &self.worker {
                worker.select(choice.clone());
            }
            self.choice = choice;
        }
    }

    /// Draws the main window. Kept separate from `eframe::App::ui` so tests can run it headlessly.
    pub fn show(&mut self, ui: &mut Ui) {
        if !self.styled {
            // Fonts set here are available from the next frame.
            style::install(ui.ctx());
            self.styled = true;
            ui.ctx().request_repaint();
            return;
        }
        // Before the queue is read, so that no update of a stopped worker is lost.
        let stopped = self.worker.as_ref().is_some_and(Worker::has_stopped);
        let updates = self.worker.as_ref().map(Worker::drain).unwrap_or_default();
        for update in updates {
            self.apply(update);
        }
        if stopped {
            self.worker = None;
            let path = self.state.port.clone();
            self.apply(Update::Status(LinkStatus::Lost {
                at: self.now(),
                path: path.unwrap_or_else(|| "the probe".to_owned()),
                error: WORKER_STOPPED.to_owned(),
            }));
        }
        if let Some(error) = self.recovery.as_ref().and_then(RecoveryLog::take_error) {
            self.report_no_recovery(&error);
        }
        // After the updates, so a reading that arrived with the close request counts.
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && !self.request_close() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if self.has_active_measurement() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        } else if self.state.latest.is_some() {
            // Without new updates, an old reading must still become a dash.
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let now = self.now();
        self.poll_file_dialog();
        self.update_awake();
        if self.pending.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        self.handle_wheel(&ui.ctx().clone(), now);
        if self
            .transition
            .is_some_and(|t| now < t.started + ZOOM_ANIMATION)
        {
            ui.ctx().request_repaint();
        }

        let band = |fill| {
            Frame::new()
                .fill(fill)
                .inner_margin(Margin::symmetric(MARGIN as i8, 0))
        };
        egui::Panel::top("toolbar")
            .exact_size(TOOLBAR_HEIGHT)
            .frame(band(style::BACKGROUND))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("actions")
            .exact_size(ACTION_HEIGHT)
            .frame(band(style::BACKGROUND))
            .show(ui, |ui| self.action_row(ui));
        egui::Panel::bottom("readouts")
            .exact_size(READOUT_HEIGHT)
            .frame(Frame::new().fill(style::BACKGROUND))
            .show(ui, |ui| self.readouts(ui));
        egui::CentralPanel::default()
            .frame(band(style::BACKGROUND))
            .show(ui, |ui| {
                ui.add_space(10.0);
                self.time_controls(ui, now);
                let (_, rect) = plot::draw(ui, self.plot_data(now));
                self.plot_rect = Some(rect);
            });
        if self.report.is_some() {
            self.report_modal(&ctx);
        }
        if self.close_prompt {
            self.close_modal(&ctx);
        } else if self.discard_prompt {
            self.discard_modal(&ctx);
        }
    }

    fn time_controls(&mut self, ui: &mut Ui, now: Instant) {
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), BUTTON_HEIGHT),
            Layout::right_to_left(Align::Center),
            |ui| {
                let full = secondary_text("Full run").min_size(Vec2::new(0.0, BUTTON_HEIGHT));
                if ui.add(full).on_hover_text("Show the whole run").clicked() {
                    self.full_run(now);
                }
                let square = Vec2::splat(BUTTON_HEIGHT);
                let plus = Button::image(Icon::Plus.image(style::TEXT, style::ICON_SIZE))
                    .fill(style::FIELD)
                    .stroke(Stroke::new(1.0, style::DIVIDER))
                    .min_size(square);
                if ui
                    .add(plus)
                    .on_hover_text("Shorter time range (scroll up over the graph)")
                    .clicked()
                {
                    self.zoom(Zoom::In, now);
                }
                let minus = Button::image(Icon::Minus.image(style::TEXT, style::ICON_SIZE))
                    .fill(style::FIELD)
                    .stroke(Stroke::new(1.0, style::DIVIDER))
                    .min_size(square);
                if ui
                    .add(minus)
                    .on_hover_text("Longer time range (scroll down over the graph)")
                    .clicked()
                {
                    self.zoom(Zoom::Out, now);
                }
                ui.add_space(8.0);
                ui.label("Time range");
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if self.pending.is_none()
                        && let Some(notice) = self.notice.as_ref().filter(|n| n.file.is_some())
                    {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        let path = notice.file.as_deref().unwrap_or(Path::new(""));
                        let link = ui
                            .add(egui::Link::new(RichText::new(notice.text.clone())))
                            .on_hover_text(format!("Open the folder of {}", path.display()));
                        if link.clicked() {
                            self.reveal_saved_file();
                        }
                        return;
                    }
                    let (text, color) = if self.pending.is_some() {
                        ("Choose a file in the dialog".to_owned(), style::MUTED)
                    } else if let Some(notice) = &self.notice {
                        let color = if notice.error {
                            style::RED
                        } else {
                            style::MUTED
                        };
                        (notice.text.clone(), color)
                    } else {
                        return;
                    };
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                });
            },
        );
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let full = ui.max_rect().expand2(Vec2::new(MARGIN, 0.0));
        ui.painter().hline(
            full.x_range(),
            full.bottom() - 0.5,
            Stroke::new(1.0, style::DIVIDER),
        );
        let rect = ui.max_rect();
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let open = right
            .add_enabled(
                self.can_open(),
                Button::image_and_text(
                    Icon::FolderOpen.image(style::TEXT, style::ICON_SIZE),
                    "Open JSON",
                )
                .frame(false),
            )
            .on_disabled_hover_text("Save or cancel the current measurement first");
        if open.clicked() {
            let _ = self.open_json();
        }
        right.add_space(4.0);
        vertical_divider(&mut right, 24.0);
        right.add_space(4.0);
        self.port_selector(&mut right);
        let used = right.min_rect().width();

        let left = Rect::from_min_max(
            rect.min,
            egui::pos2(rect.right() - used - 16.0, rect.bottom()),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(left)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let (bar, _) = ui.allocate_exact_size(Vec2::new(5.0, 24.0), Sense::hover());
                ui.painter().rect_filled(bar, 0.0, style::RED);
                ui.label(RichText::new(APP_TITLE).font(style::bold(style::TITLE_SIZE)));
                ui.add_space(8.0);
                vertical_divider(ui, 24.0);
                ui.add_space(8.0);
                ui.add(Icon::Usb.image(style::TEXT, style::ICON_SIZE));
                let device = self
                    .state
                    .latest
                    .as_ref()
                    .and_then(|s| s.reading.device_name().map(str::to_owned));
                let (device, dot) = match (&self.state.port, device) {
                    (Some(_), Some(name)) if self.state.fault.is_none() => (name, style::CONNECTED),
                    (Some(path), _) => (path.clone(), style::WARNING),
                    (None, _) => ("No probe".to_owned(), style::DIVIDER),
                };
                ui.label(device);
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 6.0, dot);
                let message = self
                    .state
                    .fault
                    .as_ref()
                    .or(self.state.link_message.as_ref());
                if let Some(message) = message {
                    ui.add(egui::Label::new(RichText::new(message).color(style::MUTED)).truncate());
                }
            },
        );
    }

    fn port_selector(&mut self, ui: &mut Ui) {
        let label = |choice: &PortChoice| match choice {
            PortChoice::Automatic => "Port: Automatic".to_owned(),
            PortChoice::Path(path) => format!("Port: {path}"),
        };
        let mut names: Vec<String> = self.ports.iter().map(|p| p.name.clone()).collect();
        for port in &self.state.candidates {
            if !names.contains(&port.name) {
                names.push(port.name.clone());
            }
        }
        let mut selected = self.choice.clone();
        let response = ui.menu_button(label(&selected), |ui| {
            if ui
                .selectable_label(selected == PortChoice::Automatic, "Automatic")
                .clicked()
            {
                selected = PortChoice::Automatic;
                ui.close();
            }
            for name in names {
                let choice = PortChoice::Path(name.clone());
                if ui.selectable_label(selected == choice, name).clicked() {
                    selected = choice;
                    ui.close();
                }
            }
        });
        if response.response.clicked() {
            self.ports = crate::device::list_ports().unwrap_or_default();
        }
        self.select(selected);
    }

    fn readouts(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let painter = ui.painter().clone();
        let line = Stroke::new(1.0, style::DIVIDER);
        painter.hline(rect.x_range(), rect.top() + 0.5, line);
        painter.hline(rect.x_range(), rect.bottom() - 0.5, line);

        let reading = self.current_reading().cloned();
        let elapsed = self.elapsed(self.now());
        let status = self.status();
        let mut left = rect.left();
        for (column, fraction) in COLUMNS.iter().enumerate() {
            let width = rect.width() * fraction;
            let cell = Rect::from_min_size(
                egui::pos2(left, rect.top()),
                Vec2::new(width, rect.height()),
            );
            if column > 0 {
                painter.vline(
                    left,
                    egui::Rangef::new(rect.top() + 22.0, rect.bottom() - 22.0),
                    line,
                );
            }
            left += width;
            let inner = cell.shrink2(Vec2::new(MARGIN + 8.0, 14.0));
            let mut cell_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::top_down(Align::Min)),
            );
            let ui = &mut cell_ui;
            ui.spacing_mut().item_spacing.y = 0.0;
            match column {
                0 => readout(
                    ui,
                    "Aw",
                    reading.as_ref().map(|r| aw_text(r.aw)),
                    style::RED,
                ),
                1 => readout(
                    ui,
                    "Temperature",
                    reading.as_ref().map(|r| temperature_text(r.temperature_c)),
                    style::BLUE,
                ),
                2 => {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if let Some((icon, color)) = status.icon() {
                            ui.add(icon.image(color, 30.0));
                        }
                        let color = if status == Status::NotRecording {
                            style::MUTED
                        } else {
                            style::TEXT
                        };
                        let text = status.text();
                        let size = if text.len() > LONG_STATUS {
                            style::BODY_SIZE
                        } else {
                            style::STATUS_SIZE
                        };
                        // A narrow column wraps the status onto more lines.
                        let label = ui.add(
                            egui::Label::new(
                                RichText::new(text).font(style::bold(size)).color(color),
                            )
                            .wrap(),
                        );
                        let warning = self
                            .session
                            .reviewed()
                            .and_then(|s| crate::display::marker_warning(s.marker_check));
                        if let Some(warning) = warning {
                            label.on_hover_text(warning);
                        }
                    });
                }
                _ => readout(ui, "Elapsed", elapsed.map(elapsed_text), style::TEXT),
            }
        }
    }

    fn action_row(&mut self, ui: &mut Ui) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match self.session.phase() {
                Phase::Idle | Phase::Review => {
                    let start = ui
                        .add_enabled(self.can_start(), primary(Icon::Play, "Start measurement"))
                        .on_disabled_hover_text("Connect the probe to start a measurement");
                    if start.clicked() {
                        let _ = self.start_measurement();
                    }
                    if self.session.phase() == Phase::Review {
                        let pdf = ui.add_enabled(
                            self.can_report(),
                            secondary(Icon::FileText, "PDF report"),
                        );
                        if pdf.clicked() {
                            let _ = self.request_report(self.now());
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label("Sample name");
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(self.session.name().unwrap_or_default())
                                    .font(style::bold(style::BODY_SIZE)),
                            );
                        });
                    }
                }
                Phase::Recording => {
                    if ui
                        .add(primary(Icon::Check, "Complete measurement"))
                        .clicked()
                    {
                        let _ = self.complete_measurement();
                    }
                }
                Phase::Naming | Phase::Recovered => self.name_row(ui),
            }
        });
    }

    fn name_row(&mut self, ui: &mut Ui) {
        let restored = self.session.phase() == Phase::Recovered;
        let cancel = Button::new(if restored { "Discard" } else { "Cancel" })
            .frame(false)
            .min_size(Vec2::new(0.0, BUTTON_HEIGHT));
        if ui.add_enabled(self.pending.is_none(), cancel).clicked() {
            if restored {
                self.request_discard();
            } else {
                let _ = self.cancel_naming();
            }
            return;
        }
        ui.add_space(8.0);
        let pdf = ui
            .add_enabled(self.can_report(), secondary(Icon::FileText, "PDF report"))
            .on_disabled_hover_text("Enter a sample name; at least one reading is needed");
        if pdf.clicked() {
            let _ = self.request_report(self.now());
        }
        let save = ui
            .add_enabled(self.can_save(), primary(Icon::Save, "Save measurement"))
            .on_disabled_hover_text("Enter a sample name; at least one reading is needed");
        if save.clicked() {
            let _ = self.save_measurement(self.now());
        }
        ui.add_space(16.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.label("Sample name");
            ui.add_space(12.0);
            let mut name = self.session.name().unwrap_or_default().to_owned();
            let field = ui.add_enabled(
                self.pending.is_none(),
                TextEdit::singleline(&mut name)
                    .id_salt("sample-name")
                    .desired_width(ui.available_width())
                    .vertical_align(Align::Center)
                    .margin(Margin::symmetric(12, 9)),
            );
            if self.focus_name {
                field.request_focus();
                self.focus_name = false;
            }
            if field.changed() {
                let _ = self.session.set_name(&name);
            }
        });
    }
}

impl WaterActivityApp {
    fn close_modal(&mut self, ctx: &egui::Context) {
        let text = format!(
            "The measurement has {} readings that are not saved. \
             Return to the measurement to save it or make a PDF report.",
            self.unsaved_readings()
        );
        let answer = confirm_modal(
            ctx,
            "Close without saving?",
            &text,
            "Return to measurement",
            "Close without saving",
        );
        match answer {
            Some(Confirm::Discard) => {
                self.discard_and_close();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(Confirm::Keep) => self.keep_measuring(),
            None => {}
        }
    }

    fn discard_modal(&mut self, ctx: &egui::Context) {
        let text = format!(
            "The restored measurement has {} readings that are not saved. \
             You cannot restore it again after you discard it.",
            self.unsaved_readings()
        );
        let answer = confirm_modal(
            ctx,
            "Discard the restored measurement?",
            &text,
            "Keep measurement",
            "Discard measurement",
        );
        match answer {
            Some(Confirm::Discard) => {
                let _ = self.discard_restored();
            }
            Some(Confirm::Keep) => self.discard_prompt = false,
            None => {}
        }
    }

    fn report_modal(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &self.report else {
            return;
        };
        let rows = report::row_texts(&dialog.equilibrium, &dialog.current);
        let candidates = [dialog.equilibrium, dialog.current];
        let mut chosen = dialog.chosen;
        let mut close = false;
        let mut generate = false;
        let frame = Frame::window(&ctx.global_style())
            .fill(style::BACKGROUND)
            .inner_margin(Margin::same(0));
        let response = egui::Modal::new(egui::Id::new("pdf-report"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(720.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                // Title bar.
                Frame::new()
                    .inner_margin(Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (bar, _) =
                                ui.allocate_exact_size(Vec2::new(5.0, 24.0), Sense::hover());
                            ui.painter().rect_filled(bar, 0.0, style::RED);
                            ui.label(
                                RichText::new("PDF report").font(style::bold(style::TITLE_SIZE)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let x = Button::image(Icon::X.image(style::TEXT, style::ICON_SIZE))
                                    .frame(false);
                                if ui.add(x).on_hover_text("Close").clicked() {
                                    close = true;
                                }
                            });
                        });
                    });
                let full = ui.max_rect();
                ui.painter().hline(
                    full.x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0, style::DIVIDER),
                );
                Frame::new()
                    .inner_margin(Margin::symmetric(24, 18))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.label(
                            RichText::new("Which readings should the PDF use?")
                                .font(style::bold(24.0)),
                        );
                        ui.add_space(10.0);
                        let table = egui::FontId::proportional(20.0);
                        egui::Grid::new("report-candidates")
                            .num_columns(4)
                            .spacing(Vec2::new(40.0, 16.0))
                            .min_col_width(90.0)
                            .show(ui, |ui| {
                                for header in ["Reading", "Elapsed", "Aw", "Temperature"] {
                                    ui.label(RichText::new(header).font(table.clone()));
                                }
                                ui.end_row();
                                for (candidate, (aw, temperature)) in candidates.iter().zip(&rows) {
                                    let text = |t: &str| RichText::new(t).font(table.clone());
                                    let label = text(candidate.source.label());
                                    let name = candidate.source.label();
                                    if radio(ui, chosen == candidate.source, label, name).clicked()
                                    {
                                        chosen = candidate.source;
                                    }
                                    ui.label(text(&elapsed_text(candidate.elapsed)));
                                    ui.label(text(aw));
                                    ui.label(text(temperature).color(style::BLUE));
                                    ui.end_row();
                                }
                            });
                        ui.add_space(16.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let go =
                                Button::new(RichText::new("Generate PDF").color(Color32::WHITE))
                                    .fill(style::RED)
                                    .min_size(Vec2::new(0.0, BUTTON_HEIGHT));
                            if ui.add(go).clicked() {
                                generate = true;
                            }
                            let cancel =
                                secondary_text("Cancel").min_size(Vec2::new(0.0, BUTTON_HEIGHT));
                            if ui.add(cancel).clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if response.should_close() {
            close = true;
        }
        self.choose_report_source(chosen);
        if generate {
            self.generate_report();
        } else if close {
            self.cancel_report();
        }
    }
}

enum Confirm {
    Keep,
    Discard,
}

/// A prompt with a highlighted button that keeps the measurement and a second button that
/// discards it. Escape and a click outside keep it. `None` while the prompt is open.
fn confirm_modal(
    ctx: &egui::Context,
    title: &str,
    text: &str,
    keep: &str,
    discard: &str,
) -> Option<Confirm> {
    let mut answer = None;
    let frame = Frame::window(&ctx.global_style())
        .fill(style::BACKGROUND)
        .inner_margin(Margin::same(24));
    let response = egui::Modal::new(egui::Id::new("confirm-prompt"))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(520.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.label(RichText::new(title).font(style::bold(24.0)));
            ui.label(text);
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let back = Button::new(RichText::new(keep).color(Color32::WHITE))
                    .fill(style::RED)
                    .min_size(Vec2::new(0.0, BUTTON_HEIGHT));
                if ui.add(back).clicked() {
                    answer = Some(Confirm::Keep);
                }
                let close = secondary_text(discard).min_size(Vec2::new(0.0, BUTTON_HEIGHT));
                if ui.add(close).clicked() {
                    answer = Some(Confirm::Discard);
                }
            });
        });
    if answer.is_none() && response.should_close() {
        answer = Some(Confirm::Keep);
    }
    answer
}

/// The name of `path` without its folder, for a one-line message.
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// A radio button in the approved style: grey ring, red ring and dot when selected.
/// `name` is the text for a screen reader.
fn radio(ui: &mut Ui, selected: bool, text: RichText, name: &str) -> egui::Response {
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let size = Vec2::new(28.0 + 12.0 + galley.size().x, galley.size().y.max(28.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let centre = egui::pos2(rect.left() + 14.0, rect.center().y);
    let ring = if selected { style::RED } else { style::MUTED };
    ui.painter()
        .circle(centre, 12.0, style::FIELD, Stroke::new(2.0, ring));
    if selected {
        ui.painter().circle_filled(centre, 6.5, style::RED);
    }
    if response.has_focus() {
        ui.painter().circle_stroke(
            centre,
            15.0,
            Stroke::new(1.0, style::RED.gamma_multiply(0.5)),
        );
    }
    let text_pos = egui::pos2(rect.left() + 40.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(text_pos, galley, style::TEXT);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, name)
    });
    response
}

fn vertical_divider(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, height), Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range(),
        Stroke::new(1.0, style::DIVIDER),
    );
}

/// A label above a large value. A missing value is a dash, never an old number.
fn readout(ui: &mut Ui, label: &str, value: Option<String>, color: Color32) {
    ui.label(label);
    let (text, color) = match value {
        Some(text) => (text, color),
        None => ("—".to_owned(), style::MUTED),
    };
    let size = fit_size(ui, &text, style::READOUT_SIZE, MIN_READOUT_SIZE);
    ui.add(
        egui::Label::new(RichText::new(text).font(style::bold(size)).color(color))
            .wrap_mode(egui::TextWrapMode::Extend),
    );
}

/// A status text with more bytes than this uses the body size.
const LONG_STATUS: usize = 24;

/// Smallest size a readout value shrinks to in a narrow window.
const MIN_READOUT_SIZE: f32 = 20.0;

/// The largest bold font size up to `max` at which `text` fits the available width.
fn fit_size(ui: &Ui, text: &str, max: f32, min: f32) -> f32 {
    let width = ui
        .fonts_mut(|f| f.layout_no_wrap(text.to_owned(), style::bold(max), Color32::BLACK))
        .size()
        .x;
    let available = ui.available_width();
    if width <= available || width <= 0.0 {
        max
    } else {
        (max * available / width).floor().max(min)
    }
}

fn primary(icon: Icon, text: &str) -> Button<'static> {
    Button::image_and_text(
        icon.image(Color32::WHITE, style::ICON_SIZE),
        RichText::new(text).color(Color32::WHITE),
    )
    .fill(style::RED)
    .min_size(Vec2::new(0.0, BUTTON_HEIGHT))
}

fn secondary_text(text: &str) -> Button<'static> {
    Button::new(RichText::new(text))
        .fill(style::FIELD)
        .stroke(Stroke::new(1.0, style::DIVIDER))
}

fn secondary(icon: Icon, text: &str) -> Button<'static> {
    Button::image_and_text(
        icon.image(style::TEXT, style::ICON_SIZE),
        RichText::new(text),
    )
    .fill(style::FIELD)
    .stroke(Stroke::new(1.0, style::DIVIDER))
    .min_size(Vec2::new(0.0, BUTTON_HEIGHT))
}

impl Default for WaterActivityApp {
    fn default() -> Self {
        Self::new()
    }
}

impl eframe::App for WaterActivityApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}
