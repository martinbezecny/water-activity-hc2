//! Development check: writes a PDF report of a synthetic 50-minute run.
//!
//! `cargo run --example sample_report -- OUTPUT.pdf [early | --from RUN.json]`
//!
//! The values are synthetic; the reply bytes come from the captured fixture.

use std::time::{Duration, Instant};

use chrono::Local;
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::measurement::Run;
use water_activity::pdf;
use water_activity::protocol::{Decimal, decode_frame};
use water_activity::report::{ReportPlan, plan};

const REPLY: &[u8] = include_bytes!("../tests/fixtures/hc2-aw-usb/reply-addressed-1.bin");

fn main() {
    let mut args = std::env::args().skip(1);
    let output = args.next().expect("OUTPUT.pdf");
    let option = args.next();
    if option.as_deref() == Some("--from") {
        let input = args.next().expect("RUN.json");
        let snapshot = water_activity::storage::open_file(std::path::Path::new(&input))
            .unwrap_or_else(|e| panic!("{e}"));
        let selection = match plan(snapshot).expect("samples") {
            ReportPlan::Direct(selection) => selection,
            ReportPlan::Choose {
                snapshot, current, ..
            } => water_activity::report::choose(snapshot, current),
        };
        std::fs::write(
            &output,
            pdf::render(&selection, Local::now().fixed_offset()),
        )
        .unwrap();
        println!("wrote {output}");
        return;
    }
    let early = option.as_deref() == Some("early");
    let minutes = if early { 12 } else { 50 };
    let start = Instant::now();
    let now = start + Duration::from_secs(minutes * 60);
    let wall = Local::now().fixed_offset() - chrono::Duration::minutes(minutes as i64);
    let mut run = Run::start(start, wall, Duration::from_secs(1));
    for second in 0..=minutes * 60 {
        if (900..=930).contains(&second) {
            if second == 900 {
                run.record(&Update::Status(LinkStatus::Lost {
                    at: start + Duration::from_secs(second),
                    path: "/dev/ttyUSB0".to_owned(),
                    error: "I/O error".to_owned(),
                }))
                .unwrap();
            }
            continue;
        }
        let t = second as f64 / 60.0;
        let aw = format!("{:.4}", 0.748 - 0.103 * (-t / 5.0).exp());
        let temperature = format!("{:.2}", 23.1 + 0.5 * (-t / 8.0).exp());
        let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
        reading.aw = Decimal::parse(&aw).unwrap();
        reading.humidity_raw.value = aw;
        reading.temperature_c = Decimal::parse(&temperature).unwrap();
        run.record(&Update::Sample(Sample {
            at: start + Duration::from_secs(second),
            reading,
        }))
        .unwrap();
    }
    let name =
        "Jablečná šťáva – vzorek č. 014, šarže ŘŽ-2026/12, opakované měření po kalibraci solí NaCl";
    let snapshot = run.snapshot(name, now);
    let selection = match plan(snapshot).expect("samples") {
        ReportPlan::Direct(selection) => selection,
        ReportPlan::Choose {
            snapshot, current, ..
        } => water_activity::report::choose(snapshot, current),
    };
    let bytes = pdf::render(&selection, Local::now().fixed_offset());
    std::fs::write(&output, bytes).unwrap();
    println!("wrote {output}");
}
