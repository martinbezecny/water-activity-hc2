//! Headless smoke tests for the state the desktop entry point starts in.

mod common;

use common::{Harness, has, names};
use water_activity::app::WaterActivityApp;
use water_activity::measurement::Phase;

#[test]
fn starts_disconnected_without_measurement() {
    let app = WaterActivityApp::new();
    assert!(!app.state().is_connected());
    assert!(!app.has_active_measurement());
    assert_eq!(app.session().phase(), Phase::Idle);
    assert!(!app.can_start());
}

#[test]
fn first_frames_render_the_disconnected_state_headlessly() {
    let mut app = WaterActivityApp::new();
    let harness = Harness::new(1.0);
    let texts = harness.settle(&mut app);
    for label in [
        "Water Activity",
        "No probe",
        "Not recording",
        "Start measurement",
        "Open JSON",
        "Port: Automatic",
    ] {
        assert!(has(&texts, label), "{label}: {:?}", names(&texts));
    }
    assert!(!app.state().is_connected());
    assert!(!app.has_active_measurement());
}

#[cfg(unix)]
#[test]
fn worker_updates_render_in_the_next_frame() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    use serialport::{SerialPort, TTYPort};
    use water_activity::device::{Connection, PortAccess, PortChoice, Worker, WorkerConfig};

    const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");
    let (mut probe, host) = TTYPort::pair().unwrap();
    probe.set_timeout(Duration::from_secs(5)).unwrap();
    let device = std::thread::spawn(move || {
        let mut byte = [0u8; 1];
        while let Ok(1) = probe.read(&mut byte) {
            if byte[0] == b'\r' && probe.write_all(REPLY).is_err() {
                break;
            }
        }
    });
    let mut host = Some(Connection::from_port(Box::new(host)));
    let access = PortAccess {
        list: Box::new(|| Ok(Vec::new())),
        open: Box::new(move |_| Ok(host.take().expect("one open"))),
    };
    let choice = PortChoice::Path("/dev/ttyUSB0".to_owned());
    let worker = Worker::spawn(
        choice.clone(),
        access,
        WorkerConfig::default(),
        Box::new(|| {}),
    );
    let mut app = WaterActivityApp::with_worker(worker, choice, Vec::new());
    let harness = Harness::new(1.0);

    let deadline = Instant::now() + Duration::from_secs(3);
    let texts = loop {
        let texts = harness.frame(&mut app, Vec::new());
        if has(&texts, "0.244") || Instant::now() > deadline {
            break texts;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // 0.2437 Aw and 26.08 °C, rounded for the screen.
    for label in ["HC2-AW-USB", "0.244", "26.1 °C", "Not recording"] {
        assert!(has(&texts, label), "{label}: {:?}", names(&texts));
    }
    assert!(app.can_start());
    drop(app);
    device.join().unwrap();
}
