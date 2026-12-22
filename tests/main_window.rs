//! Main window: layout fit at the target scalings, readouts, statuses and actions.
//!
//! The readings come from the captured reply with synthetic values and times.

mod common;

use std::time::{Duration, Instant};

use chrono::Local;
use common::{Harness, Text, find, has, names};
use water_activity::app::{Status, WaterActivityApp};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::eframe::egui::{self, Event};
use water_activity::measurement::{Phase, Run, TransitionError};
use water_activity::protocol::{Decimal, decode_frame};
use water_activity::style;

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");
const SCALES: [f32; 3] = [1.0, 1.25, 1.5];

fn sample(at: Instant, aw: &str, temperature: &str) -> Update {
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    reading.aw = Decimal::parse(aw).unwrap();
    reading.temperature_c = Decimal::parse(temperature).unwrap();
    Update::Sample(Sample { at, reading })
}

fn open() -> Update {
    Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    })
}

/// A connected app with a run that started `minutes` ago and has one sample per
/// second for the last `seconds`. Constant values reach equilibrium after 420 s.
fn recording(minutes: u64, seconds: u64) -> WaterActivityApp {
    let mut app = WaterActivityApp::new();
    app.apply(open());
    let start = Instant::now();
    let now = start + Duration::from_secs(minutes * 60);
    app.fix_clock(start);
    app.advance_clock(now - start);
    let wall = Local::now().fixed_offset();
    app.start_run(Run::start(start, wall, Duration::from_secs(1)))
        .unwrap();
    for s in (0..seconds).rev() {
        app.apply(sample(now - Duration::from_secs(s), "0.7531", "23.06"));
    }
    app
}

fn naming(minutes: u64, seconds: u64, name: &str) -> WaterActivityApp {
    let mut app = recording(minutes, seconds);
    app.complete_measurement().unwrap();
    app.session_mut().set_name(name).unwrap();
    app
}

/// Every text lies inside the screen and its clip rectangle, and no two texts overlap.
fn assert_fits(texts: &[Text], screen: egui::Rect, case: &str) {
    for t in texts {
        let inside = |outer: egui::Rect| outer.expand(0.5).contains_rect(t.rect);
        assert!(
            inside(screen),
            "{case}: {:?} outside the screen at {:?}",
            t.text,
            t.rect
        );
        assert!(
            inside(t.clip),
            "{case}: {:?} clipped at {:?}",
            t.text,
            t.rect
        );
    }
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            let overlap = a.rect.intersect(b.rect);
            assert!(
                overlap.width() <= 0.5 || overlap.height() <= 0.5,
                "{case}: {:?} overlaps {:?}",
                a.text,
                b.text
            );
        }
    }
}

#[test]
fn readouts_and_actions_fit_at_every_scaling() {
    for scale in SCALES {
        let harness = Harness::new(scale);
        let screen = harness.screen();
        let cases: Vec<(&str, WaterActivityApp, Vec<&str>)> = vec![
            (
                "disconnected",
                WaterActivityApp::new(),
                vec!["No probe", "Start measurement"],
            ),
            (
                "recording",
                recording(50, 600),
                vec!["Complete measurement", "Equilibrium reached"],
            ),
            (
                "naming without equilibrium",
                naming(83, 30, "Vzorek č. 3 – šťáva z jablek"),
                vec![
                    "Sample name",
                    "Save measurement",
                    "PDF report",
                    "Cancel",
                    "Equilibrium not reached",
                    "1:23:00",
                ],
            ),
        ];
        for (case, mut app, labels) in cases {
            let texts = harness.settle(&mut app);
            let case = format!("{case} at {scale}");
            for label in labels {
                if label == "1:23:00" {
                    // The elapsed time is read from the clock; accept the next second.
                    assert!(
                        has(&texts, "1:23:00") || has(&texts, "1:23:01"),
                        "{case}: {:?}",
                        names(&texts)
                    );
                } else {
                    assert!(has(&texts, label), "{case}: {label} in {:?}", names(&texts));
                }
            }
            assert_fits(&texts, screen, &case);
        }
    }
}

#[test]
fn readouts_round_for_the_screen_and_keep_recorded_values() {
    let mut app = WaterActivityApp::new();
    app.apply(open());
    let now = Instant::now();
    app.fix_clock(now);
    app.apply(sample(now, "0.7501", "23.06"));
    let texts = Harness::new(1.0).settle(&mut app);
    assert!(has(&texts, "0.750"), "{:?}", names(&texts));
    assert!(has(&texts, "23.1 °C"), "{:?}", names(&texts));
    assert_eq!(
        app.current_reading().unwrap().aw,
        Decimal::parse("0.7501").unwrap()
    );
}

#[test]
fn status_follows_the_run() {
    let mut app = WaterActivityApp::new();
    assert_eq!(app.status(), Status::NotRecording);
    assert_eq!(app.start_measurement(), Err(TransitionError::NotConnected));
    app.apply(open());
    assert!(app.can_start());
    app.start_measurement().unwrap();
    assert!(!app.can_start());
    assert_eq!(app.status(), Status::WaitingForReading);
    let texts = Harness::new(1.0).settle(&mut app);
    assert!(has(&texts, "Waiting for reading"));
    assert!(has(&texts, "00:00") || has(&texts, "00:01"));

    let app = recording(5, 60);
    assert_eq!(app.status(), Status::Stabilizing);
    let app = recording(50, 600);
    assert_eq!(app.status(), Status::EquilibriumReached);
    let app = naming(5, 60, "x");
    assert_eq!(app.status(), Status::EquilibriumNotReached);
}

/// A Windows `Instant` cannot go back further than the boot, so a long run in a test
/// starts now and the clock of the app moves forward.
#[test]
fn the_shown_elapsed_time_follows_the_clock_of_the_app() {
    let app = recording(83, 30);
    let elapsed = app.elapsed(app.now()).unwrap();
    assert!(
        (Duration::from_secs(83 * 60)..Duration::from_secs(83 * 60 + 5)).contains(&elapsed),
        "{elapsed:?}"
    );
    let mut app = app;
    let texts = Harness::new(1.0).settle(&mut app);
    assert!(
        has(&texts, "1:23:00") || has(&texts, "1:23:01"),
        "{:?}",
        names(&texts)
    );
}

#[test]
fn an_interrupted_signal_shows_dashes_not_old_values() {
    let mut app = recording(50, 600);
    app.apply(Update::Status(LinkStatus::Lost {
        at: app.now(),
        path: "/dev/ttyUSB0".to_owned(),
        error: "I/O error".to_owned(),
    }));
    assert_eq!(app.status(), Status::SignalInterrupted);
    assert!(app.current_reading().is_none());
    let texts = Harness::new(1.0).settle(&mut app);
    assert!(has(&texts, "Signal interrupted"));
    assert!(!has(&texts, "0.753"), "{:?}", names(&texts));
    assert_eq!(texts.iter().filter(|t| t.text == "—").count(), 2);
    assert!(has(&texts, "Connection lost on /dev/ttyUSB0: I/O error"));
}

#[test]
fn buttons_complete_and_cancel_the_run() {
    let harness = Harness::new(1.25);
    let mut app = recording(10, 60);
    let texts = harness.click(&mut app, "Complete measurement");
    assert_eq!(app.session().phase(), Phase::Naming);
    assert!(has(&texts, "Sample name"));

    harness.frame(&mut app, vec![Event::Text("Sample 014".to_owned())]);
    let texts = harness.click(&mut app, "Cancel");
    assert_eq!(app.session().phase(), Phase::Recording);
    assert!(has(&texts, "Complete measurement"));
    assert_eq!(app.session().run().unwrap().samples().len(), 60);

    harness.click(&mut app, "Complete measurement");
    assert_eq!(app.session().name(), Some("Sample 014"));
}

#[test]
fn the_name_field_takes_keyboard_text_with_diacritics() {
    let harness = Harness::new(1.0);
    let mut app = recording(10, 60);
    app.complete_measurement().unwrap();
    harness.settle(&mut app);
    harness.frame(&mut app, vec![Event::Text("Vzorek č. 3 – ".to_owned())]);
    harness.frame(&mut app, vec![Event::Text("šťáva ÄÖÜ ß".to_owned())]);
    harness.frame(
        &mut app,
        vec![Event::Key {
            key: egui::Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let texts = harness.settle(&mut app);
    assert_eq!(app.session().name(), Some("Vzorek č. 3 – šťáva ÄÖÜ "));
    assert!(
        has(&texts, "Vzorek č. 3 – šťáva ÄÖÜ "),
        "{:?}",
        names(&texts)
    );
    // Acquisition continued while naming.
    app.apply(sample(app.now(), "0.7531", "23.06"));
    assert_eq!(app.session().run().unwrap().samples().len(), 61);
}

#[test]
fn readout_digits_are_tabular() {
    let mut app = WaterActivityApp::new();
    let harness = Harness::new(1.0);
    harness.settle(&mut app);
    let widths: Vec<f32> = (0..10)
        .map(|d| {
            let galley = harness.ctx.fonts_mut(|f| {
                f.layout_no_wrap(
                    d.to_string(),
                    style::bold(style::READOUT_SIZE),
                    egui::Color32::BLACK,
                )
            });
            galley.rect.width()
        })
        .collect();
    assert!(
        widths.iter().all(|w| (w - widths[0]).abs() < 0.01),
        "{widths:?}"
    );
    let label = find(&harness.settle(&mut app), "Water Activity").rect;
    assert!(label.height() > 0.0);
}

/// The smallest window the app allows, in points (`app::MIN_WINDOW`).
#[test]
fn readouts_fit_in_narrow_windows() {
    use water_activity::app::MIN_WINDOW;
    use water_activity::eframe::egui::Vec2;

    let sizes = [
        (1.0, MIN_WINDOW),
        (1.5, MIN_WINDOW * 1.5),
        (1.0, Vec2::new(1100.0, 700.0)),
        (1.25, Vec2::new(1400.0, 800.0)),
    ];
    for (scale, pixels) in sizes {
        let harness = Harness::sized(scale, pixels);
        let screen = harness.screen();
        let cases: Vec<(&str, WaterActivityApp, Vec<&str>)> = vec![
            (
                "recording",
                recording(50, 600),
                vec!["Equilibrium reached", "0.753"],
            ),
            (
                "naming",
                naming(83, 30, "Vzorek č. 3 – šťáva z jablek"),
                vec!["Save measurement", "Cancel"],
            ),
        ];
        for (case, mut app, labels) in cases {
            let texts = harness.settle(&mut app);
            let case = format!("{case} at {scale} in {pixels:?}");
            for label in labels {
                assert!(
                    texts.iter().any(|t| t.text.replace('\n', " ") == label),
                    "{case}: {label} in {:?}",
                    names(&texts)
                );
            }
            // A text field scrolls a long name; the field itself must stay on screen.
            let name = "Vzorek č. 3 – šťáva z jablek";
            if let Some(field) = texts.iter().find(|t| t.text == name) {
                assert!(
                    screen.contains_rect(field.clip),
                    "{case}: name field off screen"
                );
            }
            let others: Vec<Text> = texts.into_iter().filter(|t| t.text != name).collect();
            assert_fits(&others, screen, &case);
        }
    }
}

#[test]
fn closing_with_unsaved_readings_asks_first() {
    let harness = Harness::new(1.0);
    let mut app = recording(10, 60);
    harness.settle(&mut app);
    assert!(harness.request_close(&mut app), "the close is canceled");
    assert!(app.is_close_prompt_open());
    let texts = harness.settle(&mut app);
    assert!(has(&texts, "Close without saving?"));

    harness.click(&mut app, "Return to measurement");
    assert!(!app.is_close_prompt_open());
    assert_eq!(app.session().phase(), Phase::Recording);
    assert_eq!(app.session().run().unwrap().samples().len(), 60);

    // The name row also holds an unsaved run.
    app.complete_measurement().unwrap();
    assert!(harness.request_close(&mut app));
    harness.click(&mut app, "Close without saving");
    assert!(!app.is_close_prompt_open());
    assert!(!harness.request_close(&mut app), "the close goes ahead");
}

#[test]
fn closing_without_unsaved_readings_needs_no_prompt() {
    let harness = Harness::new(1.0);
    let mut idle = WaterActivityApp::new();
    harness.settle(&mut idle);
    assert!(!harness.request_close(&mut idle));

    // A run without any reading.
    let mut empty = recording(1, 0);
    harness.settle(&mut empty);
    assert!(!harness.request_close(&mut empty));
    assert!(!empty.is_close_prompt_open());
}

#[test]
fn a_silent_probe_run_can_be_left() {
    let harness = Harness::new(1.0);
    let mut app = WaterActivityApp::new();
    app.apply(open());
    app.start_measurement().unwrap();
    assert!(!app.can_open());
    let texts = harness.click(&mut app, "Complete measurement");
    assert_eq!(app.session().phase(), Phase::Idle);
    assert!(app.can_open());
    assert!(app.can_start());
    let notice = app.notice().unwrap();
    assert!(
        notice.text.contains("No reading was recorded"),
        "{}",
        notice.text
    );
    assert!(has(&texts, "Start measurement"));
    assert!(app.open_json().is_ok());
}

#[test]
fn a_reading_from_another_probe_is_shown_as_a_fault() {
    let mut app = recording(10, 60);
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    reading.probe_serial = Some("9999999999".to_owned());
    app.apply(Update::Sample(Sample {
        at: app.now(),
        reading,
    }));
    assert_eq!(app.session().run().unwrap().samples().len(), 60);
    assert_eq!(app.status(), Status::SignalInterrupted);
    let fault = app.state().fault.as_deref().unwrap();
    assert!(
        fault.contains("probe 9999999999 is not the probe"),
        "{fault}"
    );
}

/// The first reading is still queued in the worker when the close request arrives.
#[cfg(unix)]
#[test]
fn a_queued_first_reading_counts_for_the_close_prompt() {
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serialport::{SerialPort, TTYPort};
    use water_activity::device::{Connection, PortAccess, PortChoice, Worker, WorkerConfig};

    let (mut master, host) = TTYPort::pair().expect("pseudo-terminal pair");
    master.set_timeout(Duration::from_secs(5)).unwrap();
    let device = std::thread::spawn(move || {
        let mut byte = [0u8; 1];
        while let Ok(1) = master.read(&mut byte) {
            if byte[0] == b'\r' && master.write_all(REPLY).is_err() {
                break;
            }
        }
    });
    let mut connection = Some(Connection::from_port(Box::new(host)));
    let access = PortAccess {
        list: Box::new(|| Ok(Vec::new())),
        open: Box::new(move |path| {
            connection
                .take()
                .ok_or_else(|| water_activity::device::OpenError {
                    path: path.to_owned(),
                    source: serialport::Error::new(serialport::ErrorKind::NoDevice, "used"),
                })
        }),
    };
    let notified = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&notified);
    let config = WorkerConfig {
        poll_interval: Duration::from_millis(50),
        retry_interval: Duration::from_millis(50),
        reply_timeout: Duration::from_millis(300),
    };
    let worker = Worker::spawn(
        PortChoice::Path("/dev/pts/test".to_owned()),
        access,
        config,
        Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let harness = Harness::new(1.0);
    let mut app = WaterActivityApp::with_worker(worker, PortChoice::Automatic, Vec::new());
    // The first frame only installs the style.
    harness.frame(&mut app, Vec::new());
    app.start_run(Run::start(
        Instant::now(),
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    // Two updates after the start: at least one sample decoded after the start.
    let before = notified.load(Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    while notified.load(Ordering::SeqCst) < before + 2 {
        assert!(Instant::now() < deadline, "no reading from the worker");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.session().run().unwrap().samples().is_empty());
    assert!(harness.request_close(&mut app), "the close is canceled");
    assert!(app.is_close_prompt_open());
    assert!(!app.session().run().unwrap().samples().is_empty());
    drop(app);
    device.join().unwrap();
}

/// Counts the requests to keep the computer awake and their releases.
#[derive(Clone, Default)]
struct CountingKeepAwake {
    held: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    released: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

struct Release(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl water_activity::awake::KeepAwake for CountingKeepAwake {
    fn hold(&self) -> Box<dyn std::any::Any> {
        self.held.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::new(Release(self.released.clone()))
    }
}

#[test]
fn the_computer_is_kept_awake_only_while_a_measurement_is_live() {
    use std::sync::atomic::Ordering::SeqCst;
    let harness = Harness::new(1.0);
    let awake = CountingKeepAwake::default();
    let counts = || (awake.held.load(SeqCst), awake.released.load(SeqCst));
    let mut app = WaterActivityApp::new();
    app.set_keep_awake(Box::new(awake.clone()));
    app.apply(open());
    harness.settle(&mut app);
    assert!(!app.is_keeping_awake());
    assert_eq!(counts(), (0, 0));

    let now = Instant::now();
    app.start_run(Run::start(
        now,
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    app.apply(sample(now, "0.7531", "23.06"));
    harness.frame(&mut app, vec![]);
    assert!(app.is_keeping_awake());
    // Naming continues the measurement, so the same request stays.
    app.complete_measurement().unwrap();
    app.session_mut().set_name("Sample 014").unwrap();
    harness.frame(&mut app, vec![]);
    harness.frame(&mut app, vec![]);
    assert_eq!(counts(), (1, 0));

    let snapshot = app.session_mut().begin_save(now).unwrap();
    app.session_mut().save_succeeded(snapshot).unwrap();
    harness.frame(&mut app, vec![]);
    assert!(!app.is_keeping_awake());
    assert_eq!(counts(), (1, 1));

    // A new run makes a new request; closing the window releases it.
    app.start_run(Run::start(
        Instant::now(),
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    harness.frame(&mut app, vec![]);
    assert_eq!(counts(), (2, 1));
    drop(app);
    assert_eq!(counts(), (2, 2));
}

/// Long status texts fit their column, also in the smallest window.
#[test]
fn every_status_after_equilibrium_fits_and_describes_the_present() {
    use water_activity::app::MIN_WINDOW;

    let first = Duration::from_secs(420);
    let at = |app: &WaterActivityApp, s: u64| {
        app.session().run().unwrap().started() + Duration::from_secs(s)
    };
    // 700 s from the start; the values are constant.
    let steady = || -> WaterActivityApp {
        let mut app = WaterActivityApp::new();
        app.apply(open());
        let start = Instant::now();
        app.fix_clock(start);
        app.start_run(Run::start(
            start,
            Local::now().fixed_offset(),
            Duration::from_secs(1),
        ))
        .unwrap();
        for s in 0..=700 {
            app.apply(sample(at(&app, s), "0.7531", "23.06"));
        }
        app.advance_clock(Duration::from_secs(700));
        app
    };
    assert_eq!(steady().status(), Status::EquilibriumReached);

    // A new set of apps for each window: an app keeps the context of its first frame.
    let apps = || {
        let mut drifting = steady();
        for s in 701..=760 {
            let aw = format!("{:.4}", 0.7531 - 0.001 * (s - 700) as f64);
            drifting.apply(sample(at(&drifting, s), &aw, "23.06"));
        }
        drifting.advance_clock(Duration::from_secs(60));
        assert_eq!(drifting.status(), Status::EquilibriumDrifting(first));

        // After a gap the detector has no result for 7 minutes.
        let mut checking = steady();
        checking.apply(Update::Fault {
            at: at(&checking, 701),
            error: "port open, no reply from the probe".to_owned(),
        });
        assert_eq!(checking.status(), Status::SignalInterrupted);
        checking.apply(sample(at(&checking, 702), "0.7531", "23.06"));
        checking.advance_clock(Duration::from_secs(2));
        assert_eq!(checking.status(), Status::EquilibriumChecking(first));

        let mut review = steady();
        review.complete_measurement().unwrap();
        review.session_mut().set_name("Sample 014").unwrap();
        let now = review.now();
        let mut saved = review.session_mut().begin_save(now).unwrap();
        review.session_mut().save_succeeded(saved.clone()).unwrap();
        assert_eq!(review.status(), Status::EquilibriumReachedAt(first));

        let mut unchecked = WaterActivityApp::new();
        saved.marker_check = water_activity::measurement::MarkerCheck::Unchecked;
        unchecked.session_mut().open(saved.clone()).unwrap();
        assert_eq!(unchecked.status(), Status::EquilibriumUnchecked);
        let mut disputed = WaterActivityApp::new();
        saved.marker_check = water_activity::measurement::MarkerCheck::Differs(None);
        disputed.session_mut().open(saved).unwrap();
        assert_eq!(disputed.status(), Status::EquilibriumDisputed);
        [drifting, checking, review, unchecked, disputed]
    };
    for (scale, pixels) in [
        (1.0, MIN_WINDOW),
        (1.5, MIN_WINDOW * 1.5),
        (1.0, egui::Vec2::new(1280.0, 800.0)),
    ] {
        for mut app in apps() {
            let harness = Harness::sized(scale, pixels);
            let status = app.status().text();
            let texts = harness.settle(&mut app);
            let case = format!("{status} at {scale} in {pixels:?}");
            let shown = texts
                .iter()
                .find(|t| t.text.replace('\n', " ") == status)
                .unwrap_or_else(|| panic!("{case}: {:?}", names(&texts)));
            // The readout band is between the plot and the action row.
            let bottom = harness.screen().bottom() - 76.0;
            assert!(shown.rect.bottom() <= bottom, "{case}: {:?}", shown.rect);
            assert!(
                shown.rect.top() >= bottom - 132.0,
                "{case}: {:?}",
                shown.rect
            );
            assert_fits(&texts, harness.screen(), &case);
        }
    }
}

#[test]
fn an_old_reading_is_not_shown_as_the_current_value() {
    // Without a run: only faults arrive after the last reading.
    let mut app = WaterActivityApp::new();
    app.apply(open());
    let now = Instant::now();
    app.fix_clock(now);
    app.apply(sample(now, "0.7531", "23.06"));
    app.apply(Update::Fault {
        at: now,
        error: "port open, no reply from the probe".to_owned(),
    });
    assert!(app.current_reading().is_some());
    app.advance_clock(Duration::from_secs(6));
    assert!(app.current_reading().is_none());
    let texts = Harness::new(1.0).settle(&mut app);
    assert!(!has(&texts, "0.753"), "{:?}", names(&texts));

    // During a run: the worker sends nothing more, not even a fault.
    let mut app = recording(50, 600);
    assert_eq!(app.status(), Status::EquilibriumReached);
    assert!(app.current_reading().is_some());
    app.advance_clock(Duration::from_secs(3600));
    assert!(app.session().run().unwrap().gaps().len() <= 1);
    assert!(app.current_reading().is_none());
    assert_eq!(app.status(), Status::SignalInterrupted);

    // The last reading of a frozen run has no age.
    let mut app = naming(10, 60, "Sample 014");
    let now = app.now();
    let saved = app.session_mut().begin_save(now).unwrap();
    app.session_mut().save_succeeded(saved).unwrap();
    app.advance_clock(Duration::from_secs(3600));
    assert!(app.current_reading().is_some());
}

/// A system that refuses each request.
struct RefusedKeepAwake;

impl water_activity::awake::KeepAwake for RefusedKeepAwake {
    fn hold(&self) -> Box<dyn std::any::Any> {
        Box::new(())
    }
    fn refused(&self) -> bool {
        true
    }
}

#[test]
fn the_operator_is_told_when_the_computer_can_go_to_sleep() {
    let harness = Harness::new(1.0);
    let mut app = WaterActivityApp::new();
    app.set_keep_awake(Box::new(RefusedKeepAwake));
    app.apply(open());
    harness.settle(&mut app);
    assert!(app.notice().is_none());
    app.start_measurement().unwrap();
    harness.settle(&mut app);
    let notice = app.notice().unwrap();
    assert!(notice.error);
    assert!(
        notice.text.starts_with("The computer can go to sleep"),
        "{}",
        notice.text
    );
}
