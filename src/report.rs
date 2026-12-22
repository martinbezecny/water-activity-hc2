//! Report selection: the click-time snapshot, the two candidate readings and the choice.
//!
//! The PDF renderer (`pdf`) consumes a [`ReportSelection`]. Nothing here depends on egui.

use std::time::Duration;

use crate::display::{
    AW_SCREEN_DIGITS, TEMPERATURE_SCREEN_DIGITS, aw_text, elapsed_text, temperature_text,
};
use crate::measurement::RunSnapshot;
use crate::protocol::Decimal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    AtEquilibrium,
    /// The last reading of a live run at the report click.
    AtReportRequest,
    /// The last reading of a saved or opened run in review.
    AtEndOfRun,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::AtEquilibrium => "At equilibrium",
            Source::AtReportRequest => "At report request",
            Source::AtEndOfRun => "At end of run",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The report uses the reading at equilibrium.
    EquilibriumReached,
    /// The run reached equilibrium, but the report uses a later reading, which can be
    /// far from equilibrium.
    LaterReading {
        equilibrium: Duration,
        reading: Duration,
    },
    EquilibriumNotReached,
}

impl Outcome {
    pub fn text(self) -> String {
        match self {
            Outcome::EquilibriumReached => "Equilibrium reached".to_owned(),
            Outcome::LaterReading {
                equilibrium,
                reading,
            } => format!(
                "Equilibrium reached at {}, reading taken at {}",
                elapsed_text(equilibrium),
                elapsed_text(reading)
            ),
            Outcome::EquilibriumNotReached => "Equilibrium not reached".to_owned(),
        }
    }
}

/// One complete reading pair. Aw and temperature always come from the same sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub source: Source,
    /// Index into the snapshot's samples.
    pub index: usize,
    pub elapsed: Duration,
    pub aw: Decimal,
    pub temperature_c: Decimal,
}

impl Candidate {
    /// Same values at the recorded precision after unit normalization (0.750 = 0.7500).
    pub fn same_values(&self, other: &Candidate) -> bool {
        self.aw == other.aw && self.temperature_c == other.temperature_c
    }
}

/// What the report uses.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportSelection {
    /// The full recording through the report click, frozen.
    pub snapshot: RunSnapshot,
    pub reading: Candidate,
    pub outcome: Outcome,
}

/// The candidates for one PDF report click, frozen at that click.
#[derive(Debug, Clone, PartialEq)]
pub enum ReportPlan {
    /// No choice needed: equal pairs, or no equilibrium.
    Direct(ReportSelection),
    /// The pairs differ in at least one channel: the operator chooses in the dialog.
    Choose {
        snapshot: RunSnapshot,
        equilibrium: Candidate,
        current: Candidate,
    },
}

fn candidate(snapshot: &RunSnapshot, index: usize, source: Source) -> Candidate {
    let sample = &snapshot.samples[index];
    Candidate {
        source,
        index,
        elapsed: sample.elapsed,
        aw: sample.reading.aw,
        temperature_c: sample.reading.temperature_c,
    }
}

/// Plans the report for a snapshot of a live run taken at the click. `None` without a
/// valid reading.
///
/// Equal pairs use the equilibrium reading (engineering default). Without equilibrium
/// the latest pair is used and the outcome is "Equilibrium not reached".
pub fn plan(snapshot: RunSnapshot) -> Option<ReportPlan> {
    plan_with(snapshot, Source::AtReportRequest)
}

/// [`plan`] for a run in review: the latest pair is the end of the run.
pub fn plan_review(snapshot: RunSnapshot) -> Option<ReportPlan> {
    plan_with(snapshot, Source::AtEndOfRun)
}

fn plan_with(snapshot: RunSnapshot, latest: Source) -> Option<ReportPlan> {
    let last = snapshot.samples.len().checked_sub(1)?;
    let current = candidate(&snapshot, last, latest);
    let Some(marker) = snapshot.first_equilibrium else {
        return Some(ReportPlan::Direct(ReportSelection {
            snapshot,
            reading: current,
            outcome: Outcome::EquilibriumNotReached,
        }));
    };
    let equilibrium = candidate(&snapshot, marker.index, Source::AtEquilibrium);
    if equilibrium.same_values(&current) {
        return Some(ReportPlan::Direct(ReportSelection {
            snapshot,
            reading: equilibrium,
            outcome: Outcome::EquilibriumReached,
        }));
    }
    Some(ReportPlan::Choose {
        snapshot,
        equilibrium,
        current,
    })
}

/// The confirmed choice from the dialog.
pub fn choose(snapshot: RunSnapshot, chosen: Candidate) -> ReportSelection {
    let outcome = match (snapshot.first_equilibrium, chosen.source) {
        (None, _) => Outcome::EquilibriumNotReached,
        (Some(_), Source::AtEquilibrium) => Outcome::EquilibriumReached,
        (Some(marker), Source::AtReportRequest | Source::AtEndOfRun) => Outcome::LaterReading {
            equilibrium: marker.elapsed,
            reading: chosen.elapsed,
        },
    };
    ReportSelection {
        snapshot,
        reading: chosen,
        outcome,
    }
}

/// Texts for the two dialog rows. A channel uses the screen digits unless they would
/// show two different values as equal; then both rows show the larger recorded number
/// of digits of the two.
pub fn row_texts(a: &Candidate, b: &Candidate) -> [(String, String); 2] {
    let aw_same_on_screen = aw_text(a.aw) == aw_text(b.aw);
    let t_same_on_screen = temperature_text(a.temperature_c) == temperature_text(b.temperature_c);
    let aw = |c: &Candidate| {
        if aw_same_on_screen && a.aw != b.aw {
            c.aw.fixed(a.aw.scale().max(b.aw.scale()).max(AW_SCREEN_DIGITS))
                .to_string()
        } else {
            aw_text(c.aw)
        }
    };
    let temperature = |c: &Candidate| {
        if t_same_on_screen && a.temperature_c != b.temperature_c {
            let digits = a
                .temperature_c
                .scale()
                .max(b.temperature_c.scale())
                .max(TEMPERATURE_SCREEN_DIGITS);
            format!("{} °C", c.temperature_c.fixed(digits))
        } else {
            temperature_text(c.temperature_c)
        }
    };
    [(aw(a), temperature(a)), (aw(b), temperature(b))]
}
