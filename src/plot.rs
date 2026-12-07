//! The dual-axis plot: transforms, ticks, gap-aware segments, hover flags and drawing.
//!
//! The pure functions are shared with the PDF report; only `draw` uses egui.

use std::ops::Range;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2,
};

use crate::display::elapsed_text;
use crate::equilibrium::Equilibrium;
use crate::measurement::{Gap, RunSample};
use crate::style;

/// Empty or flat data still gets an axis at least this wide.
pub const AW_MIN_SPAN: f64 = 0.01;
pub const TEMPERATURE_MIN_SPAN: f64 = 0.5;
/// Axes used before the first sample.
pub const AW_DEFAULT: Axis = Axis {
    min: 0.0,
    max: 1.0,
    step: 0.2,
    decimals: 3,
};
pub const TEMPERATURE_DEFAULT: Axis = Axis {
    min: 20.0,
    max: 30.0,
    step: 2.0,
    decimals: 1,
};
/// A zero-length time window is drawn as this many minutes.
pub const MIN_WINDOW_MINUTES: f64 = 1.0;

/// Shortest trailing duration that plus can reach.
pub const MIN_DURATION: Duration = Duration::from_secs(1);
/// Smooth-scroll distance, in points, that counts as one wheel notch. Engineering default.
pub const POINTS_PER_STEP: f32 = 50.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zoom {
    /// Plus: a shorter visible duration.
    In,
    /// Minus: a longer visible duration.
    Out,
}

/// The time-range state. The right edge is always the run's end time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Viewport {
    #[default]
    FullRun,
    Trailing(Duration),
}

impl Viewport {
    pub fn window(self, end: Duration) -> TimeWindow {
        match self {
            Viewport::FullRun => TimeWindow::full(end),
            Viewport::Trailing(duration) => TimeWindow {
                start: end.saturating_sub(duration),
                end,
            },
        }
    }

    /// The one zoom operation for buttons and wheel. `end` is the current right edge.
    pub fn zoom(self, end: Duration, direction: Zoom) -> Viewport {
        let window = self.window(end);
        let visible = window.end - window.start;
        match (direction, self) {
            (Zoom::In, _) if visible < MIN_DURATION => self,
            (Zoom::In, _) => Viewport::Trailing((visible / 2).max(MIN_DURATION)),
            (Zoom::Out, Viewport::FullRun) => self,
            (Zoom::Out, Viewport::Trailing(duration)) => {
                let doubled = duration.saturating_mul(2);
                if doubled >= end {
                    Viewport::FullRun
                } else {
                    Viewport::Trailing(doubled)
                }
            }
        }
    }
}

/// Converts wheel events into whole zoom steps: positive for plus, negative for minus.
///
/// A line or page counts as one step. Point deltas from smooth devices accumulate,
/// and the remainder carries to the next event until [`WheelSteps::reset`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WheelSteps {
    remainder: f32,
}

impl WheelSteps {
    pub fn reset(&mut self) {
        self.remainder = 0.0;
    }

    pub fn steps(&mut self, events: &[egui::Event]) -> i32 {
        let mut steps = 0;
        for event in events {
            let egui::Event::MouseWheel { unit, delta, .. } = event else {
                continue;
            };
            if delta.y == 0.0 {
                continue;
            }
            let notches = match unit {
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
                egui::MouseWheelUnit::Point => delta.y / POINTS_PER_STEP,
            };
            self.remainder += notches;
            let whole = self.remainder.trunc();
            steps += whole as i32;
            self.remainder -= whole;
        }
        steps
    }
}

/// The visible elapsed-time range, from [`Viewport::window`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeWindow {
    pub start: Duration,
    pub end: Duration,
}

impl TimeWindow {
    pub fn full(end: Duration) -> Self {
        Self {
            start: Duration::ZERO,
            end,
        }
    }

    /// Start and end in minutes. A zero-length window becomes [`MIN_WINDOW_MINUTES`] long.
    pub fn minutes(&self) -> (f64, f64) {
        let (start, end) = (minutes(self.start), minutes(self.end));
        if end - start < 1e-9 {
            (start, start + MIN_WINDOW_MINUTES)
        } else {
            (start, end)
        }
    }

    pub fn contains(&self, t: Duration) -> bool {
        self.start <= t && t <= self.end
    }
}

pub fn minutes(t: Duration) -> f64 {
    t.as_secs_f64() / 60.0
}

/// A linear axis with evenly spaced major ticks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    /// Digits after the point in tick labels.
    pub decimals: usize,
}

impl Axis {
    /// Ticks from `min` to `max` inclusive.
    pub fn ticks(&self) -> Vec<f64> {
        let count = ((self.max - self.min) / self.step).round() as usize;
        (0..=count)
            .map(|i| self.min + self.step * i as f64)
            .collect()
    }

    pub fn label(&self, value: f64) -> String {
        format!("{value:.*}", self.decimals)
    }

    /// Maps `value` linearly so that `min` is at `low` and `max` at `high`.
    pub fn map(&self, value: f64, low: f32, high: f32) -> f32 {
        let fraction = (value - self.min) / (self.max - self.min);
        low + (high - low) * fraction as f32
    }
}

/// The smallest step of 1, 2 or 5 × 10^k that is at least `raw`.
fn nice_step(raw: f64) -> f64 {
    let raw = raw.max(f64::MIN_POSITIVE);
    let power = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * power)
        .find(|step| *step >= raw * (1.0 - 1e-9))
        .unwrap_or(10.0 * power)
}

fn decimals_for(step: f64) -> usize {
    (-step.log10().floor()).max(0.0) as usize
}

/// A value axis around `low..=high` with about five ticks.
///
/// The range is padded by 5 % and widened to `min_span`, and the ends fall on ticks.
/// Labels use at least `min_decimals` digits.
pub fn value_axis(low: f64, high: f64, min_span: f64, min_decimals: usize) -> Axis {
    let (mut low, mut high) = (low.min(high), low.max(high));
    if high - low < min_span {
        let middle = (low + high) / 2.0;
        low = middle - min_span / 2.0;
        high = middle + min_span / 2.0;
    }
    let pad = (high - low) * 0.05;
    let (low, high) = (low - pad, high + pad);
    let step = nice_step((high - low) / 4.0);
    let min = (low / step).floor() * step;
    let max = (high / step).ceil() * step;
    Axis {
        min,
        max,
        step,
        decimals: decimals_for(step).max(min_decimals),
    }
}

/// The time axis in minutes: exactly the window, with ticks at multiples of a 1-2-5 step.
pub fn time_axis(window: TimeWindow) -> Axis {
    let (start, end) = window.minutes();
    let step = nice_step((end - start) / 10.0);
    Axis {
        min: start,
        max: end,
        step,
        decimals: decimals_for(step),
    }
}

/// Time-axis tick positions inside the window.
pub fn time_ticks(axis: &Axis) -> Vec<f64> {
    let first = (axis.min / axis.step - 1e-9).ceil() as i64;
    let last = (axis.max / axis.step + 1e-9).floor() as i64;
    (first..=last).map(|k| k as f64 * axis.step).collect()
}

/// Axes from all samples, independent of the time window. The Aw axis does not
/// extend below 0 when all values are at least 0.
pub fn value_axes(samples: &[RunSample]) -> (Axis, Axis) {
    let range = |f: fn(&RunSample) -> f64| {
        samples
            .iter()
            .map(f)
            .fold(None, |acc: Option<(f64, f64)>, v| {
                Some(acc.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
            })
    };
    let aw = range(|s| s.reading.aw.to_f64()).map_or(AW_DEFAULT, |(low, high)| {
        let mut axis = value_axis(low, high, AW_MIN_SPAN, 3);
        if low >= 0.0 && axis.min < 0.0 {
            axis.min = 0.0;
        }
        axis
    });
    let temperature = range(|s| s.reading.temperature_c.to_f64())
        .map_or(TEMPERATURE_DEFAULT, |(low, high)| {
            value_axis(low, high, TEMPERATURE_MIN_SPAN, 1)
        });
    (aw, temperature)
}

/// Index ranges of samples to join with lines. A gap that ends at a sample starts a new range.
///
/// The samples must be in time order. One pass over the samples and the sorted gap ends.
pub fn segments(samples: &[RunSample], gaps: &[Gap]) -> Vec<Range<usize>> {
    let mut ends: Vec<Duration> = gaps.iter().filter_map(|g| g.end).collect();
    ends.sort_unstable();
    let mut ends = ends.into_iter().peekable();
    let mut out = Vec::new();
    let mut begin = 0;
    for (i, sample) in samples.iter().enumerate().skip(1) {
        while ends.next_if(|&end| end < sample.elapsed).is_some() {}
        if ends.peek() == Some(&sample.elapsed) {
            out.push(begin..i);
            begin = i;
        }
    }
    if !samples.is_empty() {
        out.push(begin..samples.len());
    }
    out
}

/// The sample for the hover flags at pointer time `t`: the nearest sample in the window,
/// or `None` when `t` lies inside a gap or no sample is visible.
pub fn hover_sample(
    samples: &[RunSample],
    gaps: &[Gap],
    window: TimeWindow,
    t: Duration,
) -> Option<usize> {
    let in_gap = gaps
        .iter()
        .any(|g| g.start < t && g.end.is_none_or(|end| t < end));
    if in_gap {
        return None;
    }
    let after = samples.partition_point(|s| s.elapsed < t);
    [after.checked_sub(1), Some(after)]
        .into_iter()
        .flatten()
        .filter(|&i| i < samples.len() && window.contains(samples[i].elapsed))
        .min_by_key(|&i| samples[i].elapsed.abs_diff(t))
}

/// What the plot shows.
#[derive(Debug, Clone, Copy)]
pub struct PlotData<'a> {
    pub samples: &'a [RunSample],
    pub gaps: &'a [Gap],
    pub equilibrium: Option<Equilibrium>,
    pub window: TimeWindow,
}

const LEFT: f32 = 96.0;
const RIGHT: f32 = 96.0;
const TOP: f32 = 16.0;
const BOTTOM: f32 = 66.0;
const GRID: Color32 = Color32::from_rgb(0xe6, 0xe3, 0xdc);
const LABEL_SIZE: f32 = 16.0;

/// Draws the plot into the available rectangle and handles hover.
/// Returns the response of the whole area and the plot rectangle inside the axes.
pub fn draw(ui: &mut Ui, data: PlotData<'_>) -> (Response, Rect) {
    let (outer, response) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let plot = Rect::from_min_max(
        outer.min + Vec2::new(LEFT, TOP),
        outer.max - Vec2::new(RIGHT, BOTTOM),
    );
    if plot.width() <= 1.0 || plot.height() <= 1.0 {
        return (response, plot);
    }
    let painter = ui.painter_at(outer);
    let (aw_axis, t_axis) = value_axes(data.samples);
    let time = time_axis(data.window);
    let label_font = FontId::proportional(LABEL_SIZE);
    let x = |minutes: f64| time.map(minutes, plot.left(), plot.right());
    let y_aw = |v: f64| aw_axis.map(v, plot.bottom(), plot.top());
    let y_t = |v: f64| t_axis.map(v, plot.bottom(), plot.top());

    // Gridlines at the major ticks: horizontal from the Aw axis, vertical from time.
    for tick in aw_axis.ticks() {
        painter.hline(plot.x_range(), y_aw(tick), Stroke::new(1.0, GRID));
    }
    for tick in time_ticks(&time) {
        painter.vline(x(tick), plot.y_range(), Stroke::new(1.0, GRID));
    }

    // Axes and tick labels.
    let axis_stroke = |c| Stroke::new(1.5, c);
    painter.vline(plot.left(), plot.y_range(), axis_stroke(style::RED));
    painter.vline(plot.right(), plot.y_range(), axis_stroke(style::BLUE));
    painter.hline(plot.x_range(), plot.bottom(), axis_stroke(style::TEXT));
    for tick in aw_axis.ticks() {
        let y = y_aw(tick);
        painter.hline(plot.left() - 6.0..=plot.left(), y, axis_stroke(style::RED));
        painter.text(
            Pos2::new(plot.left() - 10.0, y),
            Align2::RIGHT_CENTER,
            aw_axis.label(tick),
            label_font.clone(),
            style::RED,
        );
    }
    for tick in t_axis.ticks() {
        let y = y_t(tick);
        painter.hline(
            plot.right()..=plot.right() + 6.0,
            y,
            axis_stroke(style::BLUE),
        );
        painter.text(
            Pos2::new(plot.right() + 10.0, y),
            Align2::LEFT_CENTER,
            t_axis.label(tick),
            label_font.clone(),
            style::BLUE,
        );
    }
    for tick in time_ticks(&time) {
        let x = x(tick);
        painter.vline(
            x,
            plot.bottom()..=plot.bottom() + 6.0,
            axis_stroke(style::TEXT),
        );
        painter.text(
            Pos2::new(x, plot.bottom() + 13.0),
            Align2::CENTER_TOP,
            time.label(tick),
            label_font.clone(),
            style::TEXT,
        );
    }
    painter.text(
        Pos2::new(plot.center().x, outer.bottom() - 4.0),
        Align2::CENTER_BOTTOM,
        "Time (min)",
        style::body(),
        style::TEXT,
    );
    painter.text(
        Pos2::new(outer.left() + 2.0, plot.center().y),
        Align2::LEFT_CENTER,
        "Aw",
        style::body(),
        style::RED,
    );
    painter.text(
        Pos2::new(outer.right() - 2.0, plot.center().y),
        Align2::RIGHT_CENTER,
        "°C",
        style::body(),
        style::BLUE,
    );

    // Curves, clipped to the plot rectangle and broken at gaps.
    let clipped = painter.with_clip_rect(plot.expand(1.0));
    let visible = visible_range(data.samples, data.window);
    for segment in segments(data.samples, data.gaps) {
        let range = segment.start.max(visible.start)..segment.end.min(visible.end);
        if range.is_empty() {
            continue;
        }
        let points = |f: &dyn Fn(&RunSample) -> f32| -> Vec<Pos2> {
            data.samples[range.clone()]
                .iter()
                .map(|s| Pos2::new(x(minutes(s.elapsed)), f(s)))
                .collect()
        };
        let aw = points(&|s| y_aw(s.reading.aw.to_f64()));
        let t = points(&|s| y_t(s.reading.temperature_c.to_f64()));
        for (line, color) in [(t, style::BLUE), (aw, style::RED)] {
            if line.len() == 1 {
                clipped.circle_filled(line[0], 2.0, color);
            } else {
                clipped.add(Shape::line(line, Stroke::new(2.0, color)));
            }
        }
    }

    if let Some(marker) = data.equilibrium.filter(|e| data.window.contains(e.elapsed)) {
        let mx = x(minutes(marker.elapsed));
        clipped.extend(Shape::dashed_line(
            &[Pos2::new(mx, plot.top()), Pos2::new(mx, plot.bottom())],
            Stroke::new(1.2, style::TEXT),
            6.0,
            5.0,
        ));
    }

    if let Some(pointer) = response.hover_pos().filter(|p| plot.contains(*p)) {
        let fraction = f64::from((pointer.x - plot.left()) / plot.width());
        let pointer_minutes = time.min + (time.max - time.min) * fraction;
        let t = Duration::from_secs_f64((pointer_minutes * 60.0).max(0.0));
        if let Some(index) = hover_sample(data.samples, data.gaps, data.window, t) {
            let sample = &data.samples[index];
            let sx = x(minutes(sample.elapsed));
            let aw_point = Pos2::new(sx, y_aw(sample.reading.aw.to_f64()));
            let t_point = Pos2::new(sx, y_t(sample.reading.temperature_c.to_f64()));
            painter.vline(
                sx,
                plot.y_range(),
                Stroke::new(1.0, style::MUTED.gamma_multiply(0.6)),
            );
            flags(
                &painter,
                plot,
                [
                    (aw_point, sample.reading.aw.to_string(), style::RED),
                    (
                        t_point,
                        format!("{} °C", sample.reading.temperature_c),
                        style::BLUE,
                    ),
                ],
            );
            let label = elapsed_text(sample.elapsed);
            let galley = painter.layout_no_wrap(label, label_font, Color32::WHITE);
            let size = galley.size() + Vec2::new(12.0, 6.0);
            // `max` last: a plot narrower than the label must not panic, as `clamp` would.
            let left = (sx - size.x / 2.0)
                .min(plot.right() - size.x)
                .max(plot.left());
            let rect = Rect::from_min_size(Pos2::new(left, plot.bottom() + 6.0), size);
            painter.rect_filled(rect, 4.0, style::TEXT);
            painter.galley(rect.min + Vec2::new(6.0, 3.0), galley, Color32::WHITE);
        }
    }
    (response, plot)
}

/// Indices of the samples in the window plus one neighbour on each side, so lines
/// reach the plot edges.
fn visible_range(samples: &[RunSample], window: TimeWindow) -> Range<usize> {
    let first = samples.partition_point(|s| s.elapsed < window.start);
    let last = samples.partition_point(|s| s.elapsed <= window.end);
    first.saturating_sub(1)..(last + 1).min(samples.len())
}

/// Draws one flag per point, beside its point, kept inside `plot` and apart from each other.
fn flags(painter: &egui::Painter, plot: Rect, items: [(Pos2, String, Color32); 2]) {
    let font = FontId::proportional(LABEL_SIZE);
    let mut placed: Vec<(Pos2, Rect, std::sync::Arc<egui::Galley>, Color32)> = Vec::new();
    for (point, text, color) in items {
        let galley = painter.layout_no_wrap(text, font.clone(), Color32::WHITE);
        let size = galley.size() + Vec2::new(14.0, 8.0);
        let right_side = point.x + 10.0 + size.x <= plot.right();
        let left = if right_side {
            point.x + 10.0
        } else {
            point.x - 10.0 - size.x
        };
        let top = (point.y - size.y / 2.0)
            .min(plot.bottom() - size.y)
            .max(plot.top());
        placed.push((
            point,
            Rect::from_min_size(Pos2::new(left, top), size),
            galley,
            color,
        ));
    }
    let (a, b) = placed.split_at_mut(1);
    let (ra, rb) = (&mut a[0].1, &mut b[0].1);
    if ra.intersects(*rb) {
        let overlap = ra.bottom().min(rb.bottom()) - ra.top().max(rb.top()) + 4.0;
        let (upper, lower) = if ra.center().y <= rb.center().y {
            (ra, rb)
        } else {
            (rb, ra)
        };
        *upper = upper.translate(Vec2::new(0.0, -overlap / 2.0));
        *lower = lower.translate(Vec2::new(0.0, overlap / 2.0));
        let shift_down = (plot.top() - upper.top()).max(0.0);
        let shift_up = (lower.bottom() - plot.bottom()).max(0.0);
        *upper = upper.translate(Vec2::new(0.0, shift_down - shift_up));
        *lower = lower.translate(Vec2::new(0.0, shift_down - shift_up));
    }
    for (point, rect, galley, color) in placed {
        painter.circle(point, 4.5, Color32::WHITE, Stroke::new(2.0, color));
        let edge = if rect.left() > point.x {
            rect.left()
        } else {
            rect.right()
        };
        painter.line_segment(
            [point, Pos2::new(edge, rect.center().y)],
            Stroke::new(1.0, color),
        );
        painter.rect_filled(rect, 4.0, color);
        painter.galley(rect.min + Vec2::new(7.0, 4.0), galley, Color32::WHITE);
    }
}
