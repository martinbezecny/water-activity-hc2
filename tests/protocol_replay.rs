//! Decoder replay against the real HC2-AW-USB captures, plus synthetic edge cases.
//!
//! Frames built with `synthetic()` are not device output. They change a captured
//! reply and recompute its checksum to cover cases the probe did not produce.

use water_activity::protocol::{
    Decimal, DecodeError, Decoder, Event, MAX_LINE, REQUEST_ADDRESSED, REQUEST_BROADCAST, Reading,
    checksum, decode_frame,
};

const REPLIES: [&[u8]; 4] = [
    include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-addressed-2.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-broadcast-1.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-broadcast-2.bin"),
];
const EXPECTED: [(&str, &str); 4] = [
    ("0.2437", "26.08"),
    ("0.2435", "26.08"),
    ("0.2435", "26.08"),
    ("0.2432", "26.09"),
];

fn readings(events: Vec<Event>) -> Vec<Reading> {
    events
        .into_iter()
        .map(|e| match e {
            Event::Reading(r) => r,
            Event::Invalid { error, bytes } => {
                panic!("unexpected {error}: {:?}", String::from_utf8_lossy(&bytes))
            }
        })
        .collect()
}

fn errors(events: &[Event]) -> Vec<DecodeError> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Invalid { error, .. } => Some(error.clone()),
            Event::Reading(_) => None,
        })
        .collect()
}

fn count_readings(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::Reading(_)))
        .count()
}

/// Replaces `from` with `to` in the first captured reply and recomputes the checksum.
fn synthetic(from: &[u8], to: &[u8]) -> Vec<u8> {
    let reply = REPLIES[0];
    let body = &reply[..reply.len() - 2];
    let at = body
        .windows(from.len())
        .position(|w| w == from)
        .expect("pattern in capture");
    let mut out = [&body[..at], to, &body[at + from.len()..]].concat();
    out.push(checksum(&out));
    out.push(b'\r');
    out
}

fn decode_one(bytes: &[u8]) -> Vec<Event> {
    Decoder::new().push(bytes)
}

#[test]
fn request_constants_match_fixtures() {
    assert_eq!(
        REQUEST_ADDRESSED,
        include_bytes!("fixtures/hc2-aw-usb/request-addressed.bin")
    );
    assert_eq!(
        REQUEST_BROADCAST,
        include_bytes!("fixtures/hc2-aw-usb/request-broadcast.bin")
    );
}

#[test]
fn captured_replies_decode_to_python_values() {
    for (reply, (aw, temp)) in REPLIES.iter().zip(EXPECTED) {
        let r = readings(decode_one(reply)).pop().unwrap();
        assert_eq!(r.address, "F00");
        assert_eq!(r.aw.to_string(), aw);
        assert_eq!(r.temperature_c.to_string(), temp);
        assert_eq!(r.humidity_raw.value, aw);
        assert_eq!(r.humidity_raw.unit, "Aw ");
        assert_eq!(r.temperature_raw.value, format!(" {temp}"));
        assert_eq!(r.temperature_raw.unit, "\u{b0}C");
        assert_eq!(r.probe_serial.as_deref(), Some("0061823244"));
        assert_eq!(r.fields.len(), 19);
        assert_eq!(r.fields[15], "V3.2-1");
        assert_eq!(r.fields[17], "HC2-AW-USB  ");
    }
}

#[test]
fn every_two_part_split_yields_the_same_single_reading() {
    for reply in REPLIES {
        let whole = readings(decode_one(reply));
        assert_eq!(whole.len(), 1);
        for cut in 0..=reply.len() {
            let mut decoder = Decoder::new();
            let mut events = decoder.push(&reply[..cut]);
            if cut < reply.len() {
                assert!(events.is_empty(), "early event at cut {cut}");
            }
            events.extend(decoder.push(&reply[cut..]));
            assert_eq!(readings(events), whole, "cut {cut}");
        }
    }
}

#[test]
fn byte_at_a_time_yields_one_reading() {
    for reply in REPLIES {
        let mut decoder = Decoder::new();
        let events: Vec<Event> = reply.iter().flat_map(|b| decoder.push(&[*b])).collect();
        assert_eq!(readings(events).len(), 1);
    }
}

#[test]
fn several_frames_in_one_read_arrive_in_order() {
    let stream = REPLIES.concat();
    let got = readings(decode_one(&stream));
    let aw: Vec<String> = got.iter().map(|r| r.aw.to_string()).collect();
    assert_eq!(aw, EXPECTED.map(|(a, _)| a.to_owned()));
}

#[test]
fn request_echo_is_skipped() {
    for request in [REQUEST_ADDRESSED, REQUEST_BROADCAST] {
        let stream = [request, REPLIES[0]].concat();
        assert_eq!(readings(decode_one(&stream)).len(), 1);
    }
}

#[test]
fn lf_and_crlf_delimiters_are_accepted() {
    let body = &REPLIES[0][..REPLIES[0].len() - 1];
    for ending in [&b"\n"[..], b"\r\n", b"\n\r"] {
        let stream = [body, ending, body, ending].concat();
        assert_eq!(readings(decode_one(&stream)).len(), 2);
    }
}

#[test]
fn truncated_reply_followed_by_new_reply_reports_truncation_then_decodes() {
    let reply = REPLIES[0];
    for cut in 1..reply.len() - 1 {
        let stream = [&reply[..cut], reply].concat();
        let events = decode_one(&stream);
        assert_eq!(errors(&events), vec![DecodeError::Truncated], "cut {cut}");
        assert_eq!(count_readings(&events), 1, "cut {cut}");
    }
}

#[test]
fn truncated_reply_ended_by_delimiter_is_invalid() {
    let reply = REPLIES[0];
    for cut in 1..reply.len() - 1 {
        let stream = [&reply[..cut], b"\r"].concat();
        let events = decode_one(&stream);
        assert_eq!(count_readings(&events), 0, "cut {cut}");
        assert_eq!(errors(&events).len(), 1, "cut {cut}");
    }
}

#[test]
fn unplug_mid_reply_then_reset_discards_partial_bytes() {
    let reply = REPLIES[0];
    let mut decoder = Decoder::new();
    assert!(decoder.push(&reply[..60]).is_empty());
    decoder.reset();
    let events = decoder.push(reply);
    assert!(errors(&events).is_empty());
    assert_eq!(count_readings(&events), 1);
}

#[test]
fn bad_checksum_is_rejected() {
    let mut reply = REPLIES[0].to_vec();
    let at = reply.len() - 2;
    reply[at] += 1;
    assert_eq!(
        errors(&decode_one(&reply)),
        vec![DecodeError::Checksum {
            expected: b'(',
            found: b')'
        }]
    );
    let mut digit = REPLIES[0].to_vec();
    digit[17] = b'8';
    assert!(matches!(
        decode_frame(&digit[..digit.len() - 1]),
        Err(DecodeError::Checksum { .. })
    ));
}

#[test]
fn synthetic_rh_reply_normalizes_to_aw() {
    let frame = synthetic(b"0.2437;Aw ", b"75.00;%RH");
    let r = readings(decode_one(&frame)).pop().unwrap();
    assert_eq!(r.aw, Decimal::parse("0.75").unwrap());
    assert_eq!(r.aw.to_string(), "0.7500");
    assert_eq!(r.humidity_raw.value, "75.00");
    assert_eq!(r.humidity_raw.unit, "%RH");

    let lower = synthetic(b"0.2437;Aw ", b" 7.5;%rh ");
    let r = readings(decode_one(&lower)).pop().unwrap();
    assert_eq!(r.aw.to_string(), "0.075");
}

#[test]
fn synthetic_utf8_degree_sign_is_accepted() {
    let frame = synthetic(b"26.08;\xb0C", b"26.08;\xc2\xb0C");
    let r = readings(decode_one(&frame)).pop().unwrap();
    assert_eq!(r.temperature_c.to_string(), "26.08");
}

#[test]
fn synthetic_unsupported_units_are_rejected() {
    let cases: [(&[u8], &[u8], usize); 4] = [
        (b"26.08;\xb0C", b"78.94;\xb0F", 6),
        (b"26.08;\xb0C", b"26.08;C", 6),
        (b"0.2437;Aw ", b"0.2437;g/m3", 2),
        (b"0.2437;Aw ", b"0.2437;", 2),
    ];
    for (from, to, field) in cases {
        let events = decode_one(&synthetic(from, to));
        assert!(
            matches!(&errors(&events)[..], [DecodeError::UnsupportedUnit { field: f, .. }] if *f == field),
            "{events:?}"
        );
        assert_eq!(count_readings(&events), 0);
    }
}

#[test]
fn synthetic_malformed_values_are_rejected_without_substitution() {
    let cases: [(&[u8], &[u8], usize); 7] = [
        (b"0.2437;", b"---.- ;", 1),
        // Observed in the app on the first reply after a USB replug (2026-12-07):
        // field 1 was "\x93.9990" with a valid checksum. The bytes were not captured.
        (b"0.2437;", b"\x93.9990;", 1),
        // 11 decimals plus the scale change for %RH exceeds Decimal::MAX_SCALE.
        (b"0.2437;Aw ", b"0.00000000001;%RH", 1),
        (b"0.2437;", b";", 1),
        (b"0.2437;", b"nan;", 1),
        (b" 26.08;", b" 2e1;", 5),
        (b" 26.08;", b"inf;", 5),
    ];
    for (from, to, field) in cases {
        let events = decode_one(&synthetic(from, to));
        assert!(
            matches!(&errors(&events)[..], [DecodeError::InvalidNumber { field: f, .. }] if *f == field),
            "{events:?}"
        );
        assert_eq!(count_readings(&events), 0);
    }
}

#[test]
fn synthetic_short_reply_without_serial_keeps_serial_unknown() {
    let frame = synthetic(
        b";000;=;nc;---.- ;\xb0C;000; ;006;V3.2-1;0061823244;HC2-AW-USB  ;000;",
        b";",
    );
    let r = readings(decode_one(&frame)).pop().unwrap();
    assert_eq!(r.fields.len(), 7);
    assert_eq!(r.probe_serial, None);

    let blank = synthetic(b"0061823244", b"          ");
    assert_eq!(
        readings(decode_one(&blank)).pop().unwrap().probe_serial,
        None
    );
}

#[test]
fn synthetic_too_few_fields_is_rejected() {
    let frame = synthetic(b";\xb0C;000;=;nc;", b";");
    let frame = synthetic_from(&frame, 6);
    assert_eq!(
        errors(&decode_one(&frame)),
        vec![DecodeError::TooFewFields(6)]
    );
}

/// Keeps the first `n` fields of a synthetic frame and recomputes the checksum.
fn synthetic_from(frame: &[u8], n: usize) -> Vec<u8> {
    let mut out = frame[..8].to_vec();
    for field in frame[8..frame.len() - 2].split(|&b| b == b';').take(n) {
        out.extend_from_slice(field);
        out.push(b';');
    }
    out.push(checksum(&out));
    out.push(b'\r');
    out
}

#[test]
fn synthetic_bad_header_is_rejected() {
    for (from, to) in [
        (&b"rdd"[..], &b"rxx"[..]),
        (b"{F00", b"{f00"),
        (b"rdd ", b"rdd;"),
    ] {
        let events = decode_one(&synthetic(from, to));
        assert_eq!(errors(&events), vec![DecodeError::Header], "{to:?}");
    }
}

#[test]
fn noise_outside_frames_is_reported_and_does_not_block_next_reply() {
    let stream = [&b"\x00garbage\r"[..], REPLIES[0]].concat();
    let events = decode_one(&stream);
    assert_eq!(errors(&events), vec![DecodeError::Unrecognized]);
    assert_eq!(count_readings(&events), 1);
    assert!(decode_one(b"\r\n\r\n").is_empty());
}

#[test]
fn line_without_delimiter_is_bounded() {
    let mut decoder = Decoder::new();
    let events = decoder.push(&vec![b'x'; MAX_LINE + 100]);
    assert_eq!(errors(&events), vec![DecodeError::Overflow]);
    let mut events = decoder.push(b"more junk\r");
    events.extend(decoder.push(REPLIES[0]));
    assert!(errors(&events).is_empty(), "{events:?}");
    assert_eq!(count_readings(&events), 1);
}

#[test]
fn synthetic_status_other_than_zero_is_rejected() {
    let cases: [(&[u8], &[u8], usize); 5] = [
        (b"Aw ;000;", b"Aw ;001;", 3),
        (b"Aw ;000;", b"Aw ;   ;", 3),
        (b"Aw ;000;", b"Aw ;;", 3),
        (b"\xb0C;000;=", b"\xb0C;100;=", 7),
        (b"\xb0C;000;=", b"\xb0C;ERR;=", 7),
    ];
    for (from, to, field) in cases {
        let events = decode_one(&synthetic(from, to));
        assert!(
            matches!(&errors(&events)[..], [DecodeError::Status { field: f, .. }] if *f == field),
            "{events:?}"
        );
        assert_eq!(count_readings(&events), 0);
    }
    // The status of the calculated parameter (field 12) and the device (field 18)
    // is not checked.
    let frame = synthetic(b"---.- ;\xb0C;000;", b"---.- ;\xb0C;005;");
    assert_eq!(count_readings(&decode_one(&frame)), 1);
    let frame = synthetic(b"HC2-AW-USB  ;000;", b"HC2-AW-USB  ;002;");
    assert_eq!(count_readings(&decode_one(&frame)), 1);
}
