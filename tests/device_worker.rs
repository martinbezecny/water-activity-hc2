//! Probe worker lifecycle over Linux pseudo-terminals.
//!
//! Each pseudo-terminal master plays the probe with a captured reply. Port lists,
//! open failures and unplugs are simulated.
#![cfg(unix)]

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serialport::{ErrorKind, SerialPort, TTYPort};
use water_activity::device::{
    Connection, FT232_PID, FTDI_VID, LinkStatus, OpenError, PORT_CHANGED, PortAccess, PortChoice,
    PortInfo, Update, UsbIds, Worker, WorkerConfig,
};
use water_activity::protocol::Decimal;

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");
const POLL: Duration = Duration::from_millis(60);
const CONFIG: WorkerConfig = WorkerConfig {
    poll_interval: POLL,
    retry_interval: Duration::from_millis(40),
    reply_timeout: Duration::from_millis(150),
};
const WAIT: Duration = Duration::from_secs(3);

fn rotronic(name: &str) -> PortInfo {
    PortInfo {
        name: name.to_owned(),
        usb: Some(UsbIds {
            vid: FTDI_VID,
            pid: FT232_PID,
            serial_number: Some("ROASKBYC".to_owned()),
            manufacturer: Some("Rotronic".to_owned()),
            product: Some("Rotronic USB Interface".to_owned()),
        }),
    }
}

/// A simulated probe that answers `replies` requests, then unplugs.
/// With `replies` = `None` it answers until the host closes the port.
fn probe(replies: Option<usize>) -> (Connection, JoinHandle<usize>) {
    let (mut master, host) = TTYPort::pair().expect("pseudo-terminal pair");
    master.set_timeout(Duration::from_secs(5)).unwrap();
    let thread = thread::spawn(move || {
        let mut answered = 0;
        let mut byte = [0u8; 1];
        while replies.is_none_or(|n| answered < n) {
            match master.read(&mut byte) {
                Ok(1) if byte[0] == b'\r' => {
                    if master.write_all(REPLY).is_err() {
                        break;
                    }
                    answered += 1;
                }
                Ok(1) => {}
                _ => break,
            }
        }
        // Let the host read the last reply before the unplug. A hangup with unread
        // data is reported as a disconnect.
        thread::sleep(Duration::from_millis(50));
        answered
    });
    (Connection::from_port(Box::new(host)), thread)
}

/// A probe that reads requests and never answers, until the host closes the port.
fn silent_probe() -> (Connection, JoinHandle<usize>) {
    let (mut master, host) = TTYPort::pair().expect("pseudo-terminal pair");
    master.set_timeout(Duration::from_secs(5)).unwrap();
    let thread = thread::spawn(move || {
        let mut requests = 0;
        let mut byte = [0u8; 1];
        while let Ok(1) = master.read(&mut byte) {
            if byte[0] == b'\r' {
                requests += 1;
            }
        }
        requests
    });
    (Connection::from_port(Box::new(host)), thread)
}

type OpenResult = Result<Connection, OpenError>;

/// Port access with a fixed port list and a queue of open results.
fn fake_access(
    ports: Vec<PortInfo>,
    opens: Vec<OpenResult>,
) -> (PortAccess, Arc<Mutex<Vec<String>>>) {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&opened);
    let mut queue: VecDeque<OpenResult> = opens.into();
    let access = PortAccess {
        list: Box::new(move || Ok(ports.clone())),
        open: Box::new(move |path| {
            log.lock().unwrap().push(path.to_owned());
            queue.pop_front().unwrap_or_else(|| Err(busy(path)))
        }),
    };
    (access, opened)
}

fn busy(path: &str) -> OpenError {
    OpenError {
        path: path.to_owned(),
        source: serialport::Error::new(ErrorKind::NoDevice, "Device or resource busy"),
    }
}

fn spawn(choice: PortChoice, access: PortAccess) -> Worker {
    Worker::spawn(choice, access, CONFIG, Box::new(|| {}))
}

/// Collects updates until `done` returns true for one of them.
fn until(worker: &Worker, done: impl Fn(&Update) -> bool) -> Vec<Update> {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while let Some(update) = worker.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        let finished = done(&update);
        seen.push(update);
        if finished {
            return seen;
        }
    }
    panic!("condition not met within {WAIT:?}; updates: {seen:?}");
}

fn samples(updates: &[Update]) -> Vec<Instant> {
    updates
        .iter()
        .filter_map(|u| match u {
            Update::Sample(s) => Some(s.at),
            _ => None,
        })
        .collect()
}

fn count_samples(n: usize) -> impl Fn(&Update) -> bool {
    let seen = std::cell::Cell::new(0);
    move |u| {
        if matches!(u, Update::Sample(_)) {
            seen.set(seen.get() + 1);
        }
        seen.get() >= n
    }
}

#[test]
fn polls_and_timestamps_samples_then_releases_the_port() {
    let (connection, device) = probe(None);
    let (access, opened) = fake_access(vec![rotronic("/dev/ttyUSB0")], vec![Ok(connection)]);
    let worker = spawn(PortChoice::Automatic, access);

    let updates = until(&worker, count_samples(4));
    assert_eq!(
        updates[0],
        Update::Status(LinkStatus::Open {
            path: "/dev/ttyUSB0".to_owned()
        })
    );
    let times = samples(&updates);
    for pair in times.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(gap >= POLL - Duration::from_millis(5), "{gap:?}");
        assert!(gap < POLL * 3, "{gap:?}");
    }
    match &updates[1] {
        Update::Sample(s) => {
            assert_eq!(s.reading.aw, Decimal::parse("0.2437").unwrap());
            assert_eq!(s.reading.probe_serial.as_deref(), Some("0061823244"));
        }
        other => panic!("expected a sample, got {other:?}"),
    }

    let start = Instant::now();
    drop(worker);
    assert!(start.elapsed() < POLL * 3, "{:?}", start.elapsed());
    // The probe thread ends only when the host side of the port is closed.
    let answered = device.join().unwrap();
    assert!(answered >= 4);
    assert_eq!(*opened.lock().unwrap(), ["/dev/ttyUSB0"]);
}

#[test]
fn unplug_reports_lost_and_reconnects() {
    let (first, first_device) = probe(Some(2));
    let (second, _second_device) = probe(None);
    let (access, opened) = fake_access(
        vec![rotronic("/dev/ttyUSB0")],
        vec![Ok(first), Err(busy("/dev/ttyUSB0")), Ok(second)],
    );
    let worker = spawn(PortChoice::Automatic, access);

    let updates = until(&worker, |u| {
        matches!(u, Update::Status(LinkStatus::Lost { .. }))
    });
    assert_eq!(samples(&updates).len(), 2);
    assert_eq!(first_device.join().unwrap(), 2);
    match updates.last() {
        Some(Update::Status(LinkStatus::Lost { path, .. })) => assert_eq!(path, "/dev/ttyUSB0"),
        other => panic!("{other:?}"),
    }

    let updates = until(&worker, |u| matches!(u, Update::Sample(_)));
    assert_eq!(
        updates[0],
        Update::Status(LinkStatus::CannotOpen {
            path: "/dev/ttyUSB0".to_owned(),
            error: "Device or resource busy".to_owned(),
        })
    );
    assert!(updates.contains(&Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned()
    })));
    assert_eq!(opened.lock().unwrap().len(), 3);
}

#[test]
fn silent_probe_is_a_fault_on_an_open_port() {
    let (connection, device) = silent_probe();
    let (access, _) = fake_access(vec![rotronic("/dev/ttyUSB0")], vec![Ok(connection)]);
    let worker = spawn(PortChoice::Automatic, access);

    let updates = until(&worker, |u| matches!(u, Update::Fault { .. }));
    assert_eq!(updates.len(), 2, "{updates:?}");
    match &updates[1] {
        Update::Fault { error, .. } => assert_eq!(error, "port open, no reply from the probe"),
        other => panic!("{other:?}"),
    }
    drop(worker);
    // Addressed and broadcast request for each attempt.
    let requests = device.join().unwrap();
    assert!(requests >= 2 && requests % 2 == 0, "{requests}");
}

#[test]
fn discovery_problems_are_reported_and_retried() {
    let (access, opened) = fake_access(Vec::new(), Vec::new());
    let worker = spawn(PortChoice::Automatic, access);
    let updates = until(&worker, |_| true);
    assert_eq!(updates, [Update::Status(LinkStatus::NoPort)]);
    // The worker keeps looking for a port.
    assert_eq!(
        worker.recv_timeout(WAIT),
        Some(Update::Status(LinkStatus::NoPort))
    );
    drop(worker);
    assert!(opened.lock().unwrap().is_empty());

    let ports = vec![rotronic("/dev/ttyUSB0"), rotronic("/dev/ttyUSB1")];
    let (access, opened) = fake_access(ports.clone(), Vec::new());
    let worker = spawn(PortChoice::Automatic, access);
    assert_eq!(
        worker.recv_timeout(WAIT),
        Some(Update::Status(LinkStatus::Ambiguous(ports)))
    );
    drop(worker);
    assert!(opened.lock().unwrap().is_empty());

    let failing = PortAccess {
        list: Box::new(|| Err(serialport::Error::new(ErrorKind::Unknown, "no sysfs"))),
        open: Box::new(|path| Err(busy(path))),
    };
    let worker = spawn(PortChoice::Automatic, failing);
    assert_eq!(
        worker.recv_timeout(WAIT),
        Some(Update::Status(LinkStatus::ListFailed(
            "no sysfs".to_owned()
        )))
    );
}

#[test]
fn manual_selection_opens_the_chosen_path() {
    let (connection, _device) = probe(None);
    let (access, opened) = fake_access(Vec::new(), vec![Ok(connection)]);
    let worker = spawn(PortChoice::Automatic, access);
    assert_eq!(
        worker.recv_timeout(WAIT),
        Some(Update::Status(LinkStatus::NoPort))
    );

    worker.select(PortChoice::Path("/dev/ttyUSB7".to_owned()));
    let updates = until(&worker, |u| matches!(u, Update::Sample(_)));
    assert!(updates.contains(&Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB7".to_owned()
    })));
    assert_eq!(*opened.lock().unwrap(), ["/dev/ttyUSB7"]);
}

#[test]
fn selecting_another_port_closes_the_open_one() {
    let (first, first_device) = probe(None);
    let (second, _second_device) = probe(None);
    let (access, opened) = fake_access(Vec::new(), vec![Ok(first), Ok(second)]);
    let worker = spawn(PortChoice::Path("/dev/ttyUSB0".to_owned()), access);
    until(&worker, |u| matches!(u, Update::Sample(_)));

    worker.select(PortChoice::Path("/dev/ttyUSB1".to_owned()));
    // The first probe thread ends when the worker closes its port.
    first_device.join().unwrap();
    let updates = until(&worker, |u| matches!(u, Update::Sample(_)));
    // The closed port is reported, so a live run records the interruption.
    let lost = updates
        .iter()
        .position(|u| {
            matches!(u, Update::Status(LinkStatus::Lost { path, error, .. })
                if path == "/dev/ttyUSB0" && error == PORT_CHANGED)
        })
        .expect("a Lost status for the first port");
    let open = updates
        .iter()
        .position(|u| matches!(u, Update::Status(LinkStatus::Open { .. })))
        .unwrap();
    assert!(lost < open);
    assert!(updates.contains(&Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB1".to_owned()
    })));
    assert_eq!(*opened.lock().unwrap(), ["/dev/ttyUSB0", "/dev/ttyUSB1"]);
}

/// The probe survives the suspend: the next sample follows after one polling interval.
#[test]
fn a_suspend_is_reported_before_the_next_sample() {
    let (connection, _device) = probe(None);
    let (access, _) = fake_access(vec![rotronic("/dev/ttyUSB0")], vec![Ok(connection)]);
    let total = Arc::new(Mutex::new(Duration::from_secs(50)));
    let clock = Arc::clone(&total);
    let worker = Worker::spawn_with_clock(
        PortChoice::Automatic,
        access,
        CONFIG,
        Box::new(|| {}),
        Box::new(move || *clock.lock().unwrap()),
    );
    let updates = until(&worker, count_samples(2));
    let is_suspend = |u: &Update| matches!(u, Update::Suspended { .. });
    assert!(!updates.iter().any(is_suspend), "{updates:?}");

    // Less than a second is not reported, but it counts for the next report.
    *total.lock().unwrap() += Duration::from_millis(500);
    let updates = until(&worker, count_samples(2));
    assert!(!updates.iter().any(is_suspend), "{updates:?}");

    *total.lock().unwrap() += Duration::from_secs(3600);
    let mut updates = until(&worker, is_suspend);
    let Some(Update::Suspended { at, total }) = updates.pop() else {
        unreachable!();
    };
    assert_eq!(total, Duration::from_millis(3_650_500));
    if let Some(&before) = samples(&updates).last() {
        assert!(before <= at);
    }
    let after = samples(&until(&worker, count_samples(3)));
    assert!(at <= after[0]);
}

#[test]
fn a_stopped_worker_is_noticed() {
    let access = PortAccess {
        list: Box::new(|| panic!("simulated failure of a driver")),
        open: Box::new(|path| Err(busy(path))),
    };
    let worker = spawn(PortChoice::Automatic, access);
    let deadline = Instant::now() + WAIT;
    while !worker.has_stopped() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(worker.drain().is_empty());

    let mut app =
        water_activity::app::WaterActivityApp::with_worker(worker, PortChoice::Automatic, vec![]);
    let ctx = water_activity::eframe::egui::Context::default();
    for _ in 0..2 {
        let _ = ctx.run_ui(Default::default(), |ui| app.show(ui));
    }
    let message = app.state().link_message.clone().unwrap();
    assert!(
        message.contains(water_activity::app::WORKER_STOPPED),
        "{message}"
    );
}

/// Reads the real clocks: they must agree on a computer that is awake.
#[cfg(target_os = "linux")]
#[test]
fn the_suspend_clock_stands_still_while_the_computer_is_awake() {
    let before = water_activity::clock::suspended_total();
    thread::sleep(Duration::from_millis(50));
    let after = water_activity::clock::suspended_total();
    assert!(after.abs_diff(before) < Duration::from_millis(20));
}
