//! Report snapshot, candidate comparison and the "PDF report" dialog.
//!
//! Readings come from the captured reply with synthetic values and times.

mod common;

use std::time::{Duration, Instant};

use chrono::Local;
use common::{Harness, find, has, names};
use water_activity::app::WaterActivityApp;
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::eframe::egui::{self, Event, MouseWheelUnit, Pos2, Vec2};
use water_activity::equilibrium::Equilibrium;
use water_activity::measurement::{Phase, Run, RunSample, RunSnapshot};
use water_activity::plot::Viewport;
use water_activity::protocol::{Decimal, Reading, decode_frame};
use water_activity::report::{Outcome, ReportPlan, Source, plan, row_texts};
use water_activity::storage::from_json;

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");
const FIXTURE: &str = include_str!("fixtures/run-v1/completed.json");

fn reading(aw: &str, temperature: &str) -> Reading {
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    reading.aw = Decimal::parse(aw).unwrap();
    reading.humidity_raw.value = aw.to_owned();
    reading.temperature_c = Decimal::parse(temperature).unwrap();
    reading
}

/// A snapshot with an equilibrium sample at index 1 and a current sample at index 2.
fn snapshot(equilibrium: (&str, &str), current: (&str, &str)) -> RunSnapshot {
    let mut run = from_json(FIXTURE).unwrap();
    run.samples = vec![
        RunSample {
            elapsed: Duration::from_secs(0),
            reading: reading("0.7000", "25.00"),
        },
        RunSample {
            elapsed: Duration::from_secs(420),
            reading: reading(equilibrium.0, equilibrium.1),
        },
        RunSample {
            elapsed: Duration::from_secs(600),
            reading: reading(current.0, current.1),
        },
    ];
    run.gaps.clear();
    run.end = Duration::from_millis(600_400);
    run.first_equilibrium = Some(Equilibrium {
        index: 1,
        elapsed: Duration::from_secs(420),
    });
    run
}

#[test]
fn identical_pairs_go_directly_to_export_with_the_equilibrium_reading() {
    for (eq, now) in [
        (("0.7530", "25.00"), ("0.7530", "25.00")),
        (("0.750", "25.0"), ("0.7500", "25.00")),
    ] {
        match plan(snapshot(eq, now)).unwrap() {
            ReportPlan::Direct(selection) => {
                assert_eq!(selection.reading.source, Source::AtEquilibrium);
                assert_eq!(selection.reading.index, 1);
                assert_eq!(selection.outcome, Outcome::EquilibriumReached);
            }
            other => panic!("expected direct export, got {other:?}"),
        }
    }
}

#[test]
fn drift_in_either_channel_asks_the_operator() {
    for (eq, now) in [
        (("0.7530", "25.00"), ("0.7550", "25.00")),
        (("0.7530", "25.00"), ("0.7530", "25.40")),
    ] {
        match plan(snapshot(eq, now)).unwrap() {
            ReportPlan::Choose {
                equilibrium,
                current,
                snapshot,
            } => {
                assert_eq!((equilibrium.index, current.index), (1, 2));
                assert_eq!(equilibrium.source, Source::AtEquilibrium);
                assert_eq!(current.source, Source::AtReportRequest);
                assert_eq!(current.elapsed, Duration::from_secs(600));
                assert_eq!(snapshot.samples.len(), 3);
            }
            other => panic!("expected a choice, got {other:?}"),
        }
    }
}

#[test]
fn a_difference_hidden_by_screen_rounding_shows_the_recorded_digits() {
    let ReportPlan::Choose {
        equilibrium,
        current,
        ..
    } = plan(snapshot(("0.7501", "25.04"), ("0.7502", "25.04"))).unwrap()
    else {
        panic!("0.7501 and 0.7502 differ");
    };
    let [eq, now] = row_texts(&equilibrium, &current);
    assert_eq!(eq, ("0.7501".to_owned(), "25.0 °C".to_owned()));
    assert_eq!(now, ("0.7502".to_owned(), "25.0 °C".to_owned()));

    let ReportPlan::Choose {
        equilibrium,
        current,
        ..
    } = plan(snapshot(("0.750", "25.04"), ("0.7500", "25.01"))).unwrap()
    else {
        panic!("25.04 and 25.01 differ");
    };
    let [eq, now] = row_texts(&equilibrium, &current);
    assert_eq!(eq, ("0.750".to_owned(), "25.04 °C".to_owned()));
    assert_eq!(now, ("0.750".to_owned(), "25.01 °C".to_owned()));

    // Visible differences keep the screen digits.
    let ReportPlan::Choose {
        equilibrium,
        current,
        ..
    } = plan(snapshot(("0.7480", "23.10"), ("0.7500", "23.30"))).unwrap()
    else {
        panic!("differ");
    };
    let [eq, now] = row_texts(&equilibrium, &current);
    assert_eq!(eq, ("0.748".to_owned(), "23.1 °C".to_owned()));
    assert_eq!(now, ("0.750".to_owned(), "23.3 °C".to_owned()));
}

#[test]
fn an_early_stop_uses_the_latest_pair_without_a_dialog() {
    let mut run = snapshot(("0.7530", "25.00"), ("0.7550", "25.10"));
    run.first_equilibrium = None;
    match plan(run).unwrap() {
        ReportPlan::Direct(selection) => {
            assert_eq!(selection.reading.source, Source::AtReportRequest);
            assert_eq!(selection.reading.index, 2);
            assert_eq!(selection.reading.aw.to_string(), "0.7550");
            assert_eq!(selection.outcome, Outcome::EquilibriumNotReached);
        }
        other => panic!("expected direct export, got {other:?}"),
    }
    let mut empty = snapshot(("0.7530", "25.00"), ("0.7530", "25.00"));
    empty.samples.clear();
    empty.first_equilibrium = None;
    assert!(plan(empty).is_none());
}

/// A naming app: 0.7530 Aw for 600 s (equilibrium at 420 s), then 0.7535 Aw.
fn naming_with_drift() -> (WaterActivityApp, Instant) {
    let mut app = WaterActivityApp::new();
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    let now = start + Duration::from_secs(610);
    app.advance_clock(now - start);
    app.start_run(Run::start(
        start,
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    for s in 0..=600 {
        let aw = if s == 600 { "0.7535" } else { "0.7530" };
        app.apply(Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading: reading(aw, "25.00"),
        }));
    }
    app.complete_measurement().unwrap();
    app.session_mut().set_name("Sample 014").unwrap();
    (app, now)
}

#[test]
fn candidates_stay_fixed_while_samples_arrive_during_the_dialog() {
    let (mut app, now) = naming_with_drift();
    app.request_report(now).unwrap();
    let (eq, current, chosen) = app.report_dialog().expect("dialog open");
    assert_eq!(chosen, Source::AtEquilibrium);
    assert_eq!(current.aw.to_string(), "0.7535");

    // Another sample arrives while the dialog is open.
    app.apply(Update::Sample(Sample {
        at: now + Duration::from_secs(1),
        reading: reading("0.7600", "26.00"),
    }));
    assert_eq!(app.report_dialog(), Some((eq, current, chosen)));
    assert_eq!(app.session().run().unwrap().samples().len(), 602);

    app.choose_report_source(Source::AtReportRequest);
    app.generate_report();
    assert!(app.report_dialog().is_none());
    let selection = app.last_report().unwrap();
    assert_eq!(selection.reading, current);
    assert_eq!(selection.samples, 601);
    assert_eq!(selection.name, "Sample 014");
    assert_eq!(
        selection.outcome,
        Outcome::LaterReading {
            equilibrium: Duration::from_secs(420),
            reading: Duration::from_secs(600),
        }
    );
    assert_eq!(app.session().phase(), Phase::Naming);
}

#[test]
fn the_equilibrium_pair_is_preselected() {
    let (mut app, now) = naming_with_drift();
    app.request_report(now).unwrap();
    app.generate_report();
    let selection = app.last_report().unwrap();
    assert_eq!(selection.outcome, Outcome::EquilibriumReached);
    assert_eq!(selection.reading.source, Source::AtEquilibrium);
    assert_eq!(selection.reading.elapsed, Duration::from_secs(420));
    assert_eq!(selection.reading.aw.to_string(), "0.7530");
}

#[test]
fn cancel_close_and_escape_keep_the_name_and_run() {
    let harness = Harness::new(1.0);
    let (mut app, now) = naming_with_drift();

    app.request_report(now).unwrap();
    app.cancel_report();
    assert!(app.report_dialog().is_none());

    app.request_report(now).unwrap();
    harness.settle(&mut app);
    harness.frame(
        &mut app,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(app.report_dialog().is_none(), "Escape closes the dialog");
    assert!(app.last_report().is_none());
    assert_eq!(app.session().phase(), Phase::Naming);
    assert_eq!(app.session().name(), Some("Sample 014"));
    assert_eq!(app.session().run().unwrap().samples().len(), 601);
}

#[test]
fn the_dialog_renders_and_generate_pdf_confirms() {
    let harness = Harness::new(1.25);
    let (mut app, now) = naming_with_drift();
    app.request_report(now).unwrap();
    let texts = harness.settle(&mut app);
    for label in [
        "PDF report",
        "Which readings should the PDF use?",
        "Reading",
        "At equilibrium",
        "At report request",
        "07:00",
        "10:00",
        "0.753",
        "0.754",
        "25.0 °C",
        "Generate PDF",
    ] {
        assert!(has(&texts, label), "{label}: {:?}", names(&texts));
    }
    // Click the second row's label to choose it, then Generate PDF.
    let row = find(&texts, "At report request").rect.center();
    let press = |pressed| Event::PointerButton {
        pos: row,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    harness.frame(&mut app, vec![Event::PointerMoved(row)]);
    harness.frame(&mut app, vec![press(true)]);
    harness.frame(&mut app, vec![press(false)]);
    assert_eq!(app.report_dialog().unwrap().2, Source::AtReportRequest);
    harness.click(&mut app, "Generate PDF");
    assert_eq!(
        app.last_report().unwrap().reading.source,
        Source::AtReportRequest
    );
}

#[test]
fn the_wheel_does_not_zoom_behind_the_dialog() {
    let harness = Harness::new(1.0);
    let (mut app, now) = naming_with_drift();
    app.request_report(now).unwrap();
    harness.settle(&mut app);
    let inside_plot = Pos2::new(400.0, 300.0);
    harness.frame(&mut app, vec![Event::PointerMoved(inside_plot)]);
    harness.frame(
        &mut app,
        vec![Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: Vec2::new(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(app.viewport(), Viewport::FullRun);
    assert!(app.report_dialog().is_some());
}

#[test]
fn equal_pairs_and_saving_never_open_the_dialog() {
    let (mut app, now) = naming_with_drift();
    // A fresh run without drift: the pairs are equal.
    let mut equal = WaterActivityApp::new();
    equal.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = now - Duration::from_secs(610);
    equal
        .start_run(Run::start(
            start,
            Local::now().fixed_offset(),
            Duration::from_secs(1),
        ))
        .unwrap();
    for s in 0..=600 {
        equal.apply(Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading: reading("0.7530", "25.00"),
        }));
    }
    equal.complete_measurement().unwrap();
    equal.session_mut().set_name("Equal").unwrap();
    equal.request_report(now).unwrap();
    assert!(equal.report_dialog().is_none());
    assert_eq!(
        equal.last_report().unwrap().reading.source,
        Source::AtEquilibrium
    );

    // Naming and saving do not open the dialog.
    app.session_mut().set_name("Renamed").unwrap();
    assert!(app.report_dialog().is_none());
    let snapshot = app.session_mut().begin_save(now).unwrap();
    app.session_mut().save_succeeded(snapshot).unwrap();
    assert!(app.report_dialog().is_none());
    assert!(app.last_report().is_none());

    // In review, "current" is the last recorded point, labeled as the end of the run.
    app.request_report(now + Duration::from_secs(3600)).unwrap();
    let (_, current, chosen) = app.report_dialog().unwrap();
    assert_eq!(current.elapsed, Duration::from_secs(600));
    assert_eq!(current.source, Source::AtEndOfRun);
    assert_eq!(chosen, Source::AtEquilibrium);
    let texts = Harness::new(1.0).settle(&mut app);
    assert!(has(&texts, "At end of run"), "{:?}", names(&texts));
    assert!(!has(&texts, "At report request"));
    app.choose_report_source(Source::AtEndOfRun);
    app.generate_report();
    assert_eq!(
        app.last_report().unwrap().reading.source,
        Source::AtEndOfRun
    );
}

#[test]
fn a_report_needs_a_name_in_the_name_row() {
    let (mut app, now) = naming_with_drift();
    app.session_mut().set_name("  ").unwrap();
    assert!(!app.can_report());
    assert!(app.request_report(now).is_err());
    assert!(app.report_dialog().is_none());
}

/// The probe is removed from the sample after equilibrium: 10 minutes at 0.7500 Aw, then
/// 0.2500 Aw.
#[test]
fn a_reading_far_from_equilibrium_is_not_reported_as_equilibrium() {
    use water_activity::app::Status;

    let mut app = WaterActivityApp::new();
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    app.start_run(Run::start(
        start,
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    app.advance_clock(Duration::from_secs(660));
    for s in 0..=660 {
        let aw = if s < 600 { "0.7500" } else { "0.2500" };
        app.apply(Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading: reading(aw, "25.00"),
        }));
    }
    let first = Duration::from_secs(420);
    assert_eq!(app.status(), Status::EquilibriumDrifting(first));
    assert_eq!(
        app.status().text(),
        "Equilibrium reached at 07:00, now drifting"
    );

    app.complete_measurement().unwrap();
    app.session_mut().set_name("Removed").unwrap();
    let now = app.now();
    app.request_report(now).unwrap();
    app.generate_report();
    let report = app.last_report().unwrap();
    assert_eq!(report.reading.aw.to_string(), "0.7500");
    assert_eq!(report.outcome.text(), "Equilibrium reached");

    // The first chooser was canceled.
    app.poll_file_dialog();
    app.request_report(now).unwrap();
    app.choose_report_source(Source::AtReportRequest);
    app.generate_report();
    let report = app.last_report().unwrap();
    assert_eq!(report.reading.aw.to_string(), "0.2500");
    assert_eq!(
        report.outcome.text(),
        "Equilibrium reached at 07:00, reading taken at 11:00"
    );
}

#[test]
fn the_choices_have_names_for_a_screen_reader() {
    let harness = Harness::new(1.0);
    harness.ctx.enable_accesskit();
    let (mut app, now) = naming_with_drift();
    app.request_report(now).unwrap();
    harness.settle(&mut app);
    let names = harness.radio_names(&mut app);
    assert_eq!(names, ["At equilibrium", "At report request"]);
}
