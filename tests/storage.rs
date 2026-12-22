//! Run files, schema versions 1 and 2: the checked-in fixture, round trips and rejection.
//!
//! Readings come from the captured reply with synthetic values and times.

use std::time::{Duration, Instant};

use chrono::DateTime;
use serde_json::{Value, json};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::equilibrium::{Criteria, Equilibrium, METHOD_VERSION};
use water_activity::measurement::{Gap, GapCause, Run, RunSnapshot};
use water_activity::protocol::{Decimal, decode_frame};
use water_activity::storage::{StorageError, from_json, to_json};

const FIXTURE: &str = include_str!("fixtures/run-v1/completed.json");
const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn the_v1_fixture_reads_with_all_values() {
    let run = from_json(FIXTURE).unwrap();
    assert_eq!(run.name, "Vzorek č. 3 – šťáva");
    assert_eq!(
        run.started_wall,
        DateTime::parse_from_rfc3339("2026-12-07T13:00:00.250+01:00").unwrap()
    );
    assert_eq!(run.started_wall.offset().local_minus_utc(), 3600);
    assert_eq!(run.end, ms(9500));
    assert_eq!(run.device_name.as_deref(), Some("HC2-AW-USB"));
    assert_eq!(run.probe_serial.as_deref(), Some("0061823244"));
    assert_eq!(run.method_version, "linear-drift-trial-1");
    assert_eq!(run.criteria, Criteria::default());
    assert_eq!(run.expected_interval, ms(1000));

    let elapsed: Vec<Duration> = run.samples.iter().map(|s| s.elapsed).collect();
    assert_eq!(elapsed, [ms(0), ms(1000), ms(2000), ms(7000), ms(8000)]);
    let aw: Vec<String> = run
        .samples
        .iter()
        .map(|s| s.reading.aw.to_string())
        .collect();
    assert_eq!(aw, ["0.7530", "0.7531", "0.75", "0.7530", "0.7529"]);
    assert_eq!(run.samples[2].reading.humidity_raw.value, "75.00");
    assert_eq!(run.samples[2].reading.humidity_raw.unit, "%RH");
    assert_eq!(run.samples[1].reading.temperature_c.to_string(), "25.01");
    assert_eq!(
        run.samples[4].reading.probe_serial.as_deref(),
        Some("0061823244")
    );

    assert_eq!(
        run.gaps,
        [
            Gap {
                start: ms(3000),
                end: Some(ms(7000)),
                cause: GapCause::Disconnected("I/O error".to_owned()),
            },
            Gap {
                start: ms(9000),
                end: None,
                cause: GapCause::Fault("port open, no reply from the probe".to_owned()),
            },
        ]
    );
    assert_eq!(
        run.first_equilibrium,
        Some(Equilibrium {
            index: 4,
            elapsed: ms(8000)
        })
    );
}

#[test]
fn writing_the_fixture_back_gives_the_same_document() {
    let run = from_json(FIXTURE).unwrap();
    let written = to_json(&run);
    let mut expected: Value = serde_json::from_str(FIXTURE).unwrap();
    let mut actual: Value = serde_json::from_str(&written).unwrap();
    // The writer stamps its own version.
    assert_eq!(actual["app_version"], env!("CARGO_PKG_VERSION"));
    expected["app_version"] = Value::Null;
    actual["app_version"] = Value::Null;
    assert_eq!(actual, expected);
    assert_eq!(from_json(&written).unwrap(), run);
    assert!(written.ends_with('\n'));
}

/// A run with 1 Hz samples from 0 to `last` seconds, a disconnect from 100 to 110 s,
/// and constant values, recorded through the normal `Run` path.
fn recorded(last: u64) -> (Run, Instant) {
    let start = Instant::now();
    let wall = DateTime::parse_from_rfc3339("2026-12-07T14:00:00.125+01:00").unwrap();
    let mut run = Run::start(start, wall, Duration::from_secs(1));
    for s in 0..=last {
        if (101..=110).contains(&s) {
            continue;
        }
        let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
        let aw = if s % 2 == 0 { "0.7530" } else { "0.753" };
        reading.aw = Decimal::parse(aw).unwrap();
        reading.humidity_raw.value = aw.to_owned();
        reading.temperature_c = Decimal::parse("25.00").unwrap();
        run.record(&Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading,
        }))
        .unwrap();
        if s == 100 {
            run.record(&Update::Status(LinkStatus::Lost {
                at: start + Duration::from_millis(100_500),
                path: "/dev/ttyUSB0".to_owned(),
                error: "I/O error".to_owned(),
            }))
            .unwrap();
        }
    }
    (run, start)
}

fn assert_same_run(saved: &RunSnapshot, reloaded: &RunSnapshot) {
    assert_eq!(reloaded.name, saved.name);
    assert_eq!(reloaded.started_wall, saved.started_wall);
    assert_eq!(reloaded.end, saved.end);
    assert_eq!(reloaded.expected_interval, saved.expected_interval);
    assert_eq!(reloaded.gaps, saved.gaps);
    assert_eq!(reloaded.method_version, saved.method_version);
    assert_eq!(reloaded.criteria, saved.criteria);
    assert_eq!(reloaded.first_equilibrium, saved.first_equilibrium);
    assert_eq!(reloaded.device_name, saved.device_name);
    assert_eq!(reloaded.probe_serial, saved.probe_serial);
    assert_eq!(reloaded.samples.len(), saved.samples.len());
    for (i, (a, b)) in saved.samples.iter().zip(&reloaded.samples).enumerate() {
        assert_eq!(a.elapsed, b.elapsed, "sample {i}");
        // Same value and same recorded digits.
        assert_eq!(
            a.reading.aw.to_string(),
            b.reading.aw.to_string(),
            "sample {i}"
        );
        assert_eq!(
            a.reading.temperature_c.to_string(),
            b.reading.temperature_c.to_string(),
            "sample {i}"
        );
        assert_eq!(b.reading.humidity_raw.unit, "Aw");
    }
}

#[test]
fn a_completed_run_round_trips() {
    let (run, start) = recorded(700);
    let saved = run.snapshot("Apple purée", start + Duration::from_millis(700_250));
    assert!(saved.first_equilibrium.is_some());
    assert_eq!(saved.device_name.as_deref(), Some("HC2-AW-USB"));
    let text = to_json(&saved);
    assert!(text.contains("\"outcome\": \"equilibrium_reached\""));
    let reloaded = from_json(&text).unwrap();
    assert_same_run(&saved, &reloaded);
    assert_eq!(reloaded.samples.len(), 691);
    assert_eq!(reloaded.samples[1].reading.aw.to_string(), "0.753");
    assert_eq!(reloaded.method_version, METHOD_VERSION);
}

#[test]
fn an_early_stop_round_trips_with_its_outcome() {
    let (run, start) = recorded(200);
    let saved = run.snapshot("Early stop", start + Duration::from_millis(200_999));
    assert_eq!(saved.first_equilibrium, None);
    let text = to_json(&saved);
    assert!(text.contains("\"outcome\": \"equilibrium_not_reached\""));
    assert!(text.contains("\"first_equilibrium_index\": null"));
    let reloaded = from_json(&text).unwrap();
    assert_same_run(&saved, &reloaded);
    assert_eq!(reloaded.end, ms(200_999));
}

type Edit = Box<dyn FnOnce(&mut Value)>;

fn edited(change: impl FnOnce(&mut Value)) -> String {
    let mut value: Value = serde_json::from_str(FIXTURE).unwrap();
    change(&mut value);
    value.to_string()
}

fn reason(text: &str) -> String {
    match from_json(text) {
        Err(StorageError::Invalid(reason)) => reason,
        other => panic!("expected Invalid, got {other:?}"),
    }
}

#[test]
fn a_newer_version_is_rejected_with_an_explanation() {
    let text = edited(|v| v["schema_version"] = json!(3));
    let error = from_json(&text).unwrap_err();
    assert!(
        matches!(error, StorageError::UnsupportedVersion(3)),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(
        message.contains("version 3") && message.contains("reads versions up to 2"),
        "{message}"
    );
}

#[test]
fn files_of_another_kind_are_rejected() {
    assert!(matches!(
        from_json("{\"hello\": 1}"),
        Err(StorageError::NotARunFile)
    ));
    assert!(matches!(
        from_json(&edited(|v| v["schema"] = json!("other"))),
        Err(StorageError::NotARunFile)
    ));
    assert!(matches!(from_json("not json"), Err(StorageError::Json(_))));
    assert!(matches!(from_json("[1, 2]"), Err(StorageError::Json(_))));
    assert!(matches!(
        from_json(&FIXTURE[..FIXTURE.len() / 2]),
        Err(StorageError::Json(_))
    ));
    assert!(matches!(
        from_json(&edited(|v| v["extra"] = json!(true))),
        Err(StorageError::Json(_))
    ));
    assert!(matches!(
        from_json(&edited(|v| v["schema_version"] = json!(0))),
        Err(StorageError::Invalid(_))
    ));
}

#[test]
fn an_invalid_marker_or_outcome_is_rejected() {
    let r = reason(&edited(|v| v["first_equilibrium_index"] = json!(5)));
    assert!(r.contains("marker points to sample 5 of 5"), "{r}");
    let r = reason(&edited(|v| v["outcome"] = json!("equilibrium_not_reached")));
    assert!(r.contains("does not match"), "{r}");
    let r = reason(&edited(|v| v["first_equilibrium_index"] = Value::Null));
    assert!(r.contains("does not match"), "{r}");
}

#[test]
fn impossible_values_are_rejected() {
    let cases: Vec<(&str, Edit)> = vec![
        (
            "out of order",
            Box::new(|v| v["samples"][3]["elapsed_ms"] = json!(500)),
        ),
        (
            "after the end",
            Box::new(|v| v["elapsed_end_ms"] = json!(7500)),
        ),
        (
            "not a decimal",
            Box::new(|v| v["samples"][0]["aw"] = json!("1e5")),
        ),
        (
            "not a decimal",
            Box::new(|v| v["samples"][0]["temperature_c"] = json!("NaN")),
        ),
        (
            "does not match",
            Box::new(|v| v["samples"][2]["aw"] = json!("0.76")),
        ),
        (
            "unknown unit",
            Box::new(|v| v["samples"][2]["humidity_unit"] = json!("g/m3")),
        ),
        ("gap 0", Box::new(|v| v["gaps"][0]["end_ms"] = json!(2000))),
        ("gap 0", Box::new(|v| v["gaps"][0]["end_ms"] = Value::Null)),
        // A gap must end at the first sample after its start.
        ("gap 0", Box::new(|v| v["gaps"][0]["end_ms"] = json!(6500))),
        ("gap 0", Box::new(|v| v["gaps"][0]["end_ms"] = json!(8000))),
        // A sample inside the gap.
        (
            "gap 0",
            Box::new(|v| v["gaps"][0]["start_ms"] = json!(1500)),
        ),
        // An open gap with a sample after its start.
        (
            "gap 1",
            Box::new(|v| v["gaps"][1]["start_ms"] = json!(7500)),
        ),
        // Overlapping gaps.
        (
            "gap 1",
            Box::new(|v| {
                v["gaps"][1] = json!({ "start_ms": 5000, "end_ms": 7000, "cause": { "type": "missed_samples" } });
            }),
        ),
        (
            "no samples",
            Box::new(|v| {
                v["samples"] = json!([]);
                v["gaps"] = json!([]);
                v["first_equilibrium_index"] = Value::Null;
                v["outcome"] = json!("equilibrium_not_reached");
            }),
        ),
        ("sample name", Box::new(|v| v["sample_name"] = json!("  "))),
        (
            "started_at",
            Box::new(|v| v["started_at"] = json!("yesterday")),
        ),
        (
            "method",
            Box::new(|v| v["method"]["aw_per_minute"] = json!(0.0)),
        ),
        (
            "method",
            Box::new(|v| v["method"]["expected_interval_ms"] = json!(0)),
        ),
        (
            "too large",
            Box::new(|v| {
                v["method"]["expected_interval_ms"] = json!(u64::MAX);
                v["method"]["gap_intervals"] = json!(u32::MAX);
            }),
        ),
        (
            "too large",
            Box::new(|v| v["method"]["gap_intervals"] = json!(1001)),
        ),
        (
            "too large",
            Box::new(|v| v["method"]["window_ms"] = json!(86_400_001)),
        ),
        (
            "elapsed_end_ms is too large",
            Box::new(|v| v["elapsed_end_ms"] = json!(u64::MAX)),
        ),
        // Version 1 has no gap for a suspend.
        (
            "gap 0 has a cause that version 1 does not have",
            Box::new(|v| v["gaps"][0]["cause"] = json!({ "type": "suspended" })),
        ),
    ];
    for (expected, change) in cases {
        let r = reason(&edited(change));
        assert!(r.contains(expected), "{expected}: {r}");
    }
}

#[test]
fn a_missed_samples_gap_and_a_final_open_gap_are_valid() {
    let text = edited(|v| {
        v["gaps"][0] =
            json!({ "start_ms": 2000, "end_ms": 7000, "cause": { "type": "missed_samples" } });
        v["gaps"][1]["start_ms"] = json!(8000);
    });
    let run = from_json(&text).unwrap();
    assert_eq!(run.gaps[0].start, ms(2000));
    assert_eq!(run.gaps[1].start, ms(8000));
}

#[test]
fn write_atomic_never_touches_an_existing_temporary_name() {
    let dir = std::env::temp_dir().join(format!("wa-temp-collision-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let destination = dir.join("batch.json");
    // Entries with the names that the writer of this process tries first.
    let pid = std::process::id();
    let decoys: Vec<_> = (0..64)
        .map(|n| dir.join(format!(".wa-{pid}-{n}.tmp")))
        .collect();
    for decoy in &decoys {
        std::fs::write(decoy, b"keep").unwrap();
    }
    water_activity::storage::write_atomic(&destination, b"new").unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), b"new");
    for decoy in &decoys {
        assert_eq!(
            std::fs::read(decoy).unwrap(),
            b"keep",
            "{}",
            decoy.display()
        );
    }
    let entries = std::fs::read_dir(&dir).unwrap().count();
    assert_eq!(entries, decoys.len() + 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_recovery_in_the_millisecond_of_the_fault_reopens() {
    let start = Instant::now();
    let wall = DateTime::parse_from_rfc3339("2026-12-07T14:00:00+01:00").unwrap();
    let mut run = Run::start(start, wall, Duration::from_secs(1));
    let reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    let sample = |micros: u64| {
        Update::Sample(Sample {
            at: start + Duration::from_micros(micros),
            reading: reading.clone(),
        })
    };
    run.record(&sample(0)).unwrap();
    run.record(&Update::Fault {
        at: start + Duration::from_micros(1_000_100),
        error: "port open, no reply from the probe".to_owned(),
    })
    .unwrap();
    run.record(&sample(1_000_900)).unwrap();
    run.record(&sample(2_000_000)).unwrap();
    let saved = run.snapshot("Same millisecond", start + Duration::from_secs(3));
    let reloaded = from_json(&to_json(&saved)).unwrap();
    assert_eq!(reloaded.gaps[0].start, ms(1000));
    assert_eq!(reloaded.gaps[0].end, Some(ms(1000)));
    assert_eq!(
        water_activity::plot::segments(&reloaded.samples, &reloaded.gaps),
        [0..1, 1..3]
    );
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wa-storage-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn two_saves_to_one_derived_path_never_replace_each_other() {
    use water_activity::storage::destination;
    let dir = scratch_dir("derived-race");
    // Both writers resolve the same absent path before either writes.
    let first = destination(&dir.join("batch"), "json").unwrap();
    let second = destination(&dir.join("batch"), "json").unwrap();
    assert!(!first.replace);
    first.write(b"first").unwrap();
    let error = second.write(b"second").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(dir.join("batch.json")).unwrap(), b"first");
    // A path that the chooser confirmed is replaced.
    let confirmed = destination(&dir.join("batch.json"), "json").unwrap();
    assert!(confirmed.replace);
    confirmed.write(b"third").unwrap();
    assert_eq!(std::fs::read(dir.join("batch.json")).unwrap(), b"third");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_name_of_the_maximum_length_is_written_and_replaced() {
    let dir = scratch_dir("long-name");
    // 255 bytes: the longest file name on ext4 and NTFS.
    let path = dir.join(format!("{}.json", "a".repeat(250)));
    water_activity::storage::write_atomic(&path, b"one").unwrap();
    water_activity::storage::write_atomic(&path, b"two").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"two");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_percent_rh_reading_from_the_probe_round_trips() {
    let start = Instant::now();
    let wall = DateTime::parse_from_rfc3339("2026-12-07T14:00:00+01:00").unwrap();
    let mut run = Run::start(start, wall, Duration::from_secs(1));
    // Synthetic: the probe sent " 7.5" with unit "%rh " (decoder accepts any case).
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    reading.aw = Decimal::parse("7.5")
        .unwrap()
        .percent_to_fraction()
        .unwrap();
    reading.humidity_raw.value = " 7.5".to_owned();
    reading.humidity_raw.unit = "%rh ".to_owned();
    run.record(&Update::Sample(Sample { at: start, reading }))
        .unwrap();
    let saved = run.snapshot("RH", start + Duration::from_secs(1));
    let text = to_json(&saved);
    assert!(text.contains("\"humidity_unit\": \"%RH\""), "{text}");
    let reloaded = from_json(&text).unwrap();
    assert_eq!(reloaded.samples[0].reading.aw.to_string(), "0.075");
    assert_eq!(reloaded.samples[0].reading.humidity_raw.value, "7.5");
}

#[cfg(unix)]
#[test]
fn a_replaced_file_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch_dir("permissions");
    let path = dir.join("batch.json");
    std::fs::write(&path, b"old").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    water_activity::storage::write_atomic(&path, b"new").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A run of 10 constant minutes at 1 Hz with sub-millisecond offsets and one fault,
/// so it reaches equilibrium.
fn reached_run() -> RunSnapshot {
    let start = Instant::now();
    let wall = DateTime::parse_from_rfc3339("2026-12-07T14:00:00+01:00").unwrap();
    let mut run = Run::start(start, wall, Duration::from_secs(1));
    let reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    for s in 0..600u64 {
        let at = start + Duration::from_micros(s * 1_000_000 + 700);
        if s == 30 {
            run.record(&Update::Fault {
                at,
                error: "port open, no reply from the probe".to_owned(),
            })
            .unwrap();
            continue;
        }
        run.record(&Update::Sample(Sample {
            at,
            reading: reading.clone(),
        }))
        .unwrap();
    }
    run.snapshot("Reached", start + Duration::from_secs(600))
}

#[test]
fn the_stored_equilibrium_is_checked_against_the_samples() {
    use water_activity::measurement::MarkerCheck;
    let saved = reached_run();
    let live = saved.first_equilibrium.expect("equilibrium");
    let reloaded = from_json(&to_json(&saved)).unwrap();
    // The file keeps whole milliseconds.
    let marker = reloaded.first_equilibrium.unwrap();
    assert_eq!(marker.index, live.index);
    assert_eq!(marker.elapsed.as_millis(), live.elapsed.as_millis());
    assert_eq!(reloaded.marker_check, MarkerCheck::Confirmed);

    // An earlier marker than the samples support.
    let mut value: Value = serde_json::from_str(&to_json(&saved)).unwrap();
    value["first_equilibrium_index"] = json!(100);
    let edited = from_json(&value.to_string()).unwrap();
    assert_eq!(edited.first_equilibrium.unwrap().index, 100);
    assert_eq!(edited.marker_check, MarkerCheck::Differs(Some(marker)));

    // A marker removed from a run that reached equilibrium.
    value["first_equilibrium_index"] = Value::Null;
    value["outcome"] = json!("equilibrium_not_reached");
    let edited = from_json(&value.to_string()).unwrap();
    assert_eq!(edited.marker_check, MarkerCheck::Differs(Some(marker)));

    // A marker within the tolerance of the millisecond times is accepted.
    value["first_equilibrium_index"] = json!(marker.index + 2);
    value["outcome"] = json!("equilibrium_reached");
    let edited = from_json(&value.to_string()).unwrap();
    assert_eq!(edited.marker_check, MarkerCheck::Confirmed);

    // The 9-second fixture cannot reach equilibrium with the default criteria.
    let fixture = from_json(FIXTURE).unwrap();
    assert_eq!(fixture.marker_check, MarkerCheck::Differs(None));
    // Another method cannot be checked.
    let other = FIXTURE.replace(METHOD_VERSION, "another-method-2");
    assert_eq!(
        from_json(&other).unwrap().marker_check,
        MarkerCheck::Unchecked
    );
}

#[test]
fn only_a_run_with_a_suspend_is_written_as_version_2() {
    let mut saved = from_json(FIXTURE).unwrap();
    assert!(to_json(&saved).contains("\"schema_version\": 1"));

    saved.gaps[0].cause = GapCause::Suspended;
    let text = to_json(&saved);
    assert!(text.contains("\"schema_version\": 2"), "{text}");
    assert!(text.contains("\"type\": \"suspended\""), "{text}");
    assert_eq!(from_json(&text).unwrap(), saved);
}

#[test]
fn the_v2_fixture_reads_with_its_suspend() {
    let run = from_json(include_str!("fixtures/run-v2/suspended.json")).unwrap();
    assert_eq!(run.samples.len(), 4);
    assert_eq!(
        run.gaps,
        [Gap {
            start: ms(1000),
            end: Some(ms(3_602_000)),
            cause: GapCause::Suspended,
        }]
    );
    let written: Value = serde_json::from_str(&to_json(&run)).unwrap();
    assert_eq!(written["schema_version"], json!(2));
}

/// A live detector restarts at a gap, so a file cannot hide one from the check.
#[test]
fn a_removed_gap_record_does_not_confirm_an_earlier_marker() {
    use water_activity::measurement::MarkerCheck;
    let start = Instant::now();
    let wall = DateTime::parse_from_rfc3339("2026-12-07T14:00:00+01:00").unwrap();
    let mut run = Run::start(start, wall, Duration::from_secs(1));
    let reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    for s in (0..200u64).chain(300..900) {
        run.record(&Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading: reading.clone(),
        }))
        .unwrap();
    }
    let saved = run.snapshot("Gap", start + Duration::from_secs(900));
    let marker = saved.first_equilibrium.unwrap();
    assert_eq!(marker.elapsed, Duration::from_secs(720));
    let mut value: Value = serde_json::from_str(&to_json(&saved)).unwrap();
    assert_eq!(
        from_json(&value.to_string()).unwrap().marker_check,
        MarkerCheck::Confirmed
    );

    value["gaps"] = json!([]);
    // The sample at 420 s: 200 samples before the gap, then 120.
    value["first_equilibrium_index"] = json!(320);
    let edited = from_json(&value.to_string()).unwrap();
    assert_eq!(
        edited.first_equilibrium.unwrap().elapsed,
        Duration::from_secs(420)
    );
    assert_eq!(edited.marker_check, MarkerCheck::Differs(Some(marker)));
}

#[test]
fn an_unchecked_marker_gives_a_warning() {
    use water_activity::display::marker_warning;
    let other = FIXTURE.replace(METHOD_VERSION, "another-method-2");
    let run = from_json(&other).unwrap();
    let warning = marker_warning(run.marker_check).unwrap();
    assert!(
        warning.starts_with("The equilibrium was not checked"),
        "{warning}"
    );
}

#[test]
fn a_file_that_cannot_be_read_is_not_called_damaged() {
    let dir = scratch_dir("absent");
    let error = water_activity::storage::open_file(&dir.join("absent.json")).unwrap_err();
    assert!(matches!(error, StorageError::Io(_)), "{error:?}");
    assert!(!error.to_string().contains("damaged"), "{error}");
    std::fs::write(dir.join("latin1.json"), b"{\"a\": \"\xb0\"}").unwrap();
    let error = water_activity::storage::open_file(&dir.join("latin1.json")).unwrap_err();
    assert!(error.to_string().contains("not UTF-8"), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}
