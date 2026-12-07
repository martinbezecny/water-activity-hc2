//! Integrity checks for the raw HC2-AW-USB captures in tests/fixtures/hc2-aw-usb.

const REQUEST_ADDRESSED: &[u8] = include_bytes!("fixtures/hc2-aw-usb/request-addressed.bin");
const REQUEST_BROADCAST: &[u8] = include_bytes!("fixtures/hc2-aw-usb/request-broadcast.bin");
const REPLIES: [&[u8]; 4] = [
    include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-addressed-2.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-broadcast-1.bin"),
    include_bytes!("fixtures/hc2-aw-usb/reply-broadcast-2.bin"),
];

#[test]
fn requests_match_reference_bytes() {
    assert_eq!(REQUEST_ADDRESSED, b"{F00RDD}\r");
    assert_eq!(REQUEST_BROADCAST, b"{ 99RDD}\r");
}

#[test]
fn replies_are_single_cr_terminated_frames_with_valid_checksum() {
    for reply in REPLIES {
        assert_eq!(reply.len(), 105);
        assert!(reply.starts_with(b"{F00rdd 001;"));
        let (checksum, body) = (reply[reply.len() - 2], &reply[..reply.len() - 2]);
        assert_eq!(reply[reply.len() - 1], b'\r');
        assert!(!body.contains(&b'\r') && !body.contains(&b'\n'));
        assert_eq!(*body.last().unwrap(), b';');
        let sum: u32 = body.iter().map(|&b| u32::from(b)).sum();
        assert_eq!(u32::from(checksum), sum % 64 + 32);
    }
}

#[test]
fn first_reply_matches_python_reading_taken_before_capture() {
    let fields: Vec<&[u8]> = REPLIES[0][8..].split(|&b| b == b';').collect();
    assert_eq!(fields[1], b"0.2437");
    assert_eq!(fields[2], b"Aw ");
    assert_eq!(fields[5], b" 26.08");
    assert_eq!(fields[6], b"\xb0C");
    assert_eq!(fields[16], b"0061823244");
}

#[test]
fn checksum_rule_rejects_a_changed_digit() {
    let mut reply = REPLIES[0].to_vec();
    assert_eq!(&reply[12..18], b"0.2437");
    reply[17] = b'8';
    let body = &reply[..reply.len() - 2];
    let sum: u32 = body.iter().map(|&b| u32::from(b)).sum();
    assert_ne!(u32::from(reply[reply.len() - 2]), sum % 64 + 32);
}
