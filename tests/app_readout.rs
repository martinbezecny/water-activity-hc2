//! The app state and the headless view for worker updates.

use std::time::Instant;

use water_activity::app::{AppState, ConnectionState};
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::protocol::decode_frame;

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");

fn sample() -> Update {
    let frame = &REPLY[..REPLY.len() - 1];
    Update::Sample(Sample {
        at: Instant::now(),
        reading: decode_frame(frame).unwrap(),
    })
}

fn open() -> Update {
    Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    })
}

#[test]
fn open_port_and_sample_fill_the_readout() {
    let mut state = AppState::startup();
    state.apply(open());
    assert_eq!(state.connection, ConnectionState::Connected);
    assert_eq!(state.port.as_deref(), Some("/dev/ttyUSB0"));
    assert!(state.latest.is_none());

    state.apply(sample());
    let reading = &state.latest.as_ref().unwrap().reading;
    assert_eq!(reading.aw.to_string(), "0.2437");
    assert_eq!(reading.temperature_c.to_string(), "26.08");
    assert!(state.is_connected());
}

#[test]
fn fault_keeps_the_last_reading_until_the_next_sample() {
    let mut state = AppState::startup();
    state.apply(open());
    state.apply(sample());
    state.apply(Update::Fault {
        at: Instant::now(),
        error: "port open, no reply from the probe".to_owned(),
    });
    assert!(state.latest.is_some());
    assert_eq!(
        state.fault.as_deref(),
        Some("port open, no reply from the probe")
    );
    assert!(state.is_connected());

    state.apply(sample());
    assert_eq!(state.fault, None);
}

#[test]
fn lost_port_clears_the_reading() {
    let mut state = AppState::startup();
    state.apply(open());
    state.apply(sample());
    state.apply(Update::Status(LinkStatus::Lost {
        at: Instant::now(),
        path: "/dev/ttyUSB0".to_owned(),
        error: "Broken pipe".to_owned(),
    }));
    assert_eq!(state.connection, ConnectionState::Disconnected);
    assert_eq!(state.port, None);
    assert!(state.latest.is_none());
    assert_eq!(
        state.link_message.as_deref(),
        Some("Connection lost on /dev/ttyUSB0: Broken pipe")
    );

    state.apply(open());
    assert_eq!(state.link_message, None);
}

#[test]
fn discovery_messages_name_the_problem() {
    let mut state = AppState::startup();
    state.apply(Update::Status(LinkStatus::NoPort));
    assert_eq!(
        state.link_message.as_deref(),
        Some("No Rotronic USB port found")
    );
    state.apply(Update::Status(LinkStatus::CannotOpen {
        path: "/dev/ttyUSB0".to_owned(),
        error: "Permission denied".to_owned(),
    }));
    assert_eq!(
        state.link_message.as_deref(),
        Some("Cannot open /dev/ttyUSB0: Permission denied")
    );
    assert!(!state.is_connected());
}
