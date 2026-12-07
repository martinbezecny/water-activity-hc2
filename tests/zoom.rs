//! Time zoom: the acceptance cases, wheel mapping and button equivalence.
//!
//! Readings come from the captured reply with synthetic values and times.

mod common;

use std::time::{Duration, Instant};

use chrono::Local;
use common::Harness;
use water_activity::app::{WaterActivityApp, ZOOM_ANIMATION};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::eframe::egui::{self, Event, MouseWheelUnit, Pos2, Vec2};
use water_activity::measurement::Run;
use water_activity::plot::{MIN_DURATION, TimeWindow, Viewport, WheelSteps, Zoom};
use water_activity::protocol::decode_frame;

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");

fn min(m: f64) -> Duration {
    Duration::from_secs_f64(m * 60.0)
}

fn bounds(window: TimeWindow) -> (f64, f64) {
    (
        window.start.as_secs_f64() / 60.0,
        window.end.as_secs_f64() / 60.0,
    )
}

#[test]
fn plus_and_minus_follow_the_acceptance_table() {
    let full = Viewport::FullRun;
    // Full run at 50 min, plus: 25-50 min.
    let half = full.zoom(min(50.0), Zoom::In);
    assert_eq!(bounds(half.window(min(50.0))), (25.0, 50.0));
    // Trailing 25 min at 50 min, minus: Full run 0-50 min.
    assert_eq!(half.zoom(min(50.0), Zoom::Out), Viewport::FullRun);
    // Two plus steps: 37.5-50 min.
    let quarter = half.zoom(min(50.0), Zoom::In);
    assert_eq!(bounds(quarter.window(min(50.0))), (37.5, 50.0));
    // Trailing 25 min follows the clock to 51 min: 26-51 min.
    assert_eq!(bounds(half.window(min(51.0))), (26.0, 51.0));
    // Full run at 51 min and one minute later.
    assert_eq!(bounds(Viewport::FullRun.window(min(51.0))), (0.0, 51.0));
    assert_eq!(bounds(Viewport::FullRun.window(min(52.0))), (0.0, 52.0));
    // Minus in Full run has no effect.
    assert_eq!(full.zoom(min(50.0), Zoom::Out), Viewport::FullRun);
    // Minus doubles a trailing duration that still fits.
    assert_eq!(
        quarter.zoom(min(50.0), Zoom::Out),
        Viewport::Trailing(min(25.0))
    );
}

#[test]
fn zoom_limits_give_finite_nonnegative_bounds() {
    // Zero elapsed: plus has no effect.
    assert_eq!(
        Viewport::FullRun.zoom(Duration::ZERO, Zoom::In),
        Viewport::FullRun
    );
    // Repeated plus stops at the minimum duration.
    let mut viewport = Viewport::FullRun;
    for _ in 0..40 {
        viewport = viewport.zoom(min(50.0), Zoom::In);
    }
    assert_eq!(viewport, Viewport::Trailing(MIN_DURATION));
    let window = viewport.window(min(50.0));
    assert_eq!(window.end - window.start, MIN_DURATION);
    // Less than one second visible: plus has no effect.
    let short = Viewport::FullRun.window(Duration::from_millis(400));
    assert_eq!(
        Viewport::FullRun.zoom(Duration::from_millis(400), Zoom::In),
        Viewport::FullRun
    );
    assert!(short.start <= short.end);
    // A trailing duration longer than the run clamps the left edge at zero.
    let window = Viewport::Trailing(min(10.0)).window(min(4.0));
    assert_eq!(bounds(window), (0.0, 4.0));
    let (start, end) = TimeWindow::full(Duration::ZERO).minutes();
    assert!(start.is_finite() && end.is_finite() && end > start);
}

fn wheel(unit: MouseWheelUnit, x: f32, y: f32) -> Event {
    Event::MouseWheel {
        unit,
        delta: Vec2::new(x, y),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn wheel_events_become_whole_steps() {
    let mut steps = WheelSteps::default();
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Line, 0.0, 1.0)]), 1);
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Line, 0.0, -1.0)]), -1);
    // Two notches delivered together keep their count.
    assert_eq!(
        steps.steps(&[
            wheel(MouseWheelUnit::Line, 0.0, 1.0),
            wheel(MouseWheelUnit::Line, 0.0, 1.0)
        ]),
        2
    );
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Line, 0.0, 2.0)]), 2);
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Page, 0.0, 1.0)]), 1);
    // Smooth scrolling accumulates and carries the remainder.
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Point, 0.0, 30.0)]), 0);
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Point, 0.0, 30.0)]), 1);
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Point, 0.0, 40.0)]), 1);
    steps.reset();
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Point, 0.0, 40.0)]), 0);
    steps.reset();
    // Horizontal-only input is ignored.
    assert_eq!(steps.steps(&[wheel(MouseWheelUnit::Line, 3.0, 0.0)]), 0);
    assert_eq!(steps.steps(&[Event::PointerMoved(Pos2::ZERO)]), 0);
}

/// A reviewed run that ended exactly 50 minutes after its start.
fn reviewed_run() -> WaterActivityApp {
    let mut app = WaterActivityApp::new();
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    let now = start + min(50.0);
    app.advance_clock(now - start);
    app.start_run(Run::start(
        start,
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    for s in (0..=50 * 60).step_by(10) {
        app.apply(Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading: decode_frame(&REPLY[..REPLY.len() - 1]).unwrap(),
        }));
    }
    app.complete_measurement().unwrap();
    app.session_mut().set_name("Sample 014").unwrap();
    let saved = app.session_mut().begin_save(now).unwrap();
    app.session_mut().save_succeeded(saved).unwrap();
    app
}

fn window_of(app: &WaterActivityApp) -> (f64, f64) {
    bounds(app.target_window(app.now()))
}

/// A point inside the plot rectangle at scale 1, `fraction` of the way across.
fn in_plot(harness: &Harness, fraction: f32) -> Pos2 {
    let screen = harness.screen();
    let (left, right) = (24.0 + 96.0, screen.width() - 24.0 - 96.0);
    Pos2::new(left + (right - left) * fraction, 400.0)
}

fn scroll_at(harness: &Harness, app: &mut WaterActivityApp, pos: Pos2, notches: &[f32]) {
    harness.frame(app, vec![Event::PointerMoved(pos)]);
    let events = notches
        .iter()
        .map(|&y| wheel(MouseWheelUnit::Line, 0.0, y))
        .collect();
    harness.frame(app, events);
}

#[test]
fn one_notch_inside_the_plot_matches_one_button_action() {
    let harness = Harness::new(1.0);

    let mut by_wheel = reviewed_run();
    harness.settle(&mut by_wheel);
    scroll_at(&harness, &mut by_wheel, in_plot(&harness, 0.5), &[1.0]);
    let mut by_button = reviewed_run();
    by_button.zoom(Zoom::In, by_button.now());
    assert_eq!(by_wheel.viewport(), by_button.viewport());
    assert_eq!(window_of(&by_wheel), (25.0, 50.0));

    scroll_at(&harness, &mut by_wheel, in_plot(&harness, 0.5), &[-1.0]);
    assert_eq!(by_wheel.viewport(), Viewport::FullRun);

    // Two notches in one batch equal two plus actions.
    scroll_at(&harness, &mut by_wheel, in_plot(&harness, 0.5), &[1.0, 1.0]);
    assert_eq!(window_of(&by_wheel), (37.5, 50.0));

    // Full run button by pointer click.
    harness.click(&mut by_wheel, "Full run");
    assert_eq!(by_wheel.viewport(), Viewport::FullRun);
}

#[test]
fn the_pointer_position_does_not_set_the_zoom_centre() {
    let harness = Harness::new(1.0);
    let mut left = reviewed_run();
    harness.settle(&mut left);
    scroll_at(&harness, &mut left, in_plot(&harness, 0.02), &[1.0]);
    let mut right = reviewed_run();
    harness.settle(&mut right);
    scroll_at(&harness, &mut right, in_plot(&harness, 0.98), &[1.0]);
    assert_eq!(left.viewport(), right.viewport());
    // A reopened run keeps its stored end as the right edge, whatever the clock says.
    assert_eq!(window_of(&left), (25.0, 50.0));
}

#[test]
fn wheel_outside_the_plot_leaves_the_zoom_unchanged() {
    let harness = Harness::new(1.0);
    let mut app = reviewed_run();
    harness.settle(&mut app);
    let screen = harness.screen();
    for pos in [
        Pos2::new(200.0, screen.height() - 38.0),
        Pos2::new(60.0, 400.0),
        Pos2::new(screen.width() / 2.0, 30.0),
    ] {
        scroll_at(&harness, &mut app, pos, &[1.0, 1.0]);
        assert_eq!(app.viewport(), Viewport::FullRun, "{pos:?}");
    }
}

#[test]
fn a_new_start_resets_to_full_run() {
    let mut app = reviewed_run();
    app.zoom(Zoom::In, app.now());
    assert_ne!(app.viewport(), Viewport::FullRun);
    app.start_measurement().unwrap();
    assert_eq!(app.viewport(), Viewport::FullRun);
}

#[test]
fn a_zoom_step_animates_the_duration_and_keeps_the_right_edge() {
    let mut app = reviewed_run();
    let t0 = app.now();
    app.zoom(Zoom::In, t0);
    // The step is applied at once; only the drawn range moves.
    assert_eq!(app.viewport(), Viewport::Trailing(min(25.0)));
    assert_eq!(bounds(app.displayed_window(t0)), (0.0, 50.0));
    let mut previous = 0.0;
    for ms in [20, 50, 100, 150, 190] {
        let (start, end) = bounds(app.displayed_window(t0 + Duration::from_millis(ms)));
        assert_eq!(end, 50.0, "{ms} ms");
        assert!(start > previous && start < 25.0, "{ms} ms: {start}");
        previous = start;
    }
    // Ease-out: more than half of the change happens in the first half of the time.
    let (half, _) = bounds(app.displayed_window(t0 + ZOOM_ANIMATION / 2));
    assert!(half > 12.5, "{half}");
    assert_eq!(
        bounds(app.displayed_window(t0 + ZOOM_ANIMATION)),
        (25.0, 50.0)
    );
    assert_eq!(
        app.plot_data(t0 + ZOOM_ANIMATION).window,
        app.target_window(t0)
    );
}

#[test]
fn a_step_during_a_transition_continues_from_the_drawn_range() {
    let mut app = reviewed_run();
    let t0 = app.now();
    app.zoom(Zoom::In, t0);
    let t1 = t0 + Duration::from_millis(100);
    let (drawn, _) = bounds(app.displayed_window(t1));
    app.zoom(Zoom::In, t1);
    assert_eq!(app.viewport(), Viewport::Trailing(min(12.5)));
    // No jump at the second step.
    assert_eq!(bounds(app.displayed_window(t1)).0, drawn);
    assert_eq!(
        bounds(app.displayed_window(t1 + ZOOM_ANIMATION)),
        (37.5, 50.0)
    );
    // Full run animates back and ends exactly at zero.
    let t2 = t1 + ZOOM_ANIMATION;
    app.full_run(t2);
    assert!(bounds(app.displayed_window(t2 + ZOOM_ANIMATION / 2)).0 > 0.0);
    assert_eq!(
        bounds(app.displayed_window(t2 + ZOOM_ANIMATION)),
        (0.0, 50.0)
    );
}

#[test]
fn a_live_full_run_has_its_left_edge_at_zero_after_the_transition() {
    let mut app = reviewed_run();
    app.start_measurement().unwrap();
    let t0 = app.now();
    app.zoom(Zoom::In, t0);
    app.zoom(Zoom::Out, t0 + ZOOM_ANIMATION);
    let later = t0 + ZOOM_ANIMATION * 3;
    let window = app.displayed_window(later);
    assert_eq!(window.start, Duration::ZERO);
    assert_eq!(window, app.target_window(later));
}
