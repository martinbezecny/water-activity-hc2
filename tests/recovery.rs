//! The recovery file of a live run: replay, damage, locks and the workflow in the app.
//!
//! Readings come from the captured reply with synthetic values and times.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::DateTime;
use common::{Harness, has, names};
use water_activity::app::{Status, WaterActivityApp};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::measurement::{Phase, Run, RunSnapshot, TransitionError};
use water_activity::protocol::{Decimal, decode_frame};
use water_activity::recovery::{RecoveryLog, restore};
use water_activity::storage::{from_json, to_json};

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");

/// A temporary directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("wa-recovery-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        files
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(at: Instant, aw: &str, serial: &str) -> Update {
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    reading.aw = Decimal::parse(aw).unwrap();
    reading.humidity_raw.value = aw.to_owned();
    reading.probe_serial = Some(serial.to_owned());
    Update::Sample(Sample { at, reading })
}

fn new_run(start: Instant) -> Run {
    let wall = DateTime::parse_from_rfc3339("2026-12-22T14:03:00.125+01:00").unwrap();
    Run::start(start, wall, Duration::from_secs(1)).with_suspended_total(Duration::from_secs(9))
}

/// 20 minutes with equilibrium, a fault, another probe, a suspend and a lost port.
fn updates(start: Instant) -> Vec<Update> {
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut updates = Vec::new();
    for s in 0..1200u64 {
        let ms = s * 1000 + s % 7;
        updates.push(match s {
            30 => Update::Fault {
                at: at(ms),
                error: "port open, no reply from the probe".to_owned(),
            },
            600 => sample(at(ms), "0.5000", "B-2"),
            700 => Update::Suspended {
                at: at(ms),
                total: Duration::from_secs(9 + 3600),
            },
            1190 => Update::Status(LinkStatus::Lost {
                at: at(ms),
                path: "/dev/ttyUSB0".to_owned(),
                error: "I/O error".to_owned(),
            }),
            1191.. => Update::Status(LinkStatus::NoPort),
            _ => sample(at(ms), if s % 2 == 0 { "0.7530" } else { "0.753" }, "A-1"),
        });
    }
    updates
}

/// Records `updates` in a run with a log in `directory`, and keeps the file.
fn crash(directory: &Path, start: Instant, updates: &[Update]) -> Run {
    let mut run = new_run(start);
    let log = RecoveryLog::create(directory, &run).unwrap();
    for update in updates {
        let _ = run.record(update);
        log.record(&run, update);
    }
    assert_eq!(log.take_error(), None);
    run
}

fn as_saved(mut run: RunSnapshot) -> RunSnapshot {
    run.name = "x".to_owned();
    from_json(&to_json(&run)).unwrap()
}

#[test]
fn a_restored_run_has_the_same_samples_gaps_and_equilibrium() {
    let dir = TempDir::new("same");
    let start = Instant::now();
    let updates = updates(start);
    let run = crash(&dir.0, start, &updates);
    assert_eq!(run.gaps().len(), 4);
    assert!(run.first_equilibrium().is_some());

    let (restored, file) = restore(&dir.0).unwrap();
    // The last event is the lost port in second 1190.
    let live = run.snapshot("", start + Duration::from_millis(1190 * 1000));
    assert_eq!(restored.end, live.end);
    assert_eq!(restored.samples.len(), live.samples.len());
    assert_eq!(restored.gaps, live.gaps);
    assert_eq!(restored.first_equilibrium, live.first_equilibrium);
    assert_eq!(restored.device_name.as_deref(), Some("HC2-AW-USB"));
    assert_eq!(restored.probe_serial.as_deref(), Some("A-1"));
    // The saved files are equal, with every recorded digit.
    assert_eq!(as_saved(restored), as_saved(live));

    // A second window cannot take the same file.
    assert!(restore(&dir.0).is_none());
    file.remove().unwrap();
    assert!(dir.files().is_empty());
}

#[test]
fn a_cut_last_line_loses_only_that_line() {
    let dir = TempDir::new("cut");
    let start = Instant::now();
    crash(&dir.0, start, &updates(start)[..20]);
    let path = &dir.files()[0];
    let text = std::fs::read(path).unwrap();
    std::fs::write(path, &text[..text.len() - 30]).unwrap();
    let (restored, _file) = restore(&dir.0).unwrap();
    assert_eq!(restored.samples.len(), 19);
}

#[test]
fn files_without_a_reading_are_deleted_and_unknown_files_stay() {
    let dir = TempDir::new("empty");
    let start = Instant::now();
    crash(&dir.0, start, &[]);
    std::fs::write(dir.0.join("recovery-0-cut.jsonl"), "{\"type\":\"st").unwrap();
    let newer = dir.0.join("recovery-0-newer.jsonl");
    std::fs::write(
        &newer,
        "{\"type\":\"start\",\"version\":2,\"app_version\":\"9\",\"started_at\":\"\",\
         \"expected_interval_ms\":1}\n",
    )
    .unwrap();
    let other = dir.0.join("water-activity.log");
    std::fs::write(&other, "log").unwrap();
    assert!(restore(&dir.0).is_none());
    assert_eq!(dir.files(), [newer, other]);
    assert!(restore(&dir.0.join("absent")).is_none());
}

#[test]
fn the_file_of_a_live_run_is_not_restored_and_is_removed_after_the_run() {
    let dir = TempDir::new("live");
    let start = Instant::now();
    let mut run = new_run(start);
    let log = RecoveryLog::create(&dir.0, &run).unwrap();
    let update = sample(start, "0.7530", "A-1");
    run.record(&update).unwrap();
    log.record(&run, &update);
    assert!(restore(&dir.0).is_none());
    assert_eq!(dir.files().len(), 1);
    log.remove().unwrap();
    assert!(dir.files().is_empty());
}

/// An app with recovery in `directory` and a live run of 60 readings.
fn live_app(directory: &Path) -> WaterActivityApp {
    let mut app = WaterActivityApp::new();
    app.enable_recovery(directory.to_path_buf());
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    app.advance_clock(Duration::from_secs(60));
    app.start_run(new_run(start)).unwrap();
    for s in 0..60 {
        app.apply(sample(start + Duration::from_secs(s), "0.7531", "A-1"));
    }
    app
}

#[test]
fn a_crash_is_followed_by_the_name_row_and_a_save_removes_the_file() {
    let dir = TempDir::new("app-save");
    let target = TempDir::new("app-save-target");
    // Without a save or a discard, the end of the program keeps the file.
    drop(live_app(&dir.0));
    assert_eq!(dir.files().len(), 1);

    let mut app = WaterActivityApp::new();
    app.set_dialogs(Box::new(ChooseAlways(target.0.join("restored.json"))));
    app.enable_recovery(dir.0.clone());
    assert_eq!(app.session().phase(), Phase::Recovered);
    assert_eq!(app.status(), Status::EquilibriumNotReached);
    let notice = &app.notice().unwrap().text;
    assert!(notice.contains("2026-12-22 14:03"), "{notice}");
    let harness = Harness::new(1.0);
    let texts = harness.settle(&mut app);
    for label in ["0.753", "Sample name", "Save measurement", "Discard"] {
        assert!(has(&texts, label), "{label}: {:?}", names(&texts));
    }

    // Nothing replaces the restored run before it is saved.
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    assert!(!app.can_start() && !app.can_open() && !app.can_save());
    assert_eq!(app.start_measurement(), Err(TransitionError::UnsavedRun));
    assert_eq!(app.open_json(), Err(TransitionError::UnsavedRun));
    assert!(!app.request_close(), "the close asks first");
    app.keep_measuring();
    assert_eq!(dir.files().len(), 1);

    app.session_mut().set_name("Restored").unwrap();
    assert!(app.can_save() && app.can_report());
    app.save_measurement(app.now()).unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().phase(), Phase::Review);
    assert!(dir.files().is_empty());
    let text = std::fs::read_to_string(target.0.join("restored.json")).unwrap();
    let saved = from_json(&text).unwrap();
    assert_eq!((saved.name.as_str(), saved.samples.len()), ("Restored", 60));
}

struct ChooseAlways(PathBuf);

impl water_activity::dialogs::FileDialogs for ChooseAlways {
    fn request(
        &self,
        _request: water_activity::dialogs::DialogRequest,
    ) -> std::sync::mpsc::Receiver<water_activity::dialogs::DialogAnswer> {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Some(self.0.clone()).into()).unwrap();
        receiver
    }
}

#[test]
fn a_discard_needs_a_confirmation_and_removes_the_file() {
    let dir = TempDir::new("app-discard");
    drop(live_app(&dir.0));
    let harness = Harness::new(1.0);
    let mut app = WaterActivityApp::new();
    app.enable_recovery(dir.0.clone());
    let texts = harness.click(&mut app, "Discard");
    assert!(has(&texts, "Discard the restored measurement?"));
    harness.click(&mut app, "Keep measurement");
    assert!(!app.is_discard_prompt_open());
    assert_eq!(app.session().phase(), Phase::Recovered);
    assert_eq!(dir.files().len(), 1);

    harness.click(&mut app, "Discard");
    harness.click(&mut app, "Discard measurement");
    assert_eq!(app.session().phase(), Phase::Idle);
    assert!(app.notice().is_none());
    assert!(dir.files().is_empty());
}

#[test]
fn a_confirmed_close_and_an_empty_run_leave_no_file() {
    let dir = TempDir::new("app-close");
    let mut app = live_app(&dir.0);
    assert_eq!(dir.files().len(), 1);
    assert!(!app.request_close());
    app.discard_and_close();
    assert!(app.request_close());
    drop(app);
    assert!(dir.files().is_empty());

    let mut app = WaterActivityApp::new();
    app.enable_recovery(dir.0.clone());
    app.start_run(new_run(Instant::now())).unwrap();
    assert_eq!(dir.files().len(), 1);
    app.complete_measurement().unwrap();
    assert_eq!(app.session().phase(), Phase::Idle);
    assert!(dir.files().is_empty());
}

#[test]
fn the_operator_is_told_when_the_file_cannot_be_written() {
    let dir = TempDir::new("app-error");
    let blocked = dir.0.join("file");
    std::fs::write(&blocked, "not a folder").unwrap();
    let app = live_app(&blocked);
    let notice = app.notice().unwrap();
    assert!(notice.error);
    assert!(
        notice
            .text
            .starts_with("A crash or a power loss would lose this measurement"),
        "{}",
        notice.text
    );
    assert_eq!(app.session().run().unwrap().samples().len(), 60);
}
