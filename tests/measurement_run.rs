//! Run recording from replayed worker updates with known times.
//!
//! The readings are the captured replies. The times, faults and disconnects are synthetic.

use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::measurement::{Gap, GapCause, RecordError, Run};
use water_activity::protocol::{Reading, decode_frame};

const REPLIES: [&[u8]; 4] = [
    include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-addressed-2.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-broadcast-1.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-broadcast-2.bin"),
];

fn reading(n: usize) -> Reading {
    let reply = REPLIES[n % REPLIES.len()];
    decode_frame(&reply[..reply.len() - 1]).unwrap()
}

struct Clock(Instant);

impl Clock {
    fn at(&self, ms: u64) -> Instant {
        self.0 + Duration::from_millis(ms)
    }
    fn sample(&self, ms: u64, n: usize) -> Update {
        Update::Sample(Sample {
            at: self.at(ms),
            reading: reading(n),
        })
    }
    fn fault(&self, ms: u64) -> Update {
        Update::Fault {
            at: self.at(ms),
            error: "port open, no reply from the probe".to_owned(),
        }
    }
    fn lost(&self, ms: u64) -> Update {
        Update::Status(LinkStatus::Lost {
            at: self.at(ms),
            path: "/dev/ttyUSB0".to_owned(),
            error: "I/O error".to_owned(),
        })
    }
}

fn wall() -> DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339("2026-12-07T12:28:36.250+01:00").unwrap()
}

fn new_run(clock: &Clock) -> Run {
    Run::start(clock.0, wall(), Duration::from_secs(1))
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Ten minutes at 1 Hz with jitter, one fault, one unplug and one silent stall.
fn sequence(clock: &Clock) -> (Vec<Update>, Vec<u64>) {
    let mut updates = Vec::new();
    let mut times = Vec::new();
    let mut n = 0;
    for second in 0..600u64 {
        let t = second * 1000 + 37 * (second % 5);
        match second {
            100 => updates.push(clock.fault(t)),
            200 => {
                updates.push(clock.lost(t));
                updates.push(Update::Status(LinkStatus::NoPort));
            }
            201..=214 => {}
            215 => {
                updates.push(Update::Status(LinkStatus::Open {
                    path: "/dev/ttyUSB0".to_owned(),
                }));
                updates.push(clock.fault(t));
            }
            301..=304 => {}
            _ => {
                updates.push(clock.sample(t, n));
                times.push(t);
                n += 1;
            }
        }
    }
    (updates, times)
}

#[test]
fn batched_replay_keeps_count_units_and_times() {
    let clock = Clock(Instant::now());
    let (updates, times) = sequence(&clock);

    let mut one_by_one = new_run(&clock);
    for update in &updates {
        one_by_one.record(update).unwrap();
    }

    // The UI drains whatever arrived since the last frame.
    let mut batched = new_run(&clock);
    let mut rest = updates.as_slice();
    for size in [1usize, 7, 3, 50, 2, 120].iter().cycle() {
        if rest.is_empty() {
            break;
        }
        let (batch, tail) = rest.split_at((*size).min(rest.len()));
        let drained: Vec<Update> = batch.to_vec();
        for update in &drained {
            batched.record(update).unwrap();
        }
        rest = tail;
    }

    assert_eq!(batched, one_by_one);
    let samples = batched.samples();
    assert_eq!(samples.len(), times.len());
    assert_eq!(samples.len(), 600 - 1 - 16 - 4);
    for (i, (sample, &t)) in samples.iter().zip(&times).enumerate() {
        assert_eq!(sample.elapsed, ms(t), "sample {i}");
        let mut expected = reading(i);
        assert_eq!(expected.fields.len(), 19);
        // The run keeps no raw reply fields.
        expected.fields.clear();
        assert_eq!(sample.reading, expected, "sample {i}");
        assert_eq!(sample.reading.humidity_raw.unit, "Aw ");
        assert_eq!(sample.reading.temperature_raw.unit, "\u{b0}C");
        assert_eq!(sample.reading.aw.scale(), 4);
    }
    assert_eq!(batched.started_wall(), wall());
}

#[test]
fn faults_disconnects_and_stalls_become_gaps() {
    let clock = Clock(Instant::now());
    let (updates, _) = sequence(&clock);
    let mut run = new_run(&clock);
    for update in &updates {
        run.record(update).unwrap();
    }
    assert_eq!(
        run.gaps(),
        [
            Gap {
                start: ms(100_000),
                end: Some(ms(101_037)),
                cause: GapCause::Fault("port open, no reply from the probe".to_owned()),
            },
            Gap {
                start: ms(200_000),
                end: Some(ms(216_037)),
                cause: GapCause::Disconnected("I/O error".to_owned()),
            },
            Gap {
                start: ms(300_000),
                end: Some(ms(305_000)),
                cause: GapCause::MissedSamples,
            },
        ]
    );
    assert_eq!(run.open_gap(), None);
}

#[test]
fn three_expected_intervals_is_not_yet_a_gap() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock);
    run.record(&clock.sample(0, 0)).unwrap();
    run.record(&clock.sample(3_000, 1)).unwrap();
    assert!(run.gaps().is_empty());
    run.record(&clock.sample(6_001, 2)).unwrap();
    assert_eq!(
        run.gaps(),
        [Gap {
            start: ms(3_000),
            end: Some(ms(6_001)),
            cause: GapCause::MissedSamples,
        }]
    );
}

#[test]
fn late_first_sample_is_a_gap_from_the_start() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock);
    run.record(&clock.sample(2_900, 0)).unwrap();
    assert!(run.gaps().is_empty());

    let mut late = new_run(&clock);
    late.record(&clock.sample(3_500, 0)).unwrap();
    assert_eq!(
        late.gaps(),
        [Gap {
            start: Duration::ZERO,
            end: Some(ms(3_500)),
            cause: GapCause::MissedSamples,
        }]
    );
}

#[test]
fn open_gap_keeps_its_first_cause_and_time_advances() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock);
    run.record(&clock.sample(0, 0)).unwrap();
    run.record(&clock.fault(1_000)).unwrap();
    run.record(&clock.fault(2_000)).unwrap();
    run.record(&clock.lost(3_000)).unwrap();
    run.record(&Update::Status(LinkStatus::NoPort)).unwrap();

    assert_eq!(run.gaps().len(), 1);
    let gap = run.open_gap().expect("open gap");
    assert_eq!(gap.start, ms(1_000));
    assert_eq!(
        gap.cause,
        GapCause::Fault("port open, no reply from the probe".to_owned())
    );
    assert_eq!(run.elapsed_at(clock.at(9_000)), ms(9_000));
    assert_eq!(run.last_sample().unwrap().elapsed, Duration::ZERO);

    run.record(&clock.sample(9_500, 1)).unwrap();
    assert_eq!(run.gaps()[0].end, Some(ms(9_500)));
    assert_eq!(run.open_gap(), None);
    assert_eq!(run.samples().len(), 2);
}

#[test]
fn events_before_start_or_out_of_order_are_rejected_unchanged() {
    let clock = Clock(Instant::now());
    let start = Clock(clock.at(10_000));
    let mut run = new_run(&start);

    let early = clock.sample(9_999, 0);
    assert_eq!(run.record(&early), Err(RecordError::BeforeStart));
    assert_eq!(run, new_run(&start));

    run.record(&start.sample(5_000, 0)).unwrap();
    let before = run.clone();
    assert_eq!(
        run.record(&start.sample(4_999, 1)),
        Err(RecordError::OutOfOrder)
    );
    assert_eq!(
        run.record(&start.fault(4_000)),
        Err(RecordError::OutOfOrder)
    );
    assert_eq!(run, before);

    // An event at the same instant as the last one is in order.
    run.record(&start.fault(5_000)).unwrap();
    assert_eq!(run.open_gap().unwrap().start, ms(5_000));
}

#[test]
fn start_now_records_local_wall_time_with_offset() {
    let before = Local::now();
    let run = Run::start_now();
    let after = Local::now();
    let wall = run.started_wall();
    assert!(wall >= before && wall <= after, "{wall}");
    assert_eq!(wall.offset(), after.fixed_offset().offset());
    assert!(run.samples().is_empty());
    assert_eq!(run.expected_interval(), Duration::from_secs(1));
}

fn from_probe(clock: &Clock, ms: u64, n: usize, serial: &str) -> Update {
    let mut reading = reading(n);
    reading.probe_serial = Some(serial.to_owned());
    Update::Sample(Sample {
        at: clock.at(ms),
        reading,
    })
}

#[test]
fn a_sample_from_another_probe_is_not_recorded_and_interrupts_the_run() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock);
    for second in 0..5 {
        run.record(&from_probe(&clock, second * 1000, 0, "A-1"))
            .unwrap();
    }
    assert_eq!(run.probe_serial(), Some("A-1"));

    // The operator switches ports: the worker reports the closed port.
    run.record(&Update::Status(LinkStatus::Lost {
        at: clock.at(5000),
        path: "/dev/ttyUSB0".to_owned(),
        error: "port closed to use another port".to_owned(),
    }))
    .unwrap();
    let error = run.record(&from_probe(&clock, 6000, 1, "B-2")).unwrap_err();
    assert_eq!(
        error,
        RecordError::OtherProbe {
            run: "A-1".to_owned(),
            sample: "B-2".to_owned()
        }
    );
    assert!(
        error.to_string().contains("probe B-2 is not the probe"),
        "{error}"
    );
    assert_eq!(run.samples().len(), 5);
    assert!(run.open_gap().is_some());

    // The snapshot keeps the probe of the run.
    let snapshot_before = run.snapshot("x", clock.at(6500));
    assert_eq!(snapshot_before.probe_serial.as_deref(), Some("A-1"));

    // Probe A returns: the gap ends at its first sample.
    run.record(&from_probe(&clock, 9000, 2, "A-1")).unwrap();
    assert_eq!(run.samples().len(), 6);
    assert_eq!(
        run.gaps(),
        [Gap {
            start: ms(5000),
            end: Some(ms(9000)),
            cause: GapCause::Disconnected("port closed to use another port".to_owned()),
        }]
    );
}

#[test]
fn a_reconnect_to_another_probe_opens_a_gap_and_keeps_the_identity() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock);
    run.record(&from_probe(&clock, 0, 0, "A-1")).unwrap();
    run.record(&from_probe(&clock, 1000, 0, "A-1")).unwrap();
    assert!(run.record(&from_probe(&clock, 2000, 1, "B-2")).is_err());
    assert!(run.record(&from_probe(&clock, 3000, 1, "B-2")).is_err());
    assert_eq!(run.samples().len(), 2);
    assert_eq!(run.gaps().len(), 1);
    assert_eq!(run.gaps()[0].start, ms(2000));
    assert!(matches!(&run.gaps()[0].cause, GapCause::Fault(m) if m.contains("B-2")));

    let snapshot = run.snapshot("x", clock.at(3500));
    assert_eq!(snapshot.probe_serial.as_deref(), Some("A-1"));
    let reloaded =
        water_activity::storage::from_json(&water_activity::storage::to_json(&snapshot)).unwrap();
    assert!(
        reloaded
            .samples
            .iter()
            .all(|s| s.reading.probe_serial.as_deref() == Some("A-1"))
    );
}

#[test]
fn a_sample_without_a_serial_does_not_resume_a_bound_run() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock);
    run.record(&from_probe(&clock, 0, 0, "A-1")).unwrap();
    run.record(&clock.lost(1000)).unwrap();
    let mut anonymous = reading(1);
    anonymous.probe_serial = None;
    let error = run
        .record(&Update::Sample(Sample {
            at: clock.at(2000),
            reading: anonymous,
        }))
        .unwrap_err();
    assert_eq!(
        error,
        RecordError::UnknownProbe {
            run: "A-1".to_owned()
        }
    );
    assert_eq!(run.samples().len(), 1);
    assert!(run.open_gap().is_some());
    assert_eq!(run.stability().aw_slope, None);

    run.record(&from_probe(&clock, 3000, 2, "A-1")).unwrap();
    assert_eq!(run.samples().len(), 2);
    assert_eq!(run.gaps()[0].end, Some(ms(3000)));
    let reloaded = water_activity::storage::from_json(&water_activity::storage::to_json(
        &run.snapshot("x", clock.at(3500)),
    ))
    .unwrap();
    assert_eq!(reloaded.samples.len(), 2);
    assert_eq!(reloaded.samples[1].elapsed, ms(3000));
    assert_eq!(reloaded.gaps[0].end, Some(ms(3000)));
}

fn suspended(clock: &Clock, ms: u64, total: u64) -> Update {
    Update::Suspended {
        at: clock.at(ms),
        total: Duration::from_secs(total),
    }
}

/// `Instant` stands still during a suspend, so the next sample is one second later on
/// that clock.
#[test]
fn a_suspend_is_a_gap_with_its_real_length_and_restarts_the_window() {
    let clock = Clock(Instant::now());
    // The computer was suspended for 100 s before the start of the run.
    let mut run = new_run(&clock).with_suspended_total(Duration::from_secs(100));
    for second in 0..=400 {
        run.record(&clock.sample(second * 1000, 0)).unwrap();
    }
    assert!(run.stability().eligible_since.is_some());
    assert_eq!(run.first_equilibrium(), None);

    run.record(&suspended(&clock, 400_500, 100 + 7200)).unwrap();
    assert_eq!(run.elapsed_at(clock.at(400_500)), ms(400_500 + 7_200_000));
    run.record(&clock.sample(401_000, 0)).unwrap();
    assert_eq!(
        run.gaps(),
        [Gap {
            start: ms(400_000),
            end: Some(ms(401_000 + 7_200_000)),
            cause: GapCause::Suspended,
        }]
    );
    assert_eq!(run.stability().eligible_since, None);
    for second in 402..=821 {
        run.record(&clock.sample(second * 1000, 0)).unwrap();
    }
    // 7 minutes after the suspend, not after the start.
    let first = run.first_equilibrium().unwrap();
    assert_eq!(first.elapsed, ms(821_000 + 7_200_000));

    let saved = run.snapshot("x", clock.at(822_000));
    let reloaded =
        water_activity::storage::from_json(&water_activity::storage::to_json(&saved)).unwrap();
    assert_eq!(reloaded.gaps, saved.gaps);
    assert_eq!(reloaded.first_equilibrium, saved.first_equilibrium);
    assert_eq!(
        reloaded.marker_check,
        water_activity::measurement::MarkerCheck::Confirmed
    );
}

#[test]
fn a_suspend_in_an_open_gap_makes_it_longer_and_one_before_the_start_is_ignored() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock).with_suspended_total(Duration::from_secs(100));
    run.record(&clock.sample(0, 0)).unwrap();
    // The worker reports a suspend from before the start late.
    run.record(&suspended(&clock, 500, 100)).unwrap();
    assert!(run.gaps().is_empty());
    assert_eq!(run.suspended(), Duration::ZERO);

    run.record(&clock.lost(1000)).unwrap();
    run.record(&suspended(&clock, 2000, 160)).unwrap();
    run.record(&clock.sample(3000, 1)).unwrap();
    assert_eq!(
        run.gaps(),
        [Gap {
            start: ms(1000),
            end: Some(ms(63_000)),
            cause: GapCause::Disconnected("I/O error".to_owned()),
        }]
    );
}

#[test]
fn a_run_with_unidentified_samples_does_not_take_a_later_serial() {
    let clock = Clock(Instant::now());
    let mut run = new_run(&clock);
    let mut anonymous = reading(0);
    anonymous.probe_serial = None;
    let anonymous = |ms: u64| {
        Update::Sample(Sample {
            at: clock.at(ms),
            reading: anonymous.clone(),
        })
    };
    run.record(&anonymous(0)).unwrap();
    run.record(&clock.lost(1000)).unwrap();
    let error = run.record(&from_probe(&clock, 2000, 1, "B-2")).unwrap_err();
    assert_eq!(
        error,
        RecordError::UnidentifiedRun {
            sample: "B-2".to_owned()
        }
    );
    assert!(error.to_string().contains("start a new measurement"));
    assert!(run.open_gap().is_some());
    let snapshot = run.snapshot("x", clock.at(2500));
    assert_eq!(snapshot.samples.len(), 1);
    assert_eq!(snapshot.probe_serial, None);

    // Samples without a serial continue the run.
    run.record(&anonymous(3000)).unwrap();
    assert_eq!(run.samples().len(), 2);
    assert!(run.open_gap().is_none());
}
