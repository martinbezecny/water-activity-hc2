//! Rotronic AirChip read-request framing and reply decoding.
//!
//! Field layout and checksum rule: tests/fixtures/hc2-aw-usb/README.md.

use std::fmt;

pub const REQUEST_ADDRESSED: &[u8] = b"{F00RDD}\r";
pub const REQUEST_BROADCAST: &[u8] = b"{ 99RDD}\r";

/// Longest line kept while waiting for a delimiter. Captured replies are 105 bytes.
pub const MAX_LINE: usize = 512;

const HUMIDITY_VALUE: usize = 1;
const HUMIDITY_UNIT: usize = 2;
const HUMIDITY_STATUS: usize = 3;
const TEMPERATURE_VALUE: usize = 5;
const TEMPERATURE_UNIT: usize = 6;
const TEMPERATURE_STATUS: usize = 7;
const PROBE_SERIAL: usize = 16;
const DEVICE_NAME: usize = 17;
const MIN_FIELDS: usize = TEMPERATURE_UNIT + 1;

/// A decimal number with the precision the device reported.
///
/// Equality compares numeric value: 0.750 equals 0.7500.
#[derive(Debug, Clone, Copy)]
pub struct Decimal {
    mantissa: i64,
    scale: u32,
}

impl Decimal {
    pub const MAX_SCALE: u32 = 12;

    /// Parses `[+-]digits[.digits]` after trimming spaces. Rejects exponents, NaN and infinity.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_matches(' ');
        let (negative, unsigned) = match text.as_bytes().first()? {
            b'-' => (true, &text[1..]),
            b'+' => (false, &text[1..]),
            _ => (false, text),
        };
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() && fraction.is_empty() || !all_digits(whole) || !all_digits(fraction) {
            return None;
        }
        let scale = u32::try_from(fraction.len()).ok()?;
        if scale > Self::MAX_SCALE {
            return None;
        }
        let mut mantissa: i64 = 0;
        for b in whole.bytes().chain(fraction.bytes()) {
            mantissa = mantissa.checked_mul(10)?.checked_add(i64::from(b - b'0'))?;
        }
        Some(Self {
            mantissa: if negative { -mantissa } else { mantissa },
            scale,
        })
    }

    pub fn mantissa(&self) -> i64 {
        self.mantissa
    }

    /// Number of digits after the decimal point.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// Divides by 100 exactly by raising the scale.
    pub fn percent_to_fraction(self) -> Option<Self> {
        let scale = self.scale + 2;
        (scale <= Self::MAX_SCALE).then_some(Self {
            mantissa: self.mantissa,
            scale,
        })
    }

    /// The value with exactly `scale` digits after the point: rounded half away from
    /// zero, or padded with zeros. For display only; comparisons use the recorded value.
    /// If padding would overflow, or `scale` exceeds [`Self::MAX_SCALE`], the value
    /// keeps fewer digits. Probe values cannot reach either case.
    pub fn fixed(self, scale: u32) -> Self {
        if scale >= self.scale {
            let factor = 10i64.pow(scale.min(Self::MAX_SCALE) - self.scale);
            return match self.mantissa.checked_mul(factor) {
                Some(mantissa) => Self {
                    mantissa,
                    scale: scale.min(Self::MAX_SCALE),
                },
                None => self,
            };
        }
        let factor = 10i64.pow(self.scale - scale);
        let (quotient, remainder) = (self.mantissa / factor, self.mantissa % factor);
        let mantissa = if remainder.abs() * 2 >= factor {
            quotient + remainder.signum()
        } else {
            quotient
        };
        Self { mantissa, scale }
    }

    /// For slope fitting and display coordinates only.
    pub fn to_f64(self) -> f64 {
        self.mantissa as f64 / 10f64.powi(self.scale as i32)
    }

    fn aligned(&self, scale: u32) -> i128 {
        i128::from(self.mantissa) * 10i128.pow(scale - self.scale)
    }
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Self) -> bool {
        let scale = self.scale.max(other.scale);
        self.aligned(scale) == other.aligned(scale)
    }
}

impl Eq for Decimal {}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.mantissa < 0 { "-" } else { "" };
        let digits = self.mantissa.unsigned_abs().to_string();
        let scale = self.scale as usize;
        if scale == 0 {
            return write!(f, "{sign}{digits}");
        }
        let digits = format!("{digits:0>width$}", width = scale + 1);
        let (whole, fraction) = digits.split_at(digits.len() - scale);
        write!(f, "{sign}{whole}.{fraction}")
    }
}

/// A value and unit exactly as the device sent them, decoded as Latin-1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawValue {
    pub value: String,
    pub unit: String,
}

/// One validated measurement reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// Responding device address from the header, for example `F00`.
    pub address: String,
    pub aw: Decimal,
    pub temperature_c: Decimal,
    pub humidity_raw: RawValue,
    pub temperature_raw: RawValue,
    /// Serial number reported by the probe. `None` when absent or blank.
    pub probe_serial: Option<String>,
    /// Every field after the header, Latin-1 decoded and untrimmed, for investigation.
    pub fields: Vec<String>,
}

impl Reading {
    /// Device name reported by the probe, for example `HC2-AW-USB`. `None` when absent or blank.
    pub fn device_name(&self) -> Option<&str> {
        self.fields
            .get(DEVICE_NAME)
            .map(|s| s.trim_matches(' '))
            .filter(|s| !s.is_empty())
    }

    /// Reply fields that hold only `name`, so that [`Reading::device_name`] returns it.
    pub(crate) fn fields_with_device_name(name: &str) -> Vec<String> {
        let mut fields = vec![String::new(); DEVICE_NAME];
        fields.push(name.to_owned());
        fields
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// A frame was interrupted by the start of another frame.
    Truncated,
    /// Bytes outside any frame.
    Unrecognized,
    /// No delimiter within [`MAX_LINE`] bytes.
    Overflow,
    Checksum {
        expected: u8,
        found: u8,
    },
    Header,
    TooFewFields(usize),
    InvalidNumber {
        field: usize,
        text: String,
    },
    UnsupportedUnit {
        field: usize,
        unit: String,
    },
    /// A humidity or temperature status field is not all zeros.
    Status {
        field: usize,
        text: String,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "reply interrupted by a new frame"),
            Self::Unrecognized => write!(f, "unrecognized bytes outside a reply"),
            Self::Overflow => write!(f, "no line end within {MAX_LINE} bytes"),
            Self::Checksum { expected, found } => {
                write!(f, "checksum mismatch: expected {expected}, found {found}")
            }
            Self::Header => write!(f, "missing or malformed reply header"),
            Self::TooFewFields(n) => write!(f, "reply has {n} fields, needs {MIN_FIELDS}"),
            Self::InvalidNumber { field, text } => {
                write!(f, "field {field} is not a number: {text:?}")
            }
            Self::UnsupportedUnit { field, unit } => {
                write!(f, "field {field} has unsupported unit {unit:?}")
            }
            Self::Status { field, text } => {
                write!(f, "probe status {text:?} in field {field}")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Reading(Reading),
    Invalid { error: DecodeError, bytes: Vec<u8> },
}

/// Splits a byte stream into lines and decodes each reply.
///
/// Request echoes (frames that end in `}`) are skipped. A partial line stays buffered
/// until its delimiter arrives; call [`Decoder::reset`] after a disconnect.
#[derive(Debug, Default)]
pub struct Decoder {
    line: Vec<u8>,
    discarding: bool,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.line.clear();
        self.discarding = false;
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        for &byte in bytes {
            if byte == b'\r' || byte == b'\n' {
                if !self.discarding {
                    let line = std::mem::take(&mut self.line);
                    decode_line(&line, &mut events);
                }
                self.discarding = false;
            } else if !self.discarding {
                self.line.push(byte);
                if self.line.len() > MAX_LINE {
                    events.push(Event::Invalid {
                        error: DecodeError::Overflow,
                        bytes: std::mem::take(&mut self.line),
                    });
                    self.discarding = true;
                }
            }
        }
        events
    }
}

fn decode_line(line: &[u8], events: &mut Vec<Event>) {
    let starts: Vec<usize> = line
        .iter()
        .enumerate()
        .filter_map(|(i, &b)| (b == b'{').then_some(i))
        .collect();
    let first = starts.first().copied().unwrap_or(line.len());
    if line[..first].iter().any(|&b| b != b' ') {
        events.push(Event::Invalid {
            error: DecodeError::Unrecognized,
            bytes: line[..first].to_vec(),
        });
    }
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(line.len());
        let frame = &line[start..end];
        if frame.last() == Some(&b'}') {
            continue;
        }
        let result = if end < line.len() {
            Err(DecodeError::Truncated)
        } else {
            decode_frame(frame)
        };
        events.push(match result {
            Ok(reading) => Event::Reading(reading),
            Err(error) => Event::Invalid {
                error,
                bytes: frame.to_vec(),
            },
        });
    }
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Checksum character for the bytes from `{` through the last `;`.
pub fn checksum(body: &[u8]) -> u8 {
    let sum: u32 = body.iter().map(|&b| u32::from(b)).sum();
    (sum % 64 + 32) as u8
}

/// Decodes one reply from `{` through the checksum byte, without the line delimiter.
pub fn decode_frame(frame: &[u8]) -> Result<Reading, DecodeError> {
    let (&found, body) = frame.split_last().ok_or(DecodeError::Header)?;
    if body.last() != Some(&b';') {
        return Err(DecodeError::Header);
    }
    let expected = checksum(body);
    if expected != found {
        return Err(DecodeError::Checksum { expected, found });
    }
    let header_ok = body.len() > 8
        && body[0] == b'{'
        && (body[1].is_ascii_uppercase() || body[1] == b' ')
        && body[2].is_ascii_digit()
        && body[3].is_ascii_digit()
        && body[4..7].eq_ignore_ascii_case(b"rdd")
        && body[7] == b' ';
    if !header_ok {
        return Err(DecodeError::Header);
    }
    let raw_fields: Vec<&[u8]> = body[8..body.len() - 1].split(|&b| b == b';').collect();
    if raw_fields.len() < MIN_FIELDS {
        return Err(DecodeError::TooFewFields(raw_fields.len()));
    }
    let fields: Vec<String> = raw_fields.iter().map(|f| latin1(f)).collect();
    let number = |index: usize| {
        Decimal::parse(&fields[index]).ok_or_else(|| DecodeError::InvalidNumber {
            field: index,
            text: fields[index].clone(),
        })
    };
    let humidity = number(HUMIDITY_VALUE)?;
    let temperature = number(TEMPERATURE_VALUE)?;
    let unsupported = |index: usize| DecodeError::UnsupportedUnit {
        field: index,
        unit: fields[index].clone(),
    };

    let aw = match fields[HUMIDITY_UNIT].trim_matches(' ') {
        "Aw" => humidity,
        unit if unit.eq_ignore_ascii_case("%rh") => {
            humidity
                .percent_to_fraction()
                .ok_or_else(|| DecodeError::InvalidNumber {
                    field: HUMIDITY_VALUE,
                    text: fields[HUMIDITY_VALUE].clone(),
                })?
        }
        _ => return Err(unsupported(HUMIDITY_UNIT)),
    };
    // Latin-1 degree sign, or its UTF-8 encoding read as Latin-1.
    let temperature_c = match raw_fields[TEMPERATURE_UNIT].trim_ascii() {
        b"\xb0C" | b"\xc2\xb0C" => temperature,
        _ => return Err(unsupported(TEMPERATURE_UNIT)),
    };

    // The meaning of the status codes is undocumented; every capture shows `000`.
    // Another code may mark the value as invalid, so the reading is not recorded.
    // A short reply without the temperature status field is accepted.
    for index in [HUMIDITY_STATUS, TEMPERATURE_STATUS] {
        if let Some(text) = fields.get(index) {
            let code = text.trim_matches(' ');
            if code.is_empty() || code.bytes().any(|b| b != b'0') {
                return Err(DecodeError::Status {
                    field: index,
                    text: text.clone(),
                });
            }
        }
    }

    let probe_serial = fields
        .get(PROBE_SERIAL)
        .map(|s| s.trim_matches(' '))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Ok(Reading {
        address: latin1(&body[1..4]),
        aw,
        temperature_c,
        humidity_raw: RawValue {
            value: fields[HUMIDITY_VALUE].clone(),
            unit: fields[HUMIDITY_UNIT].clone(),
        },
        temperature_raw: RawValue {
            value: fields[TEMPERATURE_VALUE].clone(),
            unit: fields[TEMPERATURE_UNIT].clone(),
        },
        probe_serial,
        fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap()
    }

    #[test]
    fn decimal_equality_ignores_trailing_zeros() {
        assert_eq!(d("0.750"), d("0.7500"));
        assert_ne!(d("0.7501"), d("0.7502"));
        assert_eq!(d("26"), d("26.00"));
        assert_eq!(d("-0.5"), d("-0.50"));
    }

    #[test]
    fn decimal_display_keeps_reported_precision() {
        assert_eq!(d("0.2430").to_string(), "0.2430");
        assert_eq!(d(" 26.08").to_string(), "26.08");
        assert_eq!(d("-0.05").to_string(), "-0.05");
        assert_eq!(d("+7").to_string(), "7");
        assert_eq!(d(".5").to_string(), "0.5");
        assert_eq!(
            d("75.00").percent_to_fraction().unwrap().to_string(),
            "0.7500"
        );
    }

    #[test]
    fn decimal_rejects_non_decimal_text() {
        for text in [
            "",
            " ",
            "-",
            ".",
            "---.-",
            "1e5",
            "nan",
            "NaN",
            "inf",
            "-inf",
            "1.2.3",
            "0x10",
            "1,5",
            "12a",
            "- 1",
            "99999999999999999999",
        ] {
            assert_eq!(Decimal::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn decimal_fixed_rounds_half_away_from_zero_and_pads() {
        assert_eq!(d("0.7501").fixed(3).to_string(), "0.750");
        assert_eq!(d("0.7502").fixed(3).to_string(), "0.750");
        assert_eq!(d("0.7505").fixed(3).to_string(), "0.751");
        assert_eq!(d("0.2437").fixed(3).to_string(), "0.244");
        assert_eq!(d("0.75").fixed(3).to_string(), "0.750");
        assert_eq!(d("26.08").fixed(1).to_string(), "26.1");
        assert_eq!(d("26.05").fixed(1).to_string(), "26.1");
        assert_eq!(d("26.04").fixed(1).to_string(), "26.0");
        assert_eq!(d("-0.05").fixed(1).to_string(), "-0.1");
        assert_eq!(d("-0.04").fixed(1).to_string(), "0.0");
        assert_eq!(d("23").fixed(1).to_string(), "23.0");
        assert_eq!(d("0.9999").fixed(3).to_string(), "1.000");
        // Display rounding never changes the recorded value.
        assert_ne!(d("0.7501"), d("0.7502"));
    }

    #[test]
    fn decimal_to_f64() {
        assert!((d("0.2437").to_f64() - 0.2437).abs() < 1e-12);
        assert!((d("-12.5").to_f64() + 12.5).abs() < 1e-12);
    }
}
