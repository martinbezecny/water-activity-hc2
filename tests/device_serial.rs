//! Port discovery and request/response exchanges over a Linux pseudo-terminal.
//!
//! The pseudo-terminal master plays the probe. It answers with the captured
//! replies, so the bytes are real device output; the timing and the faults are
//! simulated.

use water_activity::device::{
    Discovery, ExchangeError, FT232_PID, FTDI_VID, PortInfo, UsbIds, discover, open,
};

fn usb(name: &str, vid: u16, pid: u16, product: Option<&str>) -> PortInfo {
    PortInfo {
        name: name.to_owned(),
        usb: Some(UsbIds {
            vid,
            pid,
            serial_number: Some("ROASKBYC".to_owned()),
            manufacturer: None,
            product: product.map(str::to_owned),
        }),
    }
}

fn plain(name: &str) -> PortInfo {
    PortInfo {
        name: name.to_owned(),
        usb: None,
    }
}

#[test]
fn discovery_prefers_the_rotronic_ft232() {
    let rotronic = usb(
        "/dev/ttyUSB1",
        FTDI_VID,
        FT232_PID,
        Some("Rotronic USB Interface"),
    );
    let ports = [
        plain("/dev/ttyS0"),
        usb("/dev/ttyUSB0", FTDI_VID, FT232_PID, Some("FT232R USB UART")),
        rotronic.clone(),
        usb("/dev/ttyACM0", 0x2341, 0x0043, Some("Rotronic clone")),
    ];
    assert_eq!(discover(&ports), Discovery::Found(rotronic));
}

#[test]
fn discovery_accepts_one_generic_ft232() {
    let generic = usb("COM3", FTDI_VID, FT232_PID, Some("USB Serial Port (COM3)"));
    let ports = [plain("COM1"), generic.clone()];
    assert_eq!(discover(&ports), Discovery::Found(generic));
}

#[test]
fn discovery_reports_no_port_and_ambiguous_ports() {
    assert_eq!(discover(&[]), Discovery::NotFound);
    assert_eq!(
        discover(&[
            plain("/dev/ttyS0"),
            usb("/dev/ttyACM0", 0x2341, 0x0043, None)
        ]),
        Discovery::NotFound
    );

    let a = usb(
        "/dev/ttyUSB0",
        FTDI_VID,
        FT232_PID,
        Some("Rotronic USB Interface"),
    );
    let b = usb(
        "/dev/ttyUSB1",
        FTDI_VID,
        FT232_PID,
        Some("Rotronic USB Interface"),
    );
    assert_eq!(
        discover(&[a.clone(), b.clone()]),
        Discovery::Ambiguous(vec![a, b])
    );

    let c = usb("COM3", FTDI_VID, FT232_PID, None);
    let d = usb("COM4", FTDI_VID, FT232_PID, None);
    assert_eq!(
        discover(&[c.clone(), d.clone()]),
        Discovery::Ambiguous(vec![c, d])
    );
}

#[test]
fn missing_port_is_an_open_error() {
    let path = "/nonexistent/rotronic-port";
    let error = match open(path) {
        Ok(_) => panic!("opened a missing path"),
        Err(e) => e,
    };
    assert_eq!(error.path, path);
    assert!(
        error
            .to_string()
            .starts_with("cannot open /nonexistent/rotronic-port")
    );
}

#[test]
fn exchange_errors_name_their_cause() {
    assert_eq!(
        ExchangeError::NoReply.to_string(),
        "port open, no reply from the probe"
    );
}

#[cfg(unix)]
mod pty {
    use std::io::{Read, Write};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use serialport::{SerialPort, TTYPort};
    use water_activity::device::{Connection, ExchangeError};
    use water_activity::protocol::{Decimal, DecodeError, REQUEST_ADDRESSED, REQUEST_BROADCAST};

    const REPLY_1: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");
    const REPLY_2: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-2.bin");
    const TIMEOUT: Duration = Duration::from_millis(300);

    fn pair() -> (TTYPort, Connection) {
        let (mut probe, host) = TTYPort::pair().expect("pseudo-terminal pair");
        probe.set_timeout(Duration::from_secs(2)).unwrap();
        let connection = Connection::from_port(Box::new(host)).with_reply_timeout(TIMEOUT);
        (probe, connection)
    }

    /// Reads one request up to and including CR.
    fn read_request(probe: &mut TTYPort) -> Vec<u8> {
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while request.last() != Some(&b'\r') {
            match probe.read(&mut byte) {
                Ok(1) => request.push(byte[0]),
                Ok(_) => panic!("end of file before the request ended"),
                Err(e) => panic!("no request: {e}"),
            }
        }
        request
    }

    fn send_in_chunks(probe: &mut TTYPort, bytes: &[u8], sizes: &[usize]) {
        let mut rest = bytes;
        for &size in sizes.iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (chunk, tail) = rest.split_at(size.min(rest.len()));
            probe.write_all(chunk).unwrap();
            probe.flush().unwrap();
            thread::sleep(Duration::from_millis(5));
            rest = tail;
        }
    }

    /// Runs the probe side. Return the port to keep it open until `join`.
    fn spawn<T: Send + 'static, F: FnOnce(TTYPort) -> T + Send + 'static>(
        probe: TTYPort,
        f: F,
    ) -> JoinHandle<T> {
        thread::spawn(move || f(probe))
    }

    #[test]
    fn fragmented_reply_gives_one_reading() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            // Chunk sizes split the header and the numbers, as in the capture.
            send_in_chunks(&mut probe, REPLY_1, &[3, 7, 1, 20]);
            probe
        });
        let reading = host.read_sample().expect("reading");
        assert_eq!(reading.aw, Decimal::parse("0.2437").unwrap());
        assert_eq!(reading.aw.scale(), 4);
        assert_eq!(reading.temperature_c, Decimal::parse("26.08").unwrap());
        assert_eq!(reading.probe_serial.as_deref(), Some("0061823244"));
        device.join().unwrap();
    }

    #[test]
    fn echo_before_reply_is_skipped() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            let request = read_request(&mut probe);
            probe.write_all(&request).unwrap();
            send_in_chunks(&mut probe, REPLY_1, &[50]);
            probe
        });
        let reading = host.exchange(REQUEST_ADDRESSED).expect("reading");
        assert_eq!(reading.aw, Decimal::parse("0.2437").unwrap());
        device.join().unwrap();
    }

    #[test]
    fn the_connection_keeps_the_request_that_the_probe_answers() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            // A probe that answers only the broadcast request.
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            for _ in 0..3 {
                assert_eq!(read_request(&mut probe), REQUEST_BROADCAST);
                send_in_chunks(&mut probe, REPLY_2, &[105]);
            }
            // Then only the addressed request: the connection switches back.
            assert_eq!(read_request(&mut probe), REQUEST_BROADCAST);
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            send_in_chunks(&mut probe, REPLY_1, &[105]);
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            send_in_chunks(&mut probe, REPLY_1, &[105]);
            probe
        });
        let started = Instant::now();
        host.read_sample().expect("first reading");
        let first = started.elapsed();
        host.read_sample().expect("second reading");
        host.read_sample().expect("third reading");
        // Only the first poll waits for the addressed timeout.
        assert!(
            started.elapsed() < first + TIMEOUT,
            "{:?}",
            started.elapsed()
        );
        host.read_sample().expect("addressed again");
        host.read_sample().expect("addressed first");
        device.join().unwrap();
    }

    #[test]
    fn broadcast_follows_an_unanswered_addressed_request() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            assert_eq!(read_request(&mut probe), REQUEST_BROADCAST);
            send_in_chunks(&mut probe, REPLY_2, &[105]);
            probe
        });
        let reading = host.read_sample().expect("reading");
        assert_eq!(reading.aw, Decimal::parse("0.2435").unwrap());
        device.join().unwrap();
    }

    #[test]
    fn silent_port_times_out_within_the_bound() {
        let (probe, mut host) = pair();
        let start = Instant::now();
        match host.exchange(REQUEST_ADDRESSED) {
            Err(ExchangeError::NoReply) => {}
            other => panic!("expected NoReply, got {other:?}"),
        }
        let elapsed = start.elapsed();
        assert!(elapsed >= TIMEOUT, "{elapsed:?}");
        assert!(
            elapsed < TIMEOUT + Duration::from_millis(200),
            "{elapsed:?}"
        );

        let start = Instant::now();
        assert!(matches!(host.read_sample(), Err(ExchangeError::NoReply)));
        assert!(start.elapsed() < 2 * TIMEOUT + Duration::from_millis(300));
        drop(probe);
    }

    #[test]
    fn partial_reply_without_delimiter_is_no_reply() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            read_request(&mut probe);
            probe.write_all(&REPLY_1[..60]).unwrap();
            probe
        });
        assert!(matches!(
            host.exchange(REQUEST_ADDRESSED),
            Err(ExchangeError::NoReply)
        ));
        let _probe = device.join().unwrap();
    }

    #[test]
    fn noise_before_reply_does_not_end_the_wait() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            read_request(&mut probe);
            probe.write_all(b"\x00\xff junk\r").unwrap();
            thread::sleep(Duration::from_millis(20));
            probe.write_all(REPLY_1).unwrap();
            probe
        });
        assert!(host.exchange(REQUEST_ADDRESSED).is_ok());
        device.join().unwrap();
    }

    #[test]
    fn bad_checksum_is_an_invalid_reply() {
        let mut corrupt = REPLY_1.to_vec();
        corrupt[10] = b'9';
        let (probe, mut host) = pair();
        let device = spawn(probe, move |mut probe| {
            read_request(&mut probe);
            probe.write_all(&corrupt).unwrap();
            probe
        });
        match host.exchange(REQUEST_ADDRESSED) {
            Err(ExchangeError::InvalidReply {
                error: DecodeError::Checksum { .. },
                bytes,
            }) => assert_eq!(bytes.len(), REPLY_1.len() - 1),
            other => panic!("expected a checksum error, got {other:?}"),
        }
        device.join().unwrap();
    }

    #[test]
    fn an_invalid_reply_is_requested_again_once() {
        let mut corrupt = REPLY_1.to_vec();
        corrupt[10] = b'9';
        let (probe, mut host) = pair();
        let device = spawn(probe, move |mut probe| {
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            probe.write_all(&corrupt).unwrap();
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            probe.write_all(REPLY_2).unwrap();
            // Two invalid replies in a row: the second one is the result.
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            probe.write_all(&corrupt).unwrap();
            assert_eq!(read_request(&mut probe), REQUEST_ADDRESSED);
            probe.write_all(&corrupt).unwrap();
            probe
        });
        let reading = host.read_sample().expect("reading after the retry");
        assert_eq!(reading.aw, Decimal::parse("0.2435").unwrap());
        assert!(matches!(
            host.read_sample(),
            Err(ExchangeError::InvalidReply {
                error: DecodeError::Checksum { .. },
                ..
            })
        ));
        device.join().unwrap();
    }

    #[test]
    fn a_valid_reply_after_a_truncated_frame_in_one_line_is_used() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            read_request(&mut probe);
            // A frame cut off by the start of a complete reply, in one write.
            let line = [&REPLY_1[..40], REPLY_2].concat();
            probe.write_all(&line).unwrap();
            probe
        });
        let reading = host.exchange(REQUEST_ADDRESSED).expect("reading");
        assert_eq!(reading.aw, Decimal::parse("0.2435").unwrap());
        device.join().unwrap();
    }

    #[test]
    fn stale_input_is_discarded_before_the_request() {
        let (mut probe, mut host) = pair();
        probe.write_all(REPLY_1).unwrap();
        // The pseudo-terminal moves bytes to the reader asynchronously.
        thread::sleep(Duration::from_millis(50));
        let device = spawn(probe, |mut probe| {
            read_request(&mut probe);
            probe.write_all(REPLY_2).unwrap();
            probe
        });
        let reading = host.exchange(REQUEST_ADDRESSED).expect("reading");
        assert_eq!(reading.aw, Decimal::parse("0.2435").unwrap());
        device.join().unwrap();
    }

    #[test]
    fn unplug_before_reply_is_a_disconnect() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            read_request(&mut probe);
            drop(probe);
        });
        let start = Instant::now();
        match host.exchange(REQUEST_ADDRESSED) {
            Err(ExchangeError::Disconnected(_)) => {}
            other => panic!("expected Disconnected, got {other:?}"),
        }
        assert!(start.elapsed() < TIMEOUT);
        device.join().unwrap();
        // Every later exchange also reports the disconnect; none produces a sample.
        assert!(matches!(
            host.read_sample(),
            Err(ExchangeError::Disconnected(_))
        ));
    }

    #[test]
    fn unplug_during_reply_gives_no_reading() {
        let (probe, mut host) = pair();
        let device = spawn(probe, |mut probe| {
            read_request(&mut probe);
            probe.write_all(&REPLY_1[..50]).unwrap();
            thread::sleep(Duration::from_millis(20));
            drop(probe);
        });
        match host.exchange(REQUEST_ADDRESSED) {
            Err(ExchangeError::Disconnected(_)) => {}
            other => panic!("expected Disconnected, got {other:?}"),
        }
        device.join().unwrap();
    }
}

mod d2xx_fallback {
    use water_activity::device::{
        D2XX_PREFIX, D2xxDevice, Discovery, FT232_PID, FTDI_VID, PortInfo, UsbIds, discover,
        merge_d2xx,
    };

    fn probe() -> D2xxDevice {
        D2xxDevice {
            serial: "ROASKBYC".to_owned(),
            description: "Rotronic USB Interface".to_owned(),
            vid: FTDI_VID,
            pid: FT232_PID,
        }
    }

    /// A Windows COM port of the same adapter: the driver appends a channel letter.
    fn com_port(name: &str, serial: &str) -> PortInfo {
        PortInfo {
            name: name.to_owned(),
            usb: Some(UsbIds {
                vid: FTDI_VID,
                pid: FT232_PID,
                serial_number: Some(serial.to_owned()),
                manufacturer: Some("FTDI".to_owned()),
                product: Some(format!("USB Serial Port ({name})")),
            }),
        }
    }

    #[test]
    fn a_device_without_a_com_port_becomes_a_d2xx_entry_and_is_discovered() {
        let ports = merge_d2xx(
            vec![PortInfo {
                name: "COM1".to_owned(),
                usb: None,
            }],
            &[probe()],
        );
        assert_eq!(ports.len(), 2);
        assert_eq!(ports[1].name, format!("{D2XX_PREFIX}ROASKBYC"));
        let usb = ports[1].usb.as_ref().unwrap();
        assert_eq!((usb.vid, usb.pid), (FTDI_VID, FT232_PID));
        assert_eq!(usb.product.as_deref(), Some("Rotronic USB Interface"));
        // The D2XX description names Rotronic, so automatic discovery takes it.
        assert_eq!(discover(&ports), Discovery::Found(ports[1].clone()));
    }

    #[test]
    fn a_com_port_of_the_same_adapter_wins() {
        let com = com_port("COM4", "ROASKBYCA");
        let ports = merge_d2xx(vec![com.clone()], &[probe()]);
        assert_eq!(ports, std::slice::from_ref(&com));
        assert_eq!(discover(&ports), Discovery::Found(com));
        // A COM port of another adapter does not hide the probe.
        let other = com_port("COM5", "A1B2C3D4A");
        let ports = merge_d2xx(vec![other], &[probe()]);
        assert_eq!(ports.len(), 2);
        // A device without a serial cannot be opened by serial and is left out.
        let mut blank = probe();
        blank.serial.clear();
        assert!(merge_d2xx(Vec::new(), &[blank]).is_empty());
    }

    #[test]
    fn the_device_order_does_not_hide_a_device() {
        let device = |serial: &str| D2xxDevice {
            serial: serial.to_owned(),
            ..probe()
        };
        for devices in [
            [device("R1001"), device("R100")],
            [device("R100"), device("R1001")],
        ] {
            let ports = merge_d2xx(Vec::new(), &devices);
            let names: Vec<&str> = ports.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names.len(), 2, "{names:?}");
            assert!(matches!(discover(&ports), Discovery::Ambiguous(_)));
        }
        // A COM port with a longer serial that only starts with the device serial
        // is another adapter.
        let ports = merge_d2xx(vec![com_port("COM3", "R1001A")], &[device("R100")]);
        assert_eq!(ports.len(), 2);
        // The exact serial without a channel letter is the same adapter.
        let ports = merge_d2xx(vec![com_port("COM3", "R100")], &[device("R100")]);
        assert_eq!(ports.len(), 1);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_d2xx_path_is_refused_outside_windows() {
        let error = match water_activity::device::open("D2XX ROASKBYC") {
            Ok(_) => panic!("opened"),
            Err(e) => e,
        };
        assert_eq!(error.path, "D2XX ROASKBYC");
        assert!(error.to_string().contains("only on Windows"), "{error}");
    }
}

/// A port that records its timeout at each write. `receive` leaves a short one.
struct TimeoutPort {
    timeout: std::time::Duration,
    writes: std::sync::Arc<std::sync::Mutex<Vec<std::time::Duration>>>,
}

impl std::io::Read for TimeoutPort {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        std::thread::sleep(self.timeout.min(std::time::Duration::from_millis(5)));
        Err(std::io::ErrorKind::TimedOut.into())
    }
}

impl std::io::Write for TimeoutPort {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writes.lock().unwrap().push(self.timeout);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl serialport::SerialPort for TimeoutPort {
    fn name(&self) -> Option<String> {
        None
    }
    fn baud_rate(&self) -> serialport::Result<u32> {
        Ok(19_200)
    }
    fn data_bits(&self) -> serialport::Result<serialport::DataBits> {
        Ok(serialport::DataBits::Eight)
    }
    fn flow_control(&self) -> serialport::Result<serialport::FlowControl> {
        Ok(serialport::FlowControl::None)
    }
    fn parity(&self) -> serialport::Result<serialport::Parity> {
        Ok(serialport::Parity::None)
    }
    fn stop_bits(&self) -> serialport::Result<serialport::StopBits> {
        Ok(serialport::StopBits::One)
    }
    fn timeout(&self) -> std::time::Duration {
        self.timeout
    }
    fn set_baud_rate(&mut self, _: u32) -> serialport::Result<()> {
        Ok(())
    }
    fn set_data_bits(&mut self, _: serialport::DataBits) -> serialport::Result<()> {
        Ok(())
    }
    fn set_flow_control(&mut self, _: serialport::FlowControl) -> serialport::Result<()> {
        Ok(())
    }
    fn set_parity(&mut self, _: serialport::Parity) -> serialport::Result<()> {
        Ok(())
    }
    fn set_stop_bits(&mut self, _: serialport::StopBits) -> serialport::Result<()> {
        Ok(())
    }
    fn set_timeout(&mut self, timeout: std::time::Duration) -> serialport::Result<()> {
        self.timeout = timeout;
        Ok(())
    }
    fn write_request_to_send(&mut self, _: bool) -> serialport::Result<()> {
        Ok(())
    }
    fn write_data_terminal_ready(&mut self, _: bool) -> serialport::Result<()> {
        Ok(())
    }
    fn read_clear_to_send(&mut self) -> serialport::Result<bool> {
        Ok(false)
    }
    fn read_data_set_ready(&mut self) -> serialport::Result<bool> {
        Ok(false)
    }
    fn read_ring_indicator(&mut self) -> serialport::Result<bool> {
        Ok(false)
    }
    fn read_carrier_detect(&mut self) -> serialport::Result<bool> {
        Ok(false)
    }
    fn bytes_to_read(&self) -> serialport::Result<u32> {
        Ok(0)
    }
    fn bytes_to_write(&self) -> serialport::Result<u32> {
        Ok(0)
    }
    fn clear(&self, _: serialport::ClearBuffer) -> serialport::Result<()> {
        Ok(())
    }
    fn try_clone(&self) -> serialport::Result<Box<dyn serialport::SerialPort>> {
        Err(serialport::Error::new(serialport::ErrorKind::Unknown, "no"))
    }
    fn set_break(&self) -> serialport::Result<()> {
        Ok(())
    }
    fn clear_break(&self) -> serialport::Result<()> {
        Ok(())
    }
}

#[test]
fn each_request_is_written_with_the_full_timeout() {
    use water_activity::device::{Connection, REPLY_TIMEOUT};

    let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let port = TimeoutPort {
        timeout: std::time::Duration::from_millis(1),
        writes: std::sync::Arc::clone(&writes),
    };
    let mut connection = Connection::from_port(Box::new(port))
        .with_reply_timeout(std::time::Duration::from_millis(20));
    assert!(matches!(
        connection.read_sample(),
        Err(ExchangeError::NoReply)
    ));
    // The addressed and the broadcast request.
    assert_eq!(*writes.lock().unwrap(), [REPLY_TIMEOUT; 2]);
}
