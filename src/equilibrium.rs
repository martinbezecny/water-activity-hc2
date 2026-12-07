//! Drift-based equilibrium detection (trial method, not yet validated on bench traces).
//!
//! For each channel, fit a least-squares line against elapsed minutes over the last
//! `window` of uninterrupted samples. A sample is eligible when the window is fully
//! covered and both absolute slopes are strictly below their limits. Equilibrium first
//! qualifies after eligibility holds without a break for `hold`. A gap restarts both.

use std::collections::VecDeque;
use std::time::Duration;

/// Identifies this estimator and policy in saved runs and reports.
pub const METHOD_VERSION: &str = "linear-drift-trial-1";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Criteria {
    pub aw_per_minute: f64,
    pub temperature_c_per_minute: f64,
    pub window: Duration,
    pub hold: Duration,
    /// A sample interval longer than this many expected intervals is a gap.
    pub gap_intervals: u32,
}

impl Default for Criteria {
    fn default() -> Self {
        Self {
            aw_per_minute: 0.0001,
            temperature_c_per_minute: 0.5,
            window: Duration::from_secs(5 * 60),
            hold: Duration::from_secs(2 * 60),
            gap_intervals: 3,
        }
    }
}

/// Stability at the latest sample. It can change in both directions.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stability {
    /// Aw per minute over the window, once the window is covered.
    pub aw_slope: Option<f64>,
    /// °C per minute over the window, once the window is covered.
    pub temperature_slope: Option<f64>,
    /// Start of the current unbroken eligible period.
    pub eligible_since: Option<Duration>,
    /// Eligible for at least the hold time.
    pub stable: bool,
}

/// The first sample at which equilibrium qualified. Set once per run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Equilibrium {
    /// Index into the run's samples.
    pub index: usize,
    pub elapsed: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    elapsed: Duration,
    aw: f64,
    temperature: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Detector {
    criteria: Criteria,
    window: VecDeque<Point>,
    segment_start: Duration,
    current: Stability,
    first: Option<Equilibrium>,
}

impl Detector {
    pub fn new(criteria: Criteria) -> Self {
        Self {
            criteria,
            window: VecDeque::new(),
            segment_start: Duration::ZERO,
            current: Stability::default(),
            first: None,
        }
    }

    pub fn criteria(&self) -> &Criteria {
        &self.criteria
    }

    pub fn current(&self) -> &Stability {
        &self.current
    }

    pub fn first(&self) -> Option<Equilibrium> {
        self.first
    }

    /// Adds sample `index`. `after_gap` is true when a gap separates it from the
    /// previous sample; qualification then restarts at this sample.
    pub fn push(
        &mut self,
        index: usize,
        elapsed: Duration,
        aw: f64,
        temperature: f64,
        after_gap: bool,
    ) {
        if after_gap || self.window.is_empty() {
            self.window.clear();
            self.segment_start = elapsed;
            self.current = Stability::default();
        }
        self.window.push_back(Point {
            elapsed,
            aw,
            temperature,
        });
        let from = elapsed.saturating_sub(self.criteria.window);
        while self.window.front().is_some_and(|p| p.elapsed < from) {
            self.window.pop_front();
        }

        let covered = elapsed - self.segment_start >= self.criteria.window;
        let (aw_slope, temperature_slope) = if covered {
            (
                slope(&self.window, |p| p.aw),
                slope(&self.window, |p| p.temperature),
            )
        } else {
            (None, None)
        };
        let eligible = matches!(
            (aw_slope, temperature_slope),
            (Some(a), Some(t))
                if below(a, self.criteria.aw_per_minute)
                    && below(t, self.criteria.temperature_c_per_minute)
        );
        let eligible_since = if eligible {
            Some(self.current.eligible_since.unwrap_or(elapsed))
        } else {
            None
        };
        let stable = eligible_since.is_some_and(|since| elapsed - since >= self.criteria.hold);
        self.current = Stability {
            aw_slope,
            temperature_slope,
            eligible_since,
            stable,
        };
        if stable && self.first.is_none() {
            self.first = Some(Equilibrium { index, elapsed });
        }
    }
}

/// The first equilibrium of recorded samples, as a live run would find it. Each item
/// is (elapsed, Aw, temperature in °C, a gap ends at this sample).
pub fn recompute(
    criteria: Criteria,
    samples: impl IntoIterator<Item = (Duration, f64, f64, bool)>,
) -> Option<Equilibrium> {
    let mut detector = Detector::new(criteria);
    for (index, (elapsed, aw, temperature, after_gap)) in samples.into_iter().enumerate() {
        detector.push(index, elapsed, aw, temperature, after_gap);
        if detector.first().is_some() {
            break;
        }
    }
    detector.first()
}

/// Relative margin for the strict limit test. The fitted slope has floating-point
/// error, so a slope that equals the limit can be computed just below it.
const LIMIT_TOLERANCE: f64 = 1e-9;

/// True if `|slope|` is below `limit` by more than the numerical error of the fit.
fn below(slope: f64, limit: f64) -> bool {
    slope.abs() < limit * (1.0 - LIMIT_TOLERANCE)
}

/// Least-squares slope per minute: Σ(Δt·Δy) / Σ(Δt²) with centered values.
/// `None` without time variance or with a non-finite result.
fn slope(points: &VecDeque<Point>, value: impl Fn(&Point) -> f64) -> Option<f64> {
    let origin = points.front()?.elapsed;
    let minutes = |p: &Point| (p.elapsed - origin).as_secs_f64() / 60.0;
    let n = points.len() as f64;
    let mean_t = points.iter().map(minutes).sum::<f64>() / n;
    let mean_y = points.iter().map(&value).sum::<f64>() / n;
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for p in points {
        let dt = minutes(p) - mean_t;
        sxy += dt * (value(p) - mean_y);
        sxx += dt * dt;
    }
    let result = sxy / sxx;
    (sxx > 0.0 && result.is_finite()).then_some(result)
}
