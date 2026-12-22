//! Save measurement and Open JSON with replaced file choosers and temporary directories.
//!
//! Readings come from the captured reply with synthetic values and times.

mod common;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use chrono::Local;
use common::Harness;
use water_activity::app::{Status, WaterActivityApp};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::dialogs::{
    DialogAnswer, DialogRequest, FileDialogs, NO_LINUX_CHOOSER, UNAVAILABLE_WITHIN, native_answer,
};
use water_activity::eframe::egui::Vec2;
use water_activity::measurement::{Phase, Run, TransitionError};
use water_activity::protocol::{Decimal, decode_frame};
use water_activity::storage::{self, from_json, suggested_file_name};

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");
const FIXTURE: &str = include_str!("fixtures/run-v1/completed.json");

/// What the replaced chooser answers: a path, a cancel, or no answer yet.
enum Answer {
    Path(PathBuf),
    Cancel,
    Unavailable,
    Later,
}

/// Answers requests from a queue and keeps unanswered dialogs open.
#[derive(Clone, Default)]
struct FakeDialogs {
    answers: Arc<Mutex<VecDeque<Answer>>>,
    requests: Arc<Mutex<Vec<DialogRequest>>>,
    open: Arc<Mutex<Vec<mpsc::Sender<DialogAnswer>>>>,
    revealed: Arc<Mutex<Vec<PathBuf>>>,
}

impl FakeDialogs {
    fn answer(&self, answer: Answer) {
        self.answers.lock().unwrap().push_back(answer);
    }
    /// Answers the oldest dialog that is still open.
    fn answer_open(&self, path: Option<PathBuf>) {
        let sender = self.open.lock().unwrap().remove(0);
        sender.send(path.into()).unwrap();
    }
    fn requests(&self) -> Vec<DialogRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl FileDialogs for FakeDialogs {
    fn request(&self, request: DialogRequest) -> mpsc::Receiver<DialogAnswer> {
        self.requests.lock().unwrap().push(request);
        let (sender, receiver) = mpsc::channel();
        match self.answers.lock().unwrap().pop_front() {
            Some(Answer::Path(path)) => sender.send(DialogAnswer::Chosen(path)).unwrap(),
            Some(Answer::Cancel) => sender.send(DialogAnswer::Canceled).unwrap(),
            Some(Answer::Unavailable) => sender
                .send(DialogAnswer::Unavailable(NO_LINUX_CHOOSER.to_owned()))
                .unwrap(),
            Some(Answer::Later) | None => self.open.lock().unwrap().push(sender),
        }
        receiver
    }

    fn reveal(&self, file: &Path) -> std::io::Result<()> {
        self.revealed.lock().unwrap().push(file.to_path_buf());
        Ok(())
    }
}

/// A temporary directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("water-activity-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(at: Instant, aw: &str) -> Update {
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    reading.aw = Decimal::parse(aw).unwrap();
    reading.humidity_raw.value = aw.to_owned();
    Update::Sample(Sample { at, reading })
}

/// A connected app in the name row with 60 samples, name "Sample 014", and fake dialogs.
fn naming_app(dialogs: &FakeDialogs) -> (WaterActivityApp, Instant) {
    let mut app = WaterActivityApp::new();
    app.set_dialogs(Box::new(dialogs.clone()));
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    let now = start + Duration::from_secs(60);
    app.advance_clock(now - start);
    app.start_run(Run::start(
        start,
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    for s in 0..60 {
        app.apply(sample(start + Duration::from_secs(s), "0.7531"));
    }
    app.complete_measurement().unwrap();
    app.session_mut().set_name("Sample 014").unwrap();
    (app, now)
}

fn read(path: &Path) -> water_activity::measurement::RunSnapshot {
    from_json(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn save_writes_only_json_and_enters_review() {
    let dir = TempDir::new("save");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    assert!(app.can_save());
    dialogs.answer(Answer::Path(dir.join("Sample 014.json")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();

    assert_eq!(app.session().phase(), Phase::Review);
    assert_eq!(dir.entries(), ["Sample 014.json"]);
    let saved = read(&dir.join("Sample 014.json"));
    assert_eq!(saved.name, "Sample 014");
    assert_eq!(saved.samples.len(), 60);
    assert_eq!(
        Some(&saved.samples[59].reading.aw),
        app.current_reading().map(|r| &r.aw)
    );
    assert_eq!(
        dialogs.requests()[0],
        DialogRequest::Save {
            file_name: "Sample 014.json".to_owned(),
            directory: None,
        }
    );
    assert!(
        app.notice()
            .unwrap()
            .text
            .starts_with("Saved as Sample 014.json")
    );
    assert!(!app.notice().unwrap().error);

    // The next chooser starts in the same folder.
    dialogs.answer(Answer::Cancel);
    app.open_json().unwrap();
    app.poll_file_dialog();
    assert_eq!(
        dialogs.requests()[1],
        DialogRequest::Open {
            directory: Some(dir.0.clone())
        }
    );

    // A new measurement clears the notice of the previous file.
    assert!(app.notice().is_some());
    app.start_run(Run::start(
        Instant::now(),
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    assert!(app.notice().is_none());
}

#[test]
fn a_missing_extension_becomes_json() {
    let dir = TempDir::new("extension");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("run")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(dir.entries(), ["run.json"]);
}

#[test]
fn a_name_with_a_dot_gets_the_json_extension() {
    let dir = TempDir::new("dotted");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("Batch 1.5")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(dir.entries(), ["Batch 1.5.json"]);
    assert_eq!(read(&dir.join("Batch 1.5.json")).name, "Sample 014");
}

#[test]
fn an_upper_case_json_extension_is_kept() {
    let dir = TempDir::new("upper");
    std::fs::write(dir.join("RUN.JSON"), b"old").unwrap();
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("RUN.JSON")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(dir.entries(), ["RUN.JSON"]);
    assert_eq!(read(&dir.join("RUN.JSON")).name, "Sample 014");
}

#[test]
fn an_added_extension_never_replaces_an_existing_file() {
    let dir = TempDir::new("added-extension");
    std::fs::write(dir.join("batch.json"), b"keep").unwrap();
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("batch")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(std::fs::read(dir.join("batch.json")).unwrap(), b"keep");
    assert_eq!(dir.entries(), ["batch.json"]);
    assert_eq!(app.session().phase(), Phase::Naming);
    let notice = app.notice().unwrap();
    assert!(notice.error);
    assert!(
        notice.text.contains("a file with this name exists"),
        "{}",
        notice.text
    );

    // Selecting the existing file itself replaces it.
    dialogs.answer(Answer::Path(dir.join("batch.json")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().phase(), Phase::Review);
    assert_eq!(read(&dir.join("batch.json")).name, "Sample 014");
}

#[test]
fn a_canceled_chooser_keeps_the_live_run_and_name() {
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Cancel);
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().phase(), Phase::Naming);
    assert_eq!(app.session().name(), Some("Sample 014"));
    app.apply(sample(now, "0.7531"));
    assert_eq!(app.session().run().unwrap().samples().len(), 61);
    assert!(app.notice().is_none());
}

#[test]
fn a_chooser_that_cannot_open_is_reported_and_keeps_the_run() {
    let dir = TempDir::new("unavailable");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Unavailable);
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    let notice = app.notice().unwrap();
    assert!(notice.error);
    assert!(notice.text.contains("zenity"), "{}", notice.text);
    assert_eq!(app.session().phase(), Phase::Naming);
    assert_eq!(app.session().name(), Some("Sample 014"));
    assert!(!app.is_choosing_file());

    dialogs.answer(Answer::Path(dir.join("run.json")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().phase(), Phase::Review);
}

#[test]
fn only_an_instant_empty_answer_means_no_chooser() {
    let path = PathBuf::from("/tmp/run.json");
    let instant = Duration::from_millis(30);
    assert_eq!(
        native_answer(Some(path.clone()), instant),
        DialogAnswer::Chosen(path)
    );
    assert_eq!(
        native_answer(None, UNAVAILABLE_WITHIN),
        DialogAnswer::Canceled
    );
    assert_eq!(
        native_answer(None, Duration::from_secs(4)),
        DialogAnswer::Canceled
    );
    let expected = if cfg!(windows) {
        DialogAnswer::Canceled
    } else {
        DialogAnswer::Unavailable(NO_LINUX_CHOOSER.to_owned())
    };
    assert_eq!(native_answer(None, instant), expected);
}

#[test]
fn a_failed_write_keeps_the_run_and_a_retry_succeeds() {
    let dir = TempDir::new("retry");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("missing-folder").join("x.json")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().phase(), Phase::Naming);
    let notice = app.notice().unwrap();
    assert!(
        notice.error && notice.text.contains("still open"),
        "{notice:?}"
    );
    assert!(dir.entries().is_empty());

    dialogs.answer(Answer::Path(dir.join("x.json")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().phase(), Phase::Review);
    assert_eq!(dir.entries(), ["x.json"]);
}

#[cfg(unix)]
#[test]
fn an_unwritable_folder_leaves_the_existing_file_unchanged() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("readonly");
    let target = dir.join("existing.json");
    std::fs::write(&target, FIXTURE).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();

    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(target.clone()));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();

    let unchanged = std::fs::read_to_string(&target).unwrap();
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(unchanged, FIXTURE);
    assert_eq!(app.session().phase(), Phase::Naming);
    assert!(app.notice().unwrap().error);
    assert_eq!(dir.entries(), ["existing.json"]);
}

#[test]
fn saving_over_an_existing_file_replaces_it_completely() {
    let dir = TempDir::new("replace");
    let target = dir.join("run.json");
    std::fs::write(&target, "x".repeat(100_000)).unwrap();
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(target.clone()));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(read(&target).name, "Sample 014");
    assert_eq!(dir.entries(), ["run.json"]);
}

#[test]
fn the_saved_file_is_the_click_time_snapshot() {
    let dir = TempDir::new("snapshot");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Later);
    app.save_measurement(now).unwrap();
    assert!(app.is_choosing_file());
    assert!(!app.can_save() && !app.can_open());
    // Acquisition continues while the chooser is open.
    for s in 1..=5 {
        app.apply(sample(now + Duration::from_secs(s), "0.7600"));
    }
    app.poll_file_dialog();
    assert_eq!(app.session().run().unwrap().samples().len(), 65);
    dialogs.answer_open(Some(dir.join("click.json")));
    app.poll_file_dialog();

    let saved = read(&dir.join("click.json"));
    assert_eq!(saved.samples.len(), 60);
    assert_eq!(app.session().reviewed().unwrap().samples.len(), 60);
    assert_eq!(app.current_reading().unwrap().aw.to_string(), "0.7531");
}

#[test]
fn a_saved_run_reopens_in_a_new_app_without_a_probe() {
    let dir = TempDir::new("reopen");
    let path = dir.join("Sample 014.json");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(path.clone()));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    let saved = app.session().reviewed().unwrap().clone();
    drop(app);

    // A new process: no worker, no port.
    let mut reopened = WaterActivityApp::new();
    let dialogs = FakeDialogs::default();
    reopened.set_dialogs(Box::new(dialogs.clone()));
    assert!(!reopened.state().is_connected());
    dialogs.answer(Answer::Path(path));
    reopened.open_json().unwrap();
    reopened.poll_file_dialog();
    assert_eq!(reopened.session().phase(), Phase::Review);
    let review = reopened.session().reviewed().unwrap();
    assert_eq!(review.samples.len(), saved.samples.len());
    assert_eq!(
        review.end,
        Duration::from_millis(saved.end.as_millis() as u64)
    );
    assert_eq!(reopened.status(), Status::EquilibriumNotReached);
    let texts = Harness::new(1.0).settle(&mut reopened);
    assert!(common::has(&texts, "0.753"), "{:?}", common::names(&texts));
    assert!(common::has(&texts, "Sample 014"));
    assert!(common::has(&texts, "01:00"));
}

#[test]
fn open_shows_the_fixture_and_a_bad_file_keeps_the_previous_view() {
    let dir = TempDir::new("open");
    let good = dir.join("completed.json");
    std::fs::write(&good, FIXTURE).unwrap();
    let newer = dir.join("newer.json");
    std::fs::write(
        &newer,
        FIXTURE.replace("\"schema_version\": 1", "\"schema_version\": 3"),
    )
    .unwrap();
    let broken = dir.join("broken.json");
    std::fs::write(&broken, &FIXTURE[..200]).unwrap();

    let dialogs = FakeDialogs::default();
    let mut app = WaterActivityApp::new();
    app.set_dialogs(Box::new(dialogs.clone()));
    dialogs.answer(Answer::Path(good));
    app.open_json().unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().name(), Some("Vzorek č. 3 – šťáva"));
    assert_eq!(app.status(), Status::EquilibriumDisputed);
    // The fixture's marker is synthetic: its 9 s of samples cannot qualify.
    let notice = app.notice().unwrap();
    assert!(notice.error, "{notice:?}");
    assert!(notice.text.starts_with("Warning: "), "{}", notice.text);
    assert!(
        notice.text.ends_with("File: completed.json"),
        "{}",
        notice.text
    );
    assert!(
        notice
            .text
            .contains("does not agree with the samples, which give no equilibrium"),
        "{}",
        notice.text
    );
    assert_eq!(
        app.elapsed(Instant::now()),
        Some(Duration::from_millis(9500))
    );

    for (path, expected) in [(newer, "version 3"), (broken, "not a valid run file")] {
        dialogs.answer(Answer::Path(path));
        app.open_json().unwrap();
        app.poll_file_dialog();
        let notice = app.notice().unwrap();
        assert!(notice.error && notice.text.contains(expected), "{notice:?}");
        assert_eq!(app.session().name(), Some("Vzorek č. 3 – šťáva"));
        assert_eq!(app.session().phase(), Phase::Review);
    }
}

#[test]
fn open_is_refused_during_a_live_run() {
    let dialogs = FakeDialogs::default();
    let (mut app, _) = naming_app(&dialogs);
    assert!(!app.can_open());
    assert_eq!(app.open_json(), Err(TransitionError::ActiveRun));
    assert!(dialogs.requests().is_empty());
}

#[test]
fn the_save_button_opens_the_chooser() {
    let dir = TempDir::new("button");
    let dialogs = FakeDialogs::default();
    let (mut app, _) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("clicked.json")));
    Harness::new(1.25).click(&mut app, "Save measurement");
    assert_eq!(app.session().phase(), Phase::Review);
    assert_eq!(dir.entries(), ["clicked.json"]);
}

#[test]
fn file_names_are_safe_on_both_systems() {
    assert_eq!(suggested_file_name("Sample 014"), "Sample 014.json");
    assert_eq!(
        suggested_file_name("Vzorek č. 3 – šťáva"),
        "Vzorek č. 3 – šťáva.json"
    );
    assert_eq!(
        suggested_file_name("a/b\\c:d*e?f\"g<h>i|j"),
        "a_b_c_d_e_f_g_h_i_j.json"
    );
    assert_eq!(suggested_file_name("  trailing dot. "), "trailing dot.json");
    assert_eq!(suggested_file_name("   "), "measurement.json");
    assert_eq!(suggested_file_name("tab\there"), "tab_here.json");
}

#[test]
fn save_file_cleans_up_after_a_failure() {
    let dir = TempDir::new("cleanup");
    let run = from_json(FIXTURE).unwrap();
    // The destination is a folder, so the final rename fails.
    std::fs::create_dir(dir.join("taken.json")).unwrap();
    assert!(storage::save_file(&dir.join("taken.json"), &run).is_err());
    assert_eq!(dir.entries(), ["taken.json"]);
    assert!(dir.join("taken.json").is_dir());
}

#[test]
fn the_saved_notice_is_a_link_that_reveals_the_file() {
    let dir = TempDir::new("reveal");
    let path = dir.join("Sample 014.json");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(path.clone()));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    let notice = app.notice().unwrap();
    assert_eq!(notice.file.as_deref(), Some(path.as_path()));

    let harness = Harness::new(1.0);
    harness.click(&mut app, "Saved as Sample 014.json");
    assert_eq!(*dialogs.revealed.lock().unwrap(), [path]);
}

#[test]
fn error_notices_are_not_links() {
    let dir = TempDir::new("no-link");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("missing").join("x.json")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert!(app.notice().unwrap().error);
    assert_eq!(app.notice().unwrap().file, None);
    app.reveal_saved_file();
    assert!(dialogs.revealed.lock().unwrap().is_empty());
}

/// The notice is one truncated line, so the message must come before the file name.
#[test]
fn the_message_of_a_notice_is_visible_with_a_long_path() {
    let dir = TempDir::new("long-path");
    let folder = dir.join("Lab/Water activity/2026/Batch 0142 stability/Second repetition");
    std::fs::create_dir_all(&folder).unwrap();
    let name = "Sample 014 after 24 hours in the climate chamber at 25 degrees.json";
    let path = folder.join(name);
    std::fs::write(&path, FIXTURE).unwrap();

    let dialogs = FakeDialogs::default();
    let mut app = WaterActivityApp::new();
    app.set_dialogs(Box::new(dialogs.clone()));
    dialogs.answer(Answer::Path(path));
    app.open_json().unwrap();
    // The default window size.
    let harness = Harness::sized(1.0, Vec2::new(1280.0, 800.0));
    harness.settle(&mut app);
    let painted = |harness: &Harness, app: &mut WaterActivityApp, start: &str| {
        harness
            .painted_rows(app)
            .into_iter()
            .find(|t| t.starts_with(start))
            .unwrap_or_else(|| panic!("{start:?} is not painted"))
    };
    let shown = painted(&harness, &mut app, "Warning");
    assert!(
        shown.contains("the stored equilibrium does not agree with the samples"),
        "{shown}"
    );

    // The warning stays in the status after another notice replaced the first one.
    dialogs.answer(Answer::Path(dir.join("absent.json")));
    app.open_json().unwrap();
    app.poll_file_dialog();
    let notice = app.notice().unwrap().text.clone();
    assert!(
        notice.starts_with("Not opened: the file cannot be read: "),
        "{notice}"
    );
    assert!(!notice.contains("damaged"), "{notice}");
    assert!(notice.ends_with("File: absent.json"), "{notice}");
    let texts = harness.settle(&mut app);
    assert!(
        common::has(&texts, "Equilibrium does not match the samples"),
        "{:?}",
        common::names(&texts)
    );

    let harness = Harness::sized(1.0, Vec2::new(1280.0, 800.0));
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(folder.join("absent").join(name)));
    app.save_measurement(now).unwrap();
    harness.settle(&mut app);
    let shown = painted(&harness, &mut app, "Not saved");
    assert!(shown.contains("The measurement is still open."), "{shown}");
}

#[test]
fn an_existing_file_is_named_correctly_after_an_added_extension() {
    let dir = TempDir::new("dotted-existing");
    for name in ["Batch 1.5.json", "Batch 1.5.pdf"] {
        std::fs::write(dir.join(name), b"keep").unwrap();
    }
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs.answer(Answer::Path(dir.join("Batch 1.5")));
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    let text = &app.notice().unwrap().text;
    assert!(text.ends_with("File: Batch 1.5.json"), "{text}");

    dialogs.answer(Answer::Path(dir.join("Batch 1.5")));
    app.request_report(now).unwrap();
    app.poll_file_dialog();
    let text = &app.notice().unwrap().text;
    assert!(text.ends_with("File: Batch 1.5.pdf"), "{text}");
    for name in ["Batch 1.5.json", "Batch 1.5.pdf"] {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"keep");
    }
}
