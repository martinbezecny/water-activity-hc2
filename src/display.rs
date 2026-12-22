//! Text for values on the screen. The report uses the same functions.

use std::time::Duration;

use crate::measurement::MarkerCheck;
use crate::protocol::Decimal;

/// Digits after the point for Aw on the main screen.
pub const AW_SCREEN_DIGITS: u32 = 3;
/// Digits after the point for °C on the main screen.
pub const TEMPERATURE_SCREEN_DIGITS: u32 = 1;

pub fn aw_text(aw: Decimal) -> String {
    aw.fixed(AW_SCREEN_DIGITS).to_string()
}

pub fn temperature_text(temperature_c: Decimal) -> String {
    format!("{} °C", temperature_c.fixed(TEMPERATURE_SCREEN_DIGITS))
}

/// `mm:ss` below one hour, `h:mm:ss` from one hour. Whole seconds, rounded down.
pub fn elapsed_text(elapsed: Duration) -> String {
    let total = elapsed.as_secs();
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// The warning for a file whose samples do not support its stored equilibrium, or whose
/// equilibrium was not checked. `None` when there is nothing to warn about.
pub fn marker_warning(check: MarkerCheck) -> Option<String> {
    let recomputed = match check {
        MarkerCheck::Confirmed => return None,
        MarkerCheck::Unchecked => {
            return Some(
                "The equilibrium was not checked: the file uses a method version that this \
                 program does not have."
                    .to_owned(),
            );
        }
        MarkerCheck::Differs(recomputed) => recomputed,
    };
    let result = recomputed.map_or("no equilibrium".to_owned(), |e| {
        format!("equilibrium at {}", elapsed_text(e.elapsed))
    });
    Some(format!(
        "Warning: the stored equilibrium does not agree with the samples, which give {result}. \
         The file may have been changed after it was saved."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap()
    }

    #[test]
    fn screen_values_use_fixed_digits() {
        assert_eq!(aw_text(d("0.7501")), "0.750");
        assert_eq!(aw_text(d("0.2437")), "0.244");
        assert_eq!(temperature_text(d("26.08")), "26.1 °C");
        assert_eq!(temperature_text(d("-2.5")), "-2.5 °C");
    }

    #[test]
    fn elapsed_switches_to_hours() {
        let s = Duration::from_secs;
        assert_eq!(elapsed_text(Duration::ZERO), "00:00");
        assert_eq!(elapsed_text(Duration::from_millis(59_999)), "00:59");
        assert_eq!(elapsed_text(s(50 * 60)), "50:00");
        assert_eq!(elapsed_text(s(3599)), "59:59");
        assert_eq!(elapsed_text(s(3600)), "1:00:00");
        assert_eq!(elapsed_text(s(10 * 3600 + 62)), "10:01:02");
    }
}
