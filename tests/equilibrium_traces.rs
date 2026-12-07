//! Equilibrium detection on synthetic 1 Hz traces with known times.
//!
//! All traces are synthetic. Run-level traces start from a captured reply and replace
//! its Aw and temperature with 4- and 2-digit decimals, as the probe reports them.

use std::time::{Duration, Instant};

use chrono::DateTime;
use water_activity::device::{Sample, Update};
use water_activity::equilibrium::{Criteria, Detector, Equilibrium};
use water_activity::measurement::Run;
use water_activity::protocol::{Decimal, decode_frame};

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Feeds `f(t)` = (Aw, °C) at 1 Hz for t in 0..=`last` seconds to a detector.
fn detect(last: u64, f: impl Fn(f64) -> (f64, f64)) -> Detector {
    let mut detector = Detector::new(Criteria::default());
    for t in 0..=last {
        let (aw, temperature) = f(t as f64);
        detector.push(t as usize, secs(t), aw, temperature, false);
    }
    detector
}

fn first_at(detector: &Detector) -> Option<u64> {
    detector.first().map(|e| e.elapsed.as_secs())
}

#[test]
fn constant_trace_first_qualifies_at_420_s() {
    let mut detector = Detector::new(Criteria::default());
    for t in 0..=299u64 {
        detector.push(t as usize, secs(t), 0.7530, 25.00, false);
        assert_eq!(detector.current().aw_slope, None, "{t}");
    }
    detector.push(300, secs(300), 0.7530, 25.00, false);
    assert!(detector.current().aw_slope.unwrap().abs() < 1e-12);
    assert!(detector.current().temperature_slope.unwrap().abs() < 1e-12);
    assert_eq!(detector.current().eligible_since, Some(secs(300)));
    for t in 301..=419u64 {
        detector.push(t as usize, secs(t), 0.7530, 25.00, false);
        assert!(!detector.current().stable, "{t}");
    }
    assert_eq!(detector.first(), None);
    detector.push(420, secs(420), 0.7530, 25.00, false);
    assert!(detector.current().stable);
    assert_eq!(
        detector.first(),
        Some(Equilibrium {
            index: 420,
            elapsed: secs(420)
        })
    );
}

#[test]
fn aw_ramp_of_0_0002_per_minute_blocks_equilibrium() {
    let detector = detect(1200, |t| (0.5 + 0.0002 * t / 60.0, 25.0));
    assert_eq!(detector.first(), None);
    let slope = detector.current().aw_slope.unwrap();
    assert!((slope - 0.0002).abs() < 1e-9, "{slope}");
    assert_eq!(detector.current().eligible_since, None);
}

#[test]
fn temperature_ramp_of_minus_0_6_per_minute_blocks_equilibrium() {
    let detector = detect(1200, |t| (0.5, 25.0 - 0.6 * t / 60.0));
    assert_eq!(detector.first(), None);
    let slope = detector.current().temperature_slope.unwrap();
    assert!((slope + 0.6).abs() < 1e-9, "{slope}");
}

#[test]
fn slopes_just_below_both_limits_qualify_and_just_above_block() {
    let below = detect(600, |t| {
        (0.5 + 0.000099 * t / 60.0, 25.0 + 0.499 * t / 60.0)
    });
    assert_eq!(first_at(&below), Some(420));

    let aw_above = detect(600, |t| (0.5 + 0.000101 * t / 60.0, 25.0));
    assert_eq!(first_at(&aw_above), None);
    let temperature_above = detect(600, |t| (0.5, 25.0 + 0.501 * t / 60.0));
    assert_eq!(first_at(&temperature_above), None);
}

#[test]
fn a_slope_equal_to_the_limit_does_not_qualify() {
    // -0.025 °C every 3 s is exactly -0.5 °C/min. The fit gives -0.4999999999999998.
    let mut detector = Detector::new(Criteria::default());
    for step in 0..=300u64 {
        let t = step * 3;
        let temperature = 40.0 - 0.025 * step as f64;
        detector.push(step as usize, secs(t), 0.5, temperature, false);
    }
    let slope = detector.current().temperature_slope.unwrap();
    assert!((slope + 0.5).abs() < 1e-12, "{slope}");
    assert_eq!(first_at(&detector), None);

    let rising = detect(600, |t| (0.5, 25.0 + 0.5 * t / 60.0));
    assert_eq!(first_at(&rising), None);
    let aw_at_limit = detect(600, |t| (0.5 + 0.0001 * t / 60.0, 25.0));
    assert_eq!(first_at(&aw_at_limit), None);
    let just_below = detect(600, |t| (0.5, 25.0 - 0.4999 * t / 60.0));
    assert_eq!(first_at(&just_below), Some(420));
}

#[test]
fn a_transient_breaks_the_hold() {
    // Eligible from 300 s. A 3 °C step at 310 s raises the fitted temperature slope
    // above 0.5 °C/min from about 360 s to 560 s, before the hold completes at 420 s.
    let detector = detect(1200, |t| (0.5, if t >= 310.0 { 28.0 } else { 25.0 }));
    let first = first_at(&detector).expect("qualifies after the step");
    assert!(first > 420, "{first}");
    assert!(detector.current().stable);
}

#[test]
fn a_1_c_step_stays_below_the_temperature_limit() {
    // Known limit of the trial method: over a 5-minute window a step of D °C
    // gives at most 6 * 0.25 * D / 5 °C/min, so a 1 °C step (0.3 °C/min) never blocks.
    let detector = detect(1200, |t| (0.5, if t >= 310.0 { 26.0 } else { 25.0 }));
    assert_eq!(first_at(&detector), Some(420));
}

#[test]
fn later_drift_keeps_the_first_marker() {
    let detector = detect(1500, |t| {
        let drift = if t > 600.0 {
            0.001 * (t - 600.0) / 60.0
        } else {
            0.0
        };
        (0.5 + drift, 25.0)
    });
    assert_eq!(first_at(&detector), Some(420));
    assert_eq!(detector.first().unwrap().index, 420);
    assert!(!detector.current().stable);
    assert_eq!(detector.current().eligible_since, None);
}

#[test]
fn zero_time_variance_gives_no_slope() {
    let criteria = Criteria {
        window: Duration::ZERO,
        hold: Duration::ZERO,
        ..Criteria::default()
    };
    let mut detector = Detector::new(criteria);
    detector.push(0, secs(0), 0.5, 25.0, false);
    assert_eq!(detector.current().aw_slope, None);
    assert_eq!(detector.first(), None);
}

struct Trace {
    start: Instant,
    run: Run,
}

impl Trace {
    fn new() -> Self {
        let start = Instant::now();
        let wall = DateTime::parse_from_rfc3339("2026-12-07T14:00:00+01:00").unwrap();
        Self {
            start,
            run: Run::start(start, wall, Duration::from_secs(1)),
        }
    }

    fn at(&self, t: u64) -> Instant {
        self.start + secs(t)
    }

    fn sample(&mut self, t: u64, aw: f64, temperature: f64) {
        let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
        reading.aw = Decimal::parse(&format!("{aw:.4}")).unwrap();
        reading.temperature_c = Decimal::parse(&format!("{temperature:.2}")).unwrap();
        self.run
            .record(&Update::Sample(Sample {
                at: self.at(t),
                reading,
            }))
            .unwrap();
    }

    fn fault(&mut self, t: u64) {
        self.run
            .record(&Update::Fault {
                at: self.at(t),
                error: "port open, no reply from the probe".to_owned(),
            })
            .unwrap();
    }

    fn first_at(&self) -> Option<u64> {
        self.run.first_equilibrium().map(|e| e.elapsed.as_secs())
    }
}

#[test]
fn a_gap_in_the_run_restarts_qualification() {
    let mut trace = Trace::new();
    for t in (0..=900).filter(|t| !(350..355).contains(t)) {
        trace.sample(t, 0.7530, 25.00);
    }
    // Samples resume at 355 s: a full window at 655 s and the hold at 775 s.
    assert_eq!(trace.first_at(), Some(775));
}

#[test]
fn a_fault_in_the_run_restarts_qualification() {
    let mut trace = Trace::new();
    for t in 0..=900 {
        if t == 400 {
            trace.fault(400);
            continue;
        }
        trace.sample(t, 0.7530, 25.00);
    }
    assert_eq!(trace.first_at(), Some(401 + 420));
}

#[test]
fn a_short_interval_within_three_samples_does_not_restart() {
    let mut trace = Trace::new();
    for t in (0..=600).filter(|t| !(350..352).contains(t)) {
        trace.sample(t, 0.7530, 25.00);
    }
    assert!(trace.run.gaps().is_empty());
    assert_eq!(trace.first_at(), Some(420));
}

#[test]
fn quantized_slow_drift_qualifies_and_the_snapshot_keeps_the_marker() {
    let mut trace = Trace::new();
    for t in 0..=600 {
        // 0.00005 Aw/min, reported with 4 decimals: steps of 0.0001 every 2 minutes.
        trace.sample(t, 0.2400 + 0.00005 * t as f64 / 60.0, 26.08);
    }
    assert_eq!(trace.first_at(), Some(420));
    let marker = trace.run.first_equilibrium().unwrap();
    assert_eq!(trace.run.samples()[marker.index].elapsed, secs(420));

    let after = trace.run.snapshot("Quantized", trace.at(500));
    assert_eq!(after.first_equilibrium, Some(marker));
    assert_eq!(after.criteria, Criteria::default());
    let before = trace.run.snapshot("Quantized", trace.at(419));
    assert_eq!(before.first_equilibrium, None);
}
