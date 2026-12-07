//! Plot transforms, ticks, gap segments and hover flags.
//!
//! The readings come from the captured reply with synthetic values and times.

mod common;

use std::time::{Duration, Instant};

use chrono::Local;
use common::{Harness, has, names};
use water_activity::app::WaterActivityApp;
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::eframe::egui::{Event, Pos2, Vec2};
use water_activity::measurement::{Gap, GapCause, Run, RunSample};
use water_activity::plot::{
    Axis, TimeWindow, hover_sample, segments, time_axis, time_ticks, value_axes, value_axis,
};
use water_activity::protocol::{Decimal, Reading, decode_frame};

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");

fn reading(aw: &str, temperature: &str) -> Reading {
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    reading.aw = Decimal::parse(aw).unwrap();
    reading.temperature_c = Decimal::parse(temperature).unwrap();
    reading
}

fn run_sample(seconds: u64, aw: &str, temperature: &str) -> RunSample {
    RunSample {
        elapsed: Duration::from_secs(seconds),
        reading: reading(aw, temperature),
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn value_axes_match_the_approved_design_ranges() {
    // The design trace: Aw 0.645 to 0.748, temperature 23.1 to 23.6.
    let aw = value_axis(0.645, 0.748, 0.01, 3);
    assert!(
        close(aw.min, 0.60) && close(aw.max, 0.80) && close(aw.step, 0.05),
        "{aw:?}"
    );
    assert_eq!(aw.label(0.75), "0.750");
    let t = value_axis(23.1, 23.6, 0.5, 1);
    assert!(close(t.min, 23.0) && close(t.step, 0.2), "{t:?}");
    assert_eq!(t.label(23.0), "23.0");
    assert_eq!(aw.ticks().len(), 5);
}

#[test]
fn each_curve_hits_its_own_tick() {
    let samples = [
        run_sample(0, "0.6500", "22.50"),
        run_sample(60, "0.7000", "23.00"),
        run_sample(120, "0.7500", "23.50"),
    ];
    let (aw, t) = value_axes(&samples);
    let (bottom, top) = (500.0, 100.0);
    for sample in &samples {
        let a = sample.reading.aw.to_f64();
        let c = sample.reading.temperature_c.to_f64();
        let aw_tick = aw
            .ticks()
            .into_iter()
            .find(|v| close(*v, a))
            .expect("Aw tick");
        let t_tick = t
            .ticks()
            .into_iter()
            .find(|v| close(*v, c))
            .expect("°C tick");
        assert!((aw.map(a, bottom, top) - aw.map(aw_tick, bottom, top)).abs() < 1e-3);
        assert!((t.map(c, bottom, top) - t.map(t_tick, bottom, top)).abs() < 1e-3);
    }
    // The two scales are independent: 0.700 Aw and 23.00 °C need not share a height.
    assert_eq!(aw.map(aw.min, bottom, top), bottom);
    assert_eq!(t.map(t.max, bottom, top), top);
}

#[test]
fn flat_empty_and_single_sample_inputs_give_finite_axes() {
    let flat = [
        run_sample(0, "0.7530", "25.00"),
        run_sample(1, "0.7530", "25.00"),
    ];
    let (aw, t) = value_axes(&flat);
    assert!(
        aw.max - aw.min >= 0.01 && aw.min < 0.753 && 0.753 < aw.max,
        "{aw:?}"
    );
    assert!(
        t.max - t.min >= 0.5 && t.min < 25.0 && 25.0 < t.max,
        "{t:?}"
    );

    let (aw, t) = value_axes(&[]);
    assert_eq!((aw.min, aw.max, aw.ticks().len()), (0.0, 1.0, 6));
    assert_eq!((t.min, t.max, t.ticks().len()), (20.0, 30.0, 6));
    // Values near 0 Aw never produce negative Aw ticks.
    let (aw, _) = value_axes(&[run_sample(0, "0.0010", "25.00")]);
    assert!(aw.ticks().iter().all(|v| *v >= 0.0), "{aw:?}");

    let single = time_axis(TimeWindow::full(Duration::ZERO));
    assert_eq!((single.min, single.max), (0.0, 1.0));
    let ticks = time_ticks(&single);
    assert!(ticks.iter().all(|v| v.is_finite()) && !ticks.is_empty());
    let (aw, _) = value_axes(&[run_sample(0, "0.2437", "26.08")]);
    assert!(aw.map(0.2437, 0.0, 1.0).is_finite());
}

#[test]
fn time_axis_spans_the_window_with_1_2_5_ticks() {
    let axis = time_axis(TimeWindow::full(Duration::from_secs(50 * 60)));
    assert_eq!((axis.min, axis.max), (0.0, 50.0));
    assert!(close(axis.step, 5.0), "{axis:?}");
    assert_eq!(time_ticks(&axis).len(), 11);
    let window = TimeWindow {
        start: Duration::from_secs(25 * 60),
        end: Duration::from_secs(51 * 60 + 30),
    };
    let axis = time_axis(window);
    assert_eq!((axis.min, axis.max), (25.0, 51.5));
    let ticks = time_ticks(&axis);
    assert!(ticks.iter().all(|v| (25.0..=51.5).contains(v)), "{ticks:?}");
    let short = time_axis(TimeWindow::full(Duration::from_secs(90)));
    assert_eq!(short.decimals, 1);
    let _: &Axis = &short;
}

fn gapped() -> (Vec<RunSample>, Vec<Gap>) {
    let mut samples: Vec<RunSample> = (0..=10).map(|s| run_sample(s, "0.7000", "23.00")).collect();
    samples.extend((20..=30).map(|s| run_sample(s, "0.7100", "23.10")));
    samples.extend((35..=40).map(|s| run_sample(s, "0.7200", "23.20")));
    let gaps = vec![
        Gap {
            start: Duration::from_secs(11),
            end: Some(Duration::from_secs(20)),
            cause: GapCause::Disconnected("I/O error".to_owned()),
        },
        Gap {
            start: Duration::from_secs(30),
            end: Some(Duration::from_secs(35)),
            cause: GapCause::MissedSamples,
        },
        Gap {
            start: Duration::from_secs(42),
            end: None,
            cause: GapCause::Fault("port open, no reply from the probe".to_owned()),
        },
    ];
    (samples, gaps)
}

#[test]
fn gaps_break_the_curves() {
    let (samples, gaps) = gapped();
    assert_eq!(segments(&samples, &gaps), [0..11, 11..22, 22..28]);
    assert_eq!(segments(&samples, &[]), vec![0..28usize]);
    assert!(segments(&[], &gaps).is_empty());
}

#[test]
fn a_long_interrupted_trace_breaks_at_every_gap_end() {
    // One missed reading per minute over 24 hours.
    let mut samples = Vec::new();
    let mut gaps = Vec::new();
    for second in 0..86_400u64 {
        if second % 60 == 30 {
            continue;
        }
        if second % 60 == 31 {
            gaps.push(Gap {
                start: Duration::from_secs(second - 2),
                end: Some(Duration::from_secs(second)),
                cause: GapCause::MissedSamples,
            });
        }
        samples.push(run_sample(second, "0.7000", "23.00"));
    }
    let started = std::time::Instant::now();
    let found = segments(&samples, &gaps);
    let took = started.elapsed();
    assert_eq!(found.len(), gaps.len() + 1);
    for (segment, gap) in found.iter().skip(1).zip(&gaps) {
        assert_eq!(Some(samples[segment.start].elapsed), gap.end);
    }
    assert_eq!(found.last().unwrap().end, samples.len());
    // The former scan of every gap per sample took tens of milliseconds in release builds.
    assert!(took < Duration::from_millis(500), "{took:?}");
}

#[test]
fn hover_uses_the_nearest_sample_and_nothing_inside_a_gap() {
    let (samples, gaps) = gapped();
    let window = TimeWindow::full(Duration::from_secs(50));
    let at = |ms: u64| hover_sample(&samples, &gaps, window, Duration::from_millis(ms));
    assert_eq!(at(4_400), Some(4));
    assert_eq!(at(4_600), Some(5));
    assert_eq!(at(10_900), Some(10));
    assert_eq!(at(15_000), None);
    assert_eq!(at(32_000), None);
    assert_eq!(at(41_000), Some(27));
    assert_eq!(at(45_000), None);
    let zoomed = TimeWindow {
        start: Duration::from_secs(21),
        end: Duration::from_secs(50),
    };
    // Sample 20 s is outside the window, so 21 s is the nearest visible one.
    assert_eq!(
        hover_sample(&samples, &gaps, zoomed, Duration::from_millis(20_200)),
        Some(12)
    );
    assert_eq!(hover_sample(&[], &[], window, Duration::ZERO), None);
}

/// A naming app with 30 minutes at 1 Hz: Aw 0.7000 + n × 0.0001, temperature 23.00.
fn app_with_trace() -> WaterActivityApp {
    let mut app = WaterActivityApp::new();
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    let now = start + Duration::from_secs(30 * 60);
    app.advance_clock(now - start);
    app.start_run(Run::start(
        start,
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    for s in 0..=30 * 60 {
        let aw = format!("{:.4}", 0.7 + 0.0001 * (s / 60) as f64);
        app.apply(Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading: reading(&aw, "23.06"),
        }));
    }
    app
}

/// The plot rectangle at scale 1: the central panel minus the plot margins.
fn plot_x(harness: &Harness, minutes: f64) -> f32 {
    let screen = harness.screen();
    let (left, right) = (24.0 + 96.0, screen.width() - 24.0 - 96.0);
    left + (right - left) * (minutes / 30.0) as f32
}

#[test]
fn hover_flags_show_the_exact_values_and_follow_the_pointer() {
    let harness = Harness::new(1.0);
    let mut app = app_with_trace();
    let texts = harness.settle(&mut app);
    assert!(!has(&texts, "0.7100"));

    // The elapsed time keeps running, so aim at minute 10.0 plus a little.
    let x = plot_x(&harness, 10.05);
    let texts = harness.frame(&mut app, vec![Event::PointerMoved(Pos2::new(x, 400.0))]);
    let texts = if has(&texts, "0.7010") {
        texts
    } else {
        harness.frame(&mut app, vec![])
    };
    assert!(has(&texts, "0.7010"), "{:?}", names(&texts));
    assert!(has(&texts, "23.06 °C"), "{:?}", names(&texts));
    assert!(
        texts.iter().any(|t| t.text.starts_with("10:0")),
        "{:?}",
        names(&texts)
    );

    let x = plot_x(&harness, 20.05);
    harness.frame(&mut app, vec![Event::PointerMoved(Pos2::new(x, 400.0))]);
    let texts = harness.frame(&mut app, vec![]);
    assert!(has(&texts, "0.7020"), "{:?}", names(&texts));
    assert!(!has(&texts, "0.7010"));

    // Outside the plot: no flags. Hover does not change the run.
    let texts = harness.frame(&mut app, vec![Event::PointerMoved(Pos2::new(5.0, 400.0))]);
    let texts = if has(&texts, "0.7020") {
        harness.frame(&mut app, vec![])
    } else {
        texts
    };
    assert!(!has(&texts, "0.7020"), "{:?}", names(&texts));
    assert_eq!(app.session().run().unwrap().samples().len(), 30 * 60 + 1);
}

#[test]
fn hover_on_a_plot_lower_than_a_flag_does_not_panic() {
    // A tiling compositor can make the window lower than its minimum size. The
    // fixed panels then leave a plot of a few points.
    for height in (396..=428).step_by(4) {
        let harness = Harness::sized(1.0, Vec2::new(800.0, height as f32));
        let mut app = app_with_trace();
        harness.settle(&mut app);
        let x = plot_x(&harness, 10.05);
        for y in (0..height).step_by(2) {
            harness.frame(&mut app, vec![Event::PointerMoved(Pos2::new(x, y as f32))]);
        }
    }
    // A plot narrower than the elapsed time label.
    let harness = Harness::sized(1.0, Vec2::new(250.0, 600.0));
    let mut app = app_with_trace();
    harness.settle(&mut app);
    for x in (0..250).step_by(2) {
        harness.frame(
            &mut app,
            vec![Event::PointerMoved(Pos2::new(x as f32, 300.0))],
        );
    }
}
