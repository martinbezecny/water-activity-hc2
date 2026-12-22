//! Development check: the main window with a synthetic 50-minute run, for screenshots.
//!
//! `cargo run --example preview -- [idle|recording|naming|report|review|disconnected] [ZOOM] [X,Y]`
//!
//! The window opens full screen. ZOOM (for example 1.25) simulates display scaling.
//! X,Y holds a simulated pointer at that position in points, to show the hover flags.
//! All values are synthetic; the reply bytes come from the captured fixture.

use std::time::{Duration, Instant};

use chrono::Local;
use water_activity::app::{APP_TITLE, WaterActivityApp};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::eframe::{self, egui};
use water_activity::measurement::Run;
use water_activity::protocol::{Decimal, decode_frame};

const REPLY: &[u8] = include_bytes!("../tests/fixtures/hc2-aw-usb/reply-addressed-1.bin");

fn sample(at: Instant, minutes: f64) -> Update {
    let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
    let aw = 0.748 - 0.103 * (-minutes / 5.0).exp();
    let temperature = 23.1 + 0.5 * (-minutes / 8.0).exp();
    reading.aw = Decimal::parse(&format!("{aw:.4}")).unwrap();
    reading.humidity_raw.value = format!("{aw:.4}");
    reading.temperature_c = Decimal::parse(&format!("{temperature:.2}")).unwrap();
    Update::Sample(Sample { at, reading })
}

/// The app and the start of its synthetic curve.
fn build(phase: &str) -> (WaterActivityApp, Option<Instant>) {
    let mut app = WaterActivityApp::new();
    app.set_dialogs(Box::new(water_activity::dialogs::NativeDialogs));
    if phase == "disconnected" {
        app.apply(Update::Status(LinkStatus::NoPort));
        return (app, None);
    }
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    let now = start + Duration::from_secs(50 * 60);
    app.advance_clock(now - start);
    if phase != "idle" {
        let wall = Local::now().fixed_offset() - chrono::Duration::minutes(50);
        app.start_run(Run::start(start, wall, Duration::from_secs(1)))
            .unwrap();
    }
    for second in 0..=50 * 60 {
        let at = start + Duration::from_secs(second);
        app.apply(sample(at, second as f64 / 60.0));
    }
    if matches!(phase, "naming" | "report" | "review") {
        app.complete_measurement().unwrap();
        app.session_mut().set_name("Sample 014").unwrap();
    }
    if phase == "report" {
        app.request_report(now).unwrap();
    }
    if phase == "review" {
        let session = app.session_mut();
        let saved = session.begin_save(now).unwrap();
        session.save_succeeded(saved).unwrap();
        return (app, None);
    }
    (app, Some(start))
}

struct Preview {
    app: WaterActivityApp,
    /// Start of the synthetic curve. `None` without a probe or in review.
    live_since: Option<Instant>,
    /// Whole seconds since `live_since` at the last sample.
    last_second: u64,
    pointer: Option<egui::Pos2>,
}

impl eframe::App for Preview {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The app shows a dash for an old reading, so the synthetic probe continues.
        if let Some(start) = self.live_since {
            let elapsed = self.app.now().saturating_duration_since(start);
            if elapsed.as_secs() > self.last_second {
                self.last_second = elapsed.as_secs();
                let minutes = elapsed.as_secs_f64() / 60.0;
                self.app.apply(sample(start + elapsed, minutes));
            }
        }
        self.app.show(ui);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(pos) = self.pointer {
            raw_input.events.push(egui::Event::PointerMoved(pos));
        }
    }
}

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let phase = args.next().unwrap_or_else(|| "naming".to_owned());
    let zoom: f32 = args.next().map_or(1.0, |z| z.parse().expect("ZOOM"));
    let pointer = args.next().map(|p| {
        let (x, y) = p.split_once(',').expect("X,Y");
        egui::pos2(x.parse().expect("X"), y.parse().expect("Y"))
    });
    let (app, live_since) = build(&phase);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("{APP_TITLE} preview"))
            .with_fullscreen(true),
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_zoom_factor(zoom);
            Ok(Box::new(Preview {
                app,
                live_since,
                last_second: 50 * 60,
                pointer,
            }))
        }),
    )
}
