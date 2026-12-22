//! Serial port discovery and bounded request/response exchanges with one probe.

use std::fmt;
use std::io::{self, Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serialport::{ClearBuffer, DataBits, FlowControl, Parity, SerialPort, StopBits};

use crate::protocol::{DecodeError, Decoder, Event, REQUEST_ADDRESSED, REQUEST_BROADCAST, Reading};

pub const BAUD_RATE: u32 = 19_200;
/// Longest wait for a reply to one request.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

pub const FTDI_VID: u16 = 0x0403;
pub const FT232_PID: u16 = 0x6001;

/// USB descriptor of a port. `serial_number` is the adapter ID, never the probe serial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbIds {
    pub vid: u16,
    pub pid: u16,
    pub serial_number: Option<String>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortInfo {
    pub name: String,
    pub usb: Option<UsbIds>,
}

impl PortInfo {
    fn is_ft232(&self) -> bool {
        self.usb
            .as_ref()
            .is_some_and(|u| u.vid == FTDI_VID && u.pid == FT232_PID)
    }

    fn names_rotronic(&self) -> bool {
        let mentions = |s: &Option<String>| {
            s.as_deref()
                .is_some_and(|s| s.to_ascii_lowercase().contains("rotronic"))
        };
        self.usb
            .as_ref()
            .is_some_and(|u| mentions(&u.product) || mentions(&u.manufacturer))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovery {
    Found(PortInfo),
    NotFound,
    /// More than one port qualifies; the operator selects one manually.
    Ambiguous(Vec<PortInfo>),
}

/// Port name prefix of an FTDI device opened through D2XX (Windows only).
pub const D2XX_PREFIX: &str = "D2XX ";

/// An FTDI device seen by the D2XX driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct D2xxDevice {
    pub serial: String,
    pub description: String,
    pub vid: u16,
    pub pid: u16,
}

/// Adds a `D2XX <serial>` entry for each D2XX device that has no serial port.
///
/// On Windows the COM port of an FTDI device reports the adapter serial with a
/// channel letter appended (`ROASKBYC` becomes `ROASKBYCA`). A port is the same
/// device if its USB serial is the device serial, or the device serial and one
/// letter. Only the serial ports passed in are compared, so the order of the
/// devices does not change the result.
pub fn merge_d2xx(ports: Vec<PortInfo>, devices: &[D2xxDevice]) -> Vec<PortInfo> {
    let same_device = |port_serial: &str, serial: &str| {
        port_serial.strip_prefix(serial).is_some_and(|rest| {
            rest.is_empty() || (rest.len() == 1 && rest.as_bytes()[0].is_ascii_alphabetic())
        })
    };
    let mut merged = ports.clone();
    for device in devices {
        if device.serial.is_empty() {
            continue;
        }
        let has_port = ports.iter().any(|p| {
            p.usb.as_ref().is_some_and(|u| {
                u.serial_number
                    .as_deref()
                    .is_some_and(|s| same_device(s, &device.serial))
            })
        });
        if !has_port {
            merged.push(PortInfo {
                name: format!("{D2XX_PREFIX}{}", device.serial),
                usb: Some(UsbIds {
                    vid: device.vid,
                    pid: device.pid,
                    serial_number: Some(device.serial.clone()),
                    manufacturer: Some("FTDI".to_owned()),
                    product: Some(device.description.clone()),
                }),
            });
        }
    }
    merged
}

/// Serial ports, and on Windows the FTDI devices that have no COM port (D2XX).
pub fn list_ports() -> Result<Vec<PortInfo>, serialport::Error> {
    let ports = serial_ports()?;
    #[cfg(windows)]
    let ports = merge_d2xx(ports, &crate::d2xx::devices());
    Ok(ports)
}

fn serial_ports() -> Result<Vec<PortInfo>, serialport::Error> {
    Ok(serialport::available_ports()?
        .into_iter()
        .map(|p| PortInfo {
            usb: match p.port_type {
                serialport::SerialPortType::UsbPort(u) => Some(UsbIds {
                    vid: u.vid,
                    pid: u.pid,
                    serial_number: u.serial_number,
                    manufacturer: u.manufacturer,
                    product: u.product,
                }),
                _ => None,
            },
            name: p.port_name,
        })
        .collect())
}

/// Selects the probe port: an FT232 that names Rotronic, else the only FT232.
///
/// The second rule covers drivers that report a generic product string.
pub fn discover(ports: &[PortInfo]) -> Discovery {
    let ft232: Vec<&PortInfo> = ports.iter().filter(|p| p.is_ft232()).collect();
    let named: Vec<&PortInfo> = ft232
        .iter()
        .copied()
        .filter(|p| p.names_rotronic())
        .collect();
    let candidates = if named.is_empty() { ft232 } else { named };
    match candidates.as_slice() {
        [] => Discovery::NotFound,
        [one] => Discovery::Found((*one).clone()),
        many => Discovery::Ambiguous(many.iter().map(|p| (*p).clone()).collect()),
    }
}

/// The port could not be opened or configured.
#[derive(Debug)]
pub struct OpenError {
    pub path: String,
    pub source: serialport::Error,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot open {}: {}", self.path, self.source)
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// An exchange on an open port that produced no valid reading.
#[derive(Debug)]
pub enum ExchangeError {
    /// The port is open, but no reply frame arrived before the timeout.
    NoReply,
    /// A complete reply frame arrived and failed validation.
    InvalidReply { error: DecodeError, bytes: Vec<u8> },
    /// The port failed or reached end of file. Close it and open it again.
    Disconnected(io::Error),
}

impl fmt::Display for ExchangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoReply => write!(f, "port open, no reply from the probe"),
            Self::InvalidReply { error, .. } => write!(f, "invalid reply: {error}"),
            Self::Disconnected(e) => write!(f, "port disconnected: {e}"),
        }
    }
}

impl std::error::Error for ExchangeError {}

/// A byte link to the probe: a serial port, or on Windows an FTDI D2XX device.
pub trait Link: Send {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Reads the bytes that arrive within `timeout`. An error of kind `TimedOut`
    /// means none arrived; `Ok(0)` means end of file.
    fn receive(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize>;
    fn discard_input(&mut self) -> io::Result<()>;
    fn name(&self) -> Option<String>;
}

struct SerialLink(Box<dyn SerialPort>);

impl Link for SerialLink {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        // `receive` leaves the time that remained of the last wait, which can be 0. On
        // Windows the timeout of the port also applies to writes, where 0 means none.
        self.0.set_timeout(REPLY_TIMEOUT)?;
        self.0.write_all(bytes)?;
        self.0.flush()
    }

    fn receive(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        self.0.set_timeout(timeout)?;
        self.0.read(buf)
    }

    fn discard_input(&mut self) -> io::Result<()> {
        Ok(self.0.clear(ClearBuffer::Input)?)
    }

    fn name(&self) -> Option<String> {
        self.0.name()
    }
}

/// Owns one open port and keeps one request in flight.
pub struct Connection {
    link: Box<dyn Link>,
    decoder: Decoder,
    reply_timeout: Duration,
    /// The broadcast request answered when the addressed one did not. Try it first.
    broadcast_first: bool,
}

/// Opens `path` at 19200 8N1 without flow control. On Unix the port is exclusive.
/// A path `D2XX <serial>` opens that FTDI device through D2XX (Windows only).
pub fn open(path: &str) -> Result<Connection, OpenError> {
    if let Some(serial) = path.strip_prefix(D2XX_PREFIX) {
        return open_d2xx(serial, path);
    }
    serialport::new(path, BAUD_RATE)
        .data_bits(DataBits::Eight)
        .parity(Parity::None)
        .stop_bits(StopBits::One)
        .flow_control(FlowControl::None)
        .timeout(REPLY_TIMEOUT)
        .open()
        .map(Connection::from_port)
        .map_err(|source| OpenError {
            path: path.to_owned(),
            source,
        })
}

#[cfg(windows)]
fn open_d2xx(serial: &str, path: &str) -> Result<Connection, OpenError> {
    crate::d2xx::open(serial, path)
        .map(|link| Connection::from_link(Box::new(link)))
        .map_err(|e| OpenError {
            path: path.to_owned(),
            source: serialport::Error::new(serialport::ErrorKind::NoDevice, e.to_string()),
        })
}

#[cfg(not(windows))]
fn open_d2xx(_serial: &str, path: &str) -> Result<Connection, OpenError> {
    Err(OpenError {
        path: path.to_owned(),
        source: serialport::Error::new(
            serialport::ErrorKind::NoDevice,
            "D2XX access is available only on Windows",
        ),
    })
}

impl Connection {
    pub fn from_port(port: Box<dyn SerialPort>) -> Self {
        Self::from_link(Box::new(SerialLink(port)))
    }

    pub fn from_link(link: Box<dyn Link>) -> Self {
        Self {
            link,
            decoder: Decoder::new(),
            reply_timeout: REPLY_TIMEOUT,
            broadcast_first: false,
        }
    }

    pub fn with_reply_timeout(mut self, timeout: Duration) -> Self {
        self.reply_timeout = timeout;
        self
    }

    pub fn port_name(&self) -> Option<String> {
        self.link.name()
    }

    /// Sends the addressed request and, if it gets no reply, the broadcast request.
    /// After an invalid reply it sends the same request once more, so a single
    /// damaged frame does not interrupt a run.
    ///
    /// The connection remembers which request the probe answered and sends that
    /// request first from then on, so a probe that answers only one of them is not
    /// polled at half the rate. The call takes at most two reply timeouts.
    pub fn read_sample(&mut self) -> Result<Reading, ExchangeError> {
        let (first, second) = if self.broadcast_first {
            (REQUEST_BROADCAST, REQUEST_ADDRESSED)
        } else {
            (REQUEST_ADDRESSED, REQUEST_BROADCAST)
        };
        match self.exchange(first) {
            Err(ExchangeError::NoReply) => {
                let result = self.exchange(second);
                if result.is_ok() {
                    self.broadcast_first = !self.broadcast_first;
                }
                result
            }
            Err(ExchangeError::InvalidReply { .. }) => self.exchange(first),
            result => result,
        }
    }

    /// Discards stale input, sends `request` and waits at most the reply timeout.
    ///
    /// The first complete frame decides the result. If one read completes an
    /// invalid frame and a valid one, the valid reading is the result. Echoes and
    /// bytes outside a frame do not end the wait.
    pub fn exchange(&mut self, request: &[u8]) -> Result<Reading, ExchangeError> {
        self.decoder.reset();
        self.link
            .discard_input()
            .map_err(ExchangeError::Disconnected)?;
        self.link
            .send(request)
            .map_err(ExchangeError::Disconnected)?;

        let deadline = Instant::now() + self.reply_timeout;
        let mut buf = [0u8; 256];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ExchangeError::NoReply);
            }
            let n = match self.link.receive(&mut buf, remaining) {
                Ok(0) => {
                    return Err(ExchangeError::Disconnected(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "end of file on serial port",
                    )));
                }
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::TimedOut => continue,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ExchangeError::Disconnected(e)),
            };
            let mut invalid = None;
            for event in self.decoder.push(&buf[..n]) {
                match event {
                    Event::Reading(reading) => return Ok(reading),
                    Event::Invalid {
                        error: DecodeError::Unrecognized,
                        ..
                    } => {}
                    Event::Invalid { error, bytes } => {
                        invalid.get_or_insert(ExchangeError::InvalidReply { error, bytes });
                    }
                }
            }
            if let Some(error) = invalid {
                return Err(error);
            }
        }
    }
}

/// Which port the worker uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortChoice {
    /// Run [`discover`] before each open attempt.
    Automatic,
    /// Open this path, as the operator selected it.
    Path(String),
}

/// Link state reported by the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    /// Automatic selection found no candidate port.
    NoPort,
    /// Automatic selection found several candidates. Select one manually.
    Ambiguous(Vec<PortInfo>),
    /// The port list could not be read.
    ListFailed(String),
    CannotOpen {
        path: String,
        error: String,
    },
    Open {
        path: String,
    },
    /// An open port failed at `at`. The worker closed it and tries to open a port again.
    Lost {
        at: Instant,
        path: String,
        error: String,
    },
}

/// One validated reading, timestamped on the worker when it was decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub at: Instant,
    pub reading: Reading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    Status(LinkStatus),
    Sample(Sample),
    /// The port stayed open, but this exchange gave no valid reading.
    Fault {
        at: Instant,
        error: String,
    },
    /// The computer was suspended before `at` and after the update before this one.
    /// `total` is the new value of [`crate::clock::suspended_total`].
    Suspended {
        at: Instant,
        total: Duration,
    },
}

/// A shorter suspended time is not reported. It is less than one polling interval.
pub const MIN_SUSPEND: Duration = Duration::from_secs(1);

type SuspendClock = Box<dyn FnMut() -> Duration + Send>;

/// Reports an increase of the suspended time.
struct SuspendWatch {
    clock: SuspendClock,
    reported: Duration,
}

impl SuspendWatch {
    fn new(mut clock: SuspendClock) -> Self {
        let reported = clock();
        Self { clock, reported }
    }

    fn check(&mut self, send: &dyn Fn(Update)) {
        let total = (self.clock)();
        if total.saturating_sub(self.reported) >= MIN_SUSPEND {
            self.reported = total;
            send(Update::Suspended {
                at: Instant::now(),
                total,
            });
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerConfig {
    /// Time from the start of one exchange to the start of the next.
    pub poll_interval: Duration,
    /// Wait between attempts to find or open a port.
    pub retry_interval: Duration,
    pub reply_timeout: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(1),
            retry_interval: Duration::from_secs(1),
            reply_timeout: REPLY_TIMEOUT,
        }
    }
}

type ListFn = dyn FnMut() -> Result<Vec<PortInfo>, serialport::Error> + Send;
type OpenFn = dyn FnMut(&str) -> Result<Connection, OpenError> + Send;

/// How the worker lists and opens ports. Tests replace the system functions.
pub struct PortAccess {
    pub list: Box<ListFn>,
    pub open: Box<OpenFn>,
}

impl PortAccess {
    pub fn system() -> Self {
        Self {
            list: Box::new(list_ports),
            open: Box::new(open),
        }
    }
}

enum Command {
    Select(PortChoice),
    Stop,
}

/// Background thread that owns the port and polls the probe.
///
/// Dropping the worker stops the thread and closes the port. The drop waits for
/// an exchange in progress, at most two reply timeouts.
pub struct Worker {
    commands: mpsc::Sender<Command>,
    updates: mpsc::Receiver<Update>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Worker {
    /// Starts the worker. `notify` runs after each update, for example to request a repaint.
    pub fn spawn(
        choice: PortChoice,
        access: PortAccess,
        config: WorkerConfig,
        notify: Box<dyn Fn() + Send>,
    ) -> Self {
        let clock = Box::new(crate::clock::suspended_total);
        Self::spawn_with_clock(choice, access, config, notify, clock)
    }

    /// [`Worker::spawn`] with a replaced suspend clock, for tests.
    pub fn spawn_with_clock(
        choice: PortChoice,
        access: PortAccess,
        config: WorkerConfig,
        notify: Box<dyn Fn() + Send>,
        clock: Box<dyn FnMut() -> Duration + Send>,
    ) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (update_tx, updates) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("probe".to_owned())
            .spawn(move || {
                let send = |update| {
                    if update_tx.send(update).is_ok() {
                        notify();
                    }
                };
                let suspend = SuspendWatch::new(clock);
                run(choice, access, config, &command_rx, &send, suspend);
            })
            .expect("spawn the probe thread");
        Self {
            commands,
            updates,
            thread: Some(thread),
        }
    }

    /// Closes the current port and uses `choice` from the next attempt.
    pub fn select(&self, choice: PortChoice) {
        let _ = self.commands.send(Command::Select(choice));
    }

    /// True if the thread ended without a request, for example after a panic. Updates
    /// that it sent before can still be in the queue.
    pub fn has_stopped(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    /// Returns the updates received so far without waiting.
    pub fn drain(&self) -> Vec<Update> {
        self.updates.try_iter().collect()
    }

    /// Waits up to `timeout` for the next update. For tests and tools.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Update> {
        self.updates.recv_timeout(timeout).ok()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The `Lost` error when the operator selects another port while one is open.
pub const PORT_CHANGED: &str = "port closed to use another port";

/// Waits until `until` for a command. Returns `false` on stop.
///
/// Selecting a port closes the open one and reports it as lost, so a live run
/// records the interruption.
fn wait(
    commands: &mpsc::Receiver<Command>,
    until: Instant,
    choice: &mut PortChoice,
    connection: &mut Option<(String, Connection)>,
    send: &dyn Fn(Update),
) -> bool {
    match commands.recv_timeout(until.saturating_duration_since(Instant::now())) {
        Ok(Command::Select(new)) => {
            *choice = new;
            if let Some((path, _)) = connection.take() {
                send(Update::Status(LinkStatus::Lost {
                    at: Instant::now(),
                    path,
                    error: PORT_CHANGED.to_owned(),
                }));
            }
            true
        }
        Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => false,
        Err(mpsc::RecvTimeoutError::Timeout) => true,
    }
}

fn run(
    mut choice: PortChoice,
    mut access: PortAccess,
    config: WorkerConfig,
    commands: &mpsc::Receiver<Command>,
    send: &dyn Fn(Update),
    mut suspend: SuspendWatch,
) {
    let mut connection: Option<(String, Connection)> = None;
    loop {
        // Before the time of the next update is read, so the updates stay in order.
        suspend.check(send);
        let started = Instant::now();
        let next = match connection.as_mut() {
            None => {
                connection = connect(&choice, &mut access, config, send);
                if connection.is_some() {
                    continue;
                }
                started + config.retry_interval
            }
            Some((path, conn)) => {
                let result = conn.read_sample();
                suspend.check(send);
                match result {
                    Ok(reading) => send(Update::Sample(Sample {
                        at: Instant::now(),
                        reading,
                    })),
                    Err(ExchangeError::Disconnected(e)) => {
                        send(Update::Status(LinkStatus::Lost {
                            at: Instant::now(),
                            path: path.clone(),
                            error: e.to_string(),
                        }));
                        connection = None;
                    }
                    Err(e) => send(Update::Fault {
                        at: Instant::now(),
                        error: e.to_string(),
                    }),
                }
                if connection.is_some() {
                    started + config.poll_interval
                } else {
                    started + config.retry_interval
                }
            }
        };
        if !wait(commands, next, &mut choice, &mut connection, send) {
            return;
        }
    }
}

fn connect(
    choice: &PortChoice,
    access: &mut PortAccess,
    config: WorkerConfig,
    send: &dyn Fn(Update),
) -> Option<(String, Connection)> {
    let path = match choice {
        PortChoice::Path(path) => path.clone(),
        PortChoice::Automatic => match (access.list)() {
            Err(e) => {
                send(Update::Status(LinkStatus::ListFailed(e.to_string())));
                return None;
            }
            Ok(ports) => match discover(&ports) {
                Discovery::Found(port) => port.name,
                Discovery::NotFound => {
                    send(Update::Status(LinkStatus::NoPort));
                    return None;
                }
                Discovery::Ambiguous(ports) => {
                    send(Update::Status(LinkStatus::Ambiguous(ports)));
                    return None;
                }
            },
        },
    };
    match (access.open)(&path) {
        Ok(conn) => {
            send(Update::Status(LinkStatus::Open { path: path.clone() }));
            Some((path, conn.with_reply_timeout(config.reply_timeout)))
        }
        Err(e) => {
            send(Update::Status(LinkStatus::CannotOpen {
                path,
                error: e.source.to_string(),
            }));
            None
        }
    }
}
