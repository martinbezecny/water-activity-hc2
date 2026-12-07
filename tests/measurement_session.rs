//! Measurement workflow transitions: start, complete, name, cancel, snapshot and save.
//!
//! The readings are the captured replies. The times are synthetic.

use std::time::{Duration, Instant};

use chrono::DateTime;
use water_activity::device::{Sample, Update};
use water_activity::measurement::{Gap, GapCause, Phase, Run, Session, TransitionError};
use water_activity::protocol::decode_frame;

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");

struct Clock(Instant);

impl Clock {
    fn at(&self, ms: u64) -> Instant {
        self.0 + Duration::from_millis(ms)
    }
    fn sample(&self, ms: u64) -> Update {
        Update::Sample(Sample {
            at: self.at(ms),
            reading: decode_frame(&REPLY[..REPLY.len() - 1]).unwrap(),
        })
    }
    fn run(&self) -> Run {
        let wall = DateTime::parse_from_rfc3339("2026-12-07T13:00:00+01:00").unwrap();
        Run::start(self.0, wall, Duration::from_secs(1))
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Records one sample per second from `from` to `to` seconds inclusive.
fn record_seconds(session: &mut Session, clock: &Clock, from: u64, to: u64) {
    for s in from..=to {
        session.record(&clock.sample(s * 1000)).unwrap();
    }
}

fn sample_count(session: &Session) -> usize {
    session.run().map_or(0, |r| r.samples().len())
}

#[test]
fn a_second_start_cannot_replace_the_active_run() {
    let clock = Clock(Instant::now());
    let mut session = Session::new();
    assert_eq!(session.phase(), Phase::Idle);
    session.start(clock.run()).unwrap();
    record_seconds(&mut session, &clock, 0, 4);

    let later = Clock(clock.at(60_000));
    assert_eq!(session.start(later.run()), Err(TransitionError::ActiveRun));
    assert_eq!(session.phase(), Phase::Recording);
    assert_eq!(sample_count(&session), 5);
    assert_eq!(session.run().unwrap().started(), clock.0);

    session.complete().unwrap();
    assert_eq!(session.start(later.run()), Err(TransitionError::ActiveRun));
    assert_eq!(session.phase(), Phase::Naming);
    assert_eq!(sample_count(&session), 5);
}

#[test]
fn naming_continues_acquisition_and_cancel_keeps_the_run() {
    let clock = Clock(Instant::now());
    let mut session = Session::new();
    session.start(clock.run()).unwrap();
    assert_eq!(session.cancel_naming(), Err(TransitionError::NotNaming));
    assert_eq!(session.set_name("x"), Err(TransitionError::NotNaming));
    record_seconds(&mut session, &clock, 0, 9);

    session.complete().unwrap();
    assert_eq!(session.complete(), Err(TransitionError::NotRecording));
    session.set_name("Vzorek č. 3 – šťáva").unwrap();
    record_seconds(&mut session, &clock, 10, 14);
    assert_eq!(sample_count(&session), 15);

    session.cancel_naming().unwrap();
    assert_eq!(session.phase(), Phase::Recording);
    assert_eq!(sample_count(&session), 15);
    record_seconds(&mut session, &clock, 15, 19);
    assert_eq!(sample_count(&session), 20);

    session.complete().unwrap();
    assert_eq!(session.name(), Some("Vzorek č. 3 – šťáva"));
}

#[test]
fn snapshots_five_samples_apart_have_different_ends() {
    let clock = Clock(Instant::now());
    let mut session = Session::new();
    session.start(clock.run()).unwrap();
    record_seconds(&mut session, &clock, 0, 10);
    session.complete().unwrap();
    session.set_name("Salt reference").unwrap();

    let first = session.snapshot(clock.at(10_500)).unwrap();
    record_seconds(&mut session, &clock, 11, 15);
    let second = session.snapshot(clock.at(15_500)).unwrap();

    assert_eq!(first.end, ms(10_500));
    assert_eq!(second.end, ms(15_500));
    assert_eq!(first.samples.len(), 11);
    assert_eq!(second.samples.len(), 16);
    assert_eq!(first.last_sample().unwrap().elapsed, ms(10_000));
    assert_eq!(second.last_sample().unwrap().elapsed, ms(15_000));
    assert_eq!(first.name, "Salt reference");
    assert_eq!(&second.samples[..11], &first.samples[..]);
}

#[test]
fn a_snapshot_leaves_out_later_events_and_keeps_an_open_gap_open() {
    let clock = Clock(Instant::now());
    let mut session = Session::new();
    session.start(clock.run()).unwrap();
    record_seconds(&mut session, &clock, 0, 5);
    session
        .record(&Update::Fault {
            at: clock.at(6_000),
            error: "port open, no reply from the probe".to_owned(),
        })
        .unwrap();
    session.record(&clock.sample(9_000)).unwrap();
    session.complete().unwrap();

    // The UI drained the 9 s sample, but the click happened at 8 s.
    let snapshot = session.snapshot(clock.at(8_000)).unwrap();
    assert_eq!(snapshot.samples.len(), 6);
    assert_eq!(
        snapshot.gaps,
        [Gap {
            start: ms(6_000),
            end: None,
            cause: GapCause::Fault("port open, no reply from the probe".to_owned()),
        }]
    );
    let later = session.snapshot(clock.at(9_000)).unwrap();
    assert_eq!(later.gaps[0].end, Some(ms(9_000)));
}

#[test]
fn save_needs_naming_a_name_and_a_reading() {
    let clock = Clock(Instant::now());
    let mut session = Session::new();
    assert_eq!(session.snapshot(clock.at(0)), Err(TransitionError::NoRun));
    session.start(clock.run()).unwrap();
    assert_eq!(
        session.begin_save(clock.at(0)).map(|_| ()),
        Err(TransitionError::NotNaming)
    );
    assert_eq!(
        session.snapshot(clock.at(0)).map(|_| ()),
        Err(TransitionError::NotNaming)
    );

    session.complete().unwrap();
    session.set_name("Sample").unwrap();
    assert_eq!(
        session.begin_save(clock.at(500)).map(|_| ()),
        Err(TransitionError::NoSamples)
    );
    session.record(&clock.sample(1_000)).unwrap();
    session.set_name("   ").unwrap();
    assert_eq!(
        session.begin_save(clock.at(1_500)).map(|_| ()),
        Err(TransitionError::NameRequired)
    );
    session.set_name("Sample").unwrap();
    assert!(session.begin_save(clock.at(1_500)).is_ok());
}

#[test]
fn failed_save_keeps_the_live_run_and_a_retry_can_succeed() {
    let clock = Clock(Instant::now());
    let mut session = Session::new();
    session.start(clock.run()).unwrap();
    record_seconds(&mut session, &clock, 0, 20);
    session.complete().unwrap();
    session.set_name("Apple purée").unwrap();

    let failed = session.begin_save(clock.at(20_200)).unwrap();
    // The write failed or the file chooser was canceled: no transition is applied.
    assert_eq!(session.phase(), Phase::Naming);
    assert_eq!(session.name(), Some("Apple purée"));
    record_seconds(&mut session, &clock, 21, 25);
    assert_eq!(sample_count(&session), 26);

    let retry = session.begin_save(clock.at(25_200)).unwrap();
    assert_eq!(failed.samples.len(), 21);
    assert_eq!(retry.samples.len(), 26);
    session.save_succeeded(retry.clone()).unwrap();

    assert_eq!(session.phase(), Phase::Review);
    assert_eq!(session.reviewed(), Some(&retry));
    assert_eq!(session.name(), Some("Apple purée"));
    assert!(session.run().is_none());

    // The saved run is frozen at its final sample.
    session.record(&clock.sample(26_000)).unwrap();
    assert_eq!(session.reviewed(), Some(&retry));
    let report = session.snapshot(clock.at(90_000)).unwrap();
    assert_eq!(report, retry);
    assert_eq!(report.last_sample().unwrap().elapsed, ms(25_000));
    assert_eq!(session.complete(), Err(TransitionError::NotRecording));
    assert_eq!(
        session.save_succeeded(retry.clone()),
        Err(TransitionError::NotNaming)
    );

    // A saved run is not active, so a new measurement can start.
    let next = Clock(clock.at(100_000));
    session.start(next.run()).unwrap();
    assert_eq!(session.phase(), Phase::Recording);
    assert_eq!(session.name(), Some(""));
}

#[test]
fn updates_without_a_live_run_are_ignored() {
    let clock = Clock(Instant::now());
    let mut session = Session::new();
    session.record(&clock.sample(0)).unwrap();
    assert_eq!(session, Session::new());
}
