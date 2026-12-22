//! PDF report: document structure, text, page size, and export from live naming and review.
//!
//! Readings come from the captured reply with synthetic values and times. The poppler
//! checks run when `pdfinfo`, `pdftotext` and `pdftoppm` are installed and are skipped
//! with a message otherwise.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use water_activity::app::WaterActivityApp;
use water_activity::device::{LinkStatus, Sample, Update};
use water_activity::dialogs::{DialogAnswer, DialogRequest, FileDialogs};
use water_activity::measurement::{Phase, Run};
use water_activity::pdf;
use water_activity::protocol::{Decimal, decode_frame};
use water_activity::report::{ReportPlan, ReportSelection, Source, choose, plan};
use water_activity::storage;

const REPLY: &[u8] = include_bytes!("fixtures/hc2-aw-usb/reply-addressed-1.bin");
const LONG_NAME: &str = "Jablečná šťáva – vzorek č. 014, šarže ŘŽ-2026/12, opakované měření po kalibraci solí NaCl a KCl při 25 °C";

/// A run of `minutes` at 1 Hz approaching 0.748 Aw and 23.1 °C, with a 30 s unplug at 15 min.
fn run(minutes: u64) -> (Run, Instant) {
    let start = Instant::now();
    let now = start + Duration::from_secs(minutes * 60);
    let wall = DateTime::parse_from_rfc3339("2026-12-07T13:00:00+01:00").unwrap();
    let mut run = Run::start(start, wall, Duration::from_secs(1));
    for second in 0..=minutes * 60 {
        if (900..=930).contains(&second) {
            if second == 900 {
                run.record(&Update::Status(LinkStatus::Lost {
                    at: start + Duration::from_secs(second),
                    path: "/dev/ttyUSB0".to_owned(),
                    error: "I/O error".to_owned(),
                }))
                .unwrap();
            }
            continue;
        }
        let t = second as f64 / 60.0;
        let aw = format!("{:.4}", 0.748 - 0.103 * (-t / 5.0).exp());
        let temperature = format!("{:.2}", 23.1 + 0.5 * (-t / 8.0).exp());
        let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
        reading.aw = Decimal::parse(&aw).unwrap();
        reading.humidity_raw.value = aw;
        reading.temperature_c = Decimal::parse(&temperature).unwrap();
        run.record(&Update::Sample(Sample {
            at: start + Duration::from_secs(second),
            reading,
        }))
        .unwrap();
    }
    (run, now)
}

fn selection(minutes: u64, name: &str, source: Source) -> ReportSelection {
    let (run, now) = run(minutes);
    match plan(run.snapshot(name, now)).unwrap() {
        ReportPlan::Direct(selection) => selection,
        ReportPlan::Choose {
            snapshot,
            equilibrium,
            current,
        } => choose(
            snapshot,
            if source == Source::AtEquilibrium {
                equilibrium
            } else {
                current
            },
        ),
    }
}

fn generated() -> DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339("2026-12-07T14:30:00+01:00").unwrap()
}

/// A temporary directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("water-activity-pdf-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tool(name: &str) -> bool {
    let found = Command::new(name).arg("-v").output().is_ok();
    if !found {
        eprintln!("skipped: {name} is not installed");
    }
    found
}

fn run_tool(name: &str, args: &[&str]) -> String {
    let output = Command::new(name).args(args).output().unwrap();
    assert!(output.status.success(), "{name} {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// The text of a PDF. Without `-enc`, pdftotext on the Windows CI runner writes Latin-1.
fn pdf_text(file: &str) -> String {
    run_tool("pdftotext", &["-enc", "UTF-8", file, "-"])
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn the_document_is_one_a4_page_with_embedded_font_subsets() {
    let bytes = pdf::render(
        &selection(50, "Sample 014", Source::AtReportRequest),
        generated(),
    );
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(contains(&bytes, b"/MediaBox [0 0 595.276 841.89]"));
    assert!(contains(&bytes, b"/Count 1"));
    assert_eq!(bytes.windows(10).filter(|w| w == b"/FontFile2").count(), 2);
    assert_eq!(bytes.windows(10).filter(|w| w == b"/ToUnicode").count(), 2);
    assert!(contains(&bytes, b"/BaseFont /WAAAAA+NotoSans-Regular"));
    // Subsets keep the file small: the two full fonts are about 1.2 MB.
    assert!(bytes.len() < 150_000, "{} bytes", bytes.len());
}

#[test]
fn poppler_reads_page_size_text_and_renders_the_page() {
    if !(tool("pdfinfo") && tool("pdftotext") && tool("pdftoppm")) {
        return;
    }
    let dir = TempDir::new("poppler");
    let path = dir.join("report.pdf");
    let selected = selection(50, LONG_NAME, Source::AtReportRequest);
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let file = path.to_str().unwrap();

    let info = run_tool("pdfinfo", &[file]);
    assert!(info.contains("Pages:           1"), "{info}");
    assert!(info.contains("595.276 x 841.89 pts (A4)"), "{info}");
    let text = pdf_text(file);
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for expected in [
        LONG_NAME,
        "0.748",
        "23.1 °C",
        "Equilibrium reached",
        "Reading used: at report request, 50:00 elapsed.",
        "Recorded values: 0.7480 Aw, 23.10 °C.",
        "HC2-AW-USB, serial 0061823244",
        "2026-12-07 13:00:00 +01:00",
        "linear-drift-trial-1",
        "0.0001 Aw/min",
        "0.5 °C/min",
        "Time (min)",
        "Generated 2026-12-07 14:30 +01:00",
    ] {
        assert!(flat.contains(expected), "{expected:?} not in {flat:?}");
    }

    run_tool(
        "pdftoppm",
        &["-r", "72", "-png", file, dir.join("page").to_str().unwrap()],
    );
    let png = std::fs::read(dir.join("page-1.png")).unwrap();
    let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert_eq!((width, height), (596, 842));
}

#[test]
fn an_early_stop_is_labelled_in_the_pdf() {
    if !tool("pdftotext") {
        return;
    }
    let dir = TempDir::new("early");
    let path = dir.join("early.pdf");
    let selected = selection(4, "Early", Source::AtReportRequest);
    assert_eq!(
        selected.outcome,
        water_activity::report::Outcome::EquilibriumNotReached
    );
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // The result line and the first-equilibrium row each say it. The Windows pdftotext
    // prints all labels of the detail table before the values, so the label and its value
    // are not checked as one string.
    assert!(flat.contains("Equilibrium not reached"), "{flat}");
    assert!(flat.contains("First equilibrium"), "{flat}");
    assert_eq!(flat.matches("not reached").count(), 2, "{flat}");
}

#[test]
fn the_report_prints_the_saved_criteria_without_rounding() {
    if !tool("pdftotext") {
        eprintln!("skipped: pdftotext is not installed");
        return;
    }
    let mut file: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/run-v1/completed.json")).unwrap();
    file["method"]["hold_ms"] = serde_json::json!(1000);
    file["method"]["window_ms"] = serde_json::json!(90_000);
    file["method"]["expected_interval_ms"] = serde_json::json!(5000);
    let saved = storage::from_json(&file.to_string()).unwrap();
    let selected = match plan(saved).unwrap() {
        ReportPlan::Direct(selection) => selection,
        ReportPlan::Choose {
            snapshot, current, ..
        } => choose(snapshot, current),
    };
    let dir = TempDir::new("criteria");
    let path = dir.join("criteria.pdf");
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("over 90 s with a 1 s hold"), "{flat}");
    assert!(
        flat.contains("more than 15 s (3 expected intervals of 5 s)"),
        "{flat}"
    );

    // The defaults.
    let path = dir.join("defaults.pdf");
    let selected = selection(10, "Defaults", Source::AtReportRequest);
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("over 5 min with a 2 min hold"), "{flat}");
    assert!(
        flat.contains("more than 3 s (3 expected intervals of 1 s)"),
        "{flat}"
    );
}

#[test]
fn the_equilibrium_choice_is_printed_with_its_time() {
    if !tool("pdftotext") {
        return;
    }
    let dir = TempDir::new("choice");
    let path = dir.join("choice.pdf");
    let selected = selection(50, "Choice", Source::AtEquilibrium);
    assert_eq!(selected.reading.source, Source::AtEquilibrium);
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let expected = format!(
        "Reading used: at equilibrium, {} elapsed.",
        water_activity::display::elapsed_text(selected.reading.elapsed)
    );
    assert!(flat.contains(&expected), "{expected} not in {flat}");
}

/// Answers each request with the next queued path (or a cancel) and records requests.
#[derive(Clone, Default)]
struct FakeDialogs {
    answers: Arc<Mutex<VecDeque<Option<PathBuf>>>>,
    requests: Arc<Mutex<Vec<DialogRequest>>>,
}

impl FileDialogs for FakeDialogs {
    fn request(&self, request: DialogRequest) -> mpsc::Receiver<DialogAnswer> {
        self.requests.lock().unwrap().push(request);
        let (sender, receiver) = mpsc::channel();
        let answer = self.answers.lock().unwrap().pop_front().flatten();
        sender.send(answer.into()).unwrap();
        receiver
    }
}

/// A naming app with 10 constant minutes, so equilibrium is reached and pairs are equal.
fn naming_app(dialogs: &FakeDialogs) -> (WaterActivityApp, Instant) {
    let mut app = WaterActivityApp::new();
    app.set_dialogs(Box::new(dialogs.clone()));
    app.apply(Update::Status(LinkStatus::Open {
        path: "/dev/ttyUSB0".to_owned(),
    }));
    let start = Instant::now();
    let now = start + Duration::from_secs(600);
    app.advance_clock(now - start);
    app.start_run(Run::start(
        start,
        Local::now().fixed_offset(),
        Duration::from_secs(1),
    ))
    .unwrap();
    for s in 0..600 {
        let mut reading = decode_frame(&REPLY[..REPLY.len() - 1]).unwrap();
        reading.aw = Decimal::parse("0.7530").unwrap();
        reading.humidity_raw.value = "0.7530".to_owned();
        app.apply(Update::Sample(Sample {
            at: start + Duration::from_secs(s),
            reading,
        }));
    }
    app.complete_measurement().unwrap();
    app.session_mut().set_name("Sample 014").unwrap();
    (app, now)
}

fn is_pdf(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.starts_with(b"%PDF-"))
}

#[test]
fn pdf_export_from_live_naming_writes_only_the_pdf_and_keeps_the_run() {
    let dir = TempDir::new("live");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs
        .answers
        .lock()
        .unwrap()
        .push_back(Some(dir.join("Sample 014.pdf")));
    app.request_report(now).unwrap();
    assert!(app.report_dialog().is_none(), "equal pairs skip the dialog");
    app.poll_file_dialog();

    assert_eq!(dir.entries(), ["Sample 014.pdf"]);
    assert!(is_pdf(&dir.join("Sample 014.pdf")));
    assert_eq!(
        dialogs.requests.lock().unwrap()[0],
        DialogRequest::SavePdf {
            file_name: "Sample 014.pdf".to_owned(),
            directory: None,
        }
    );
    // PDF export does not save JSON and does not end the live run.
    assert_eq!(app.session().phase(), Phase::Naming);
    assert!(
        app.notice()
            .unwrap()
            .text
            .starts_with("PDF saved as Sample 014.pdf")
    );
    assert_eq!(
        app.notice().unwrap().file.as_deref(),
        Some(dir.join("Sample 014.pdf").as_path())
    );
}

#[test]
fn pdf_export_from_a_reopened_file() {
    let dir = TempDir::new("reopened");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    {
        let mut answers = dialogs.answers.lock().unwrap();
        answers.push_back(Some(dir.join("run.json")));
        answers.push_back(Some(dir.join("run")));
    }
    app.save_measurement(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(app.session().phase(), Phase::Review);

    let mut reopened = WaterActivityApp::new();
    let dialogs = FakeDialogs::default();
    reopened.set_dialogs(Box::new(dialogs.clone()));
    {
        let mut answers = dialogs.answers.lock().unwrap();
        answers.push_back(Some(dir.join("run.json")));
        answers.push_back(Some(dir.join("run")));
    }
    reopened.open_json().unwrap();
    reopened.poll_file_dialog();
    reopened.request_report(Instant::now()).unwrap();
    reopened.poll_file_dialog();
    // A missing extension becomes .pdf.
    assert_eq!(dir.entries(), ["run.json", "run.pdf"]);
    assert!(is_pdf(&dir.join("run.pdf")));
    let selection = reopened.last_report().unwrap();
    assert_eq!(selection.samples, 600);
}

#[test]
fn a_canceled_or_failed_pdf_save_changes_nothing() {
    let dir = TempDir::new("cancel");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    {
        let mut answers = dialogs.answers.lock().unwrap();
        answers.push_back(None);
        answers.push_back(Some(dir.join("missing").join("x.pdf")));
    }
    app.request_report(now).unwrap();
    app.poll_file_dialog();
    assert!(dir.entries().is_empty());
    assert!(app.notice().is_none());

    app.request_report(now).unwrap();
    app.poll_file_dialog();
    assert!(dir.entries().is_empty());
    assert!(app.notice().unwrap().error);
    assert_eq!(app.session().phase(), Phase::Naming);
    assert_eq!(app.session().name(), Some("Sample 014"));
}

#[test]
fn a_name_with_a_dot_gets_the_pdf_extension() {
    let dir = TempDir::new("dotted-pdf");
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs
        .answers
        .lock()
        .unwrap()
        .push_back(Some(dir.join("Batch 1.5")));
    app.request_report(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(dir.entries(), ["Batch 1.5.pdf"]);
    assert!(is_pdf(&dir.join("Batch 1.5.pdf")));
}

#[test]
fn an_added_pdf_extension_never_replaces_an_existing_file() {
    let dir = TempDir::new("added-pdf-extension");
    std::fs::write(dir.join("batch.pdf"), b"keep").unwrap();
    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    dialogs
        .answers
        .lock()
        .unwrap()
        .push_back(Some(dir.join("batch")));
    app.request_report(now).unwrap();
    app.poll_file_dialog();
    assert_eq!(std::fs::read(dir.join("batch.pdf")).unwrap(), b"keep");
    assert_eq!(dir.entries(), ["batch.pdf"]);
    let notice = app.notice().unwrap();
    assert!(notice.error);
    assert!(
        notice.text.contains("a file with this name exists"),
        "{}",
        notice.text
    );
    assert_eq!(app.session().phase(), Phase::Naming);
}

#[test]
fn characters_missing_from_the_font_are_refused_before_export() {
    let error = pdf::check(&selection(10, "茶葉 12", Source::AtReportRequest)).unwrap_err();
    assert_eq!(
        error,
        pdf::ReportError::UnsupportedCharacters(vec!['茶', '葉'])
    );
    assert!(error.to_string().contains("茶 葉"), "{error}");
    assert!(pdf::check(&selection(10, LONG_NAME, Source::AtReportRequest)).is_ok());

    let dialogs = FakeDialogs::default();
    let (mut app, now) = naming_app(&dialogs);
    app.session_mut().set_name("茶葉 12").unwrap();
    app.request_report(now).unwrap();
    assert!(dialogs.requests.lock().unwrap().is_empty());
    let notice = app.notice().unwrap();
    assert!(notice.error);
    assert!(notice.text.contains("茶 葉"), "{}", notice.text);
}

#[test]
fn characters_missing_from_the_font_in_file_fields_are_refused() {
    // An opened file can carry any text in the device name, serial and method.
    let mut selected = selection(10, "Sample 014", Source::AtReportRequest);
    selected.snapshot.device_name = Some("HC2 茶".to_owned());
    selected.snapshot.method_version = "trial 葉 茶".to_owned();
    assert_eq!(
        pdf::check(&selected),
        Err(pdf::ReportError::UnsupportedCharacters(vec!['茶', '葉']))
    );
    selected.snapshot.device_name = Some("HC2-AW-USB".to_owned());
    selected.snapshot.method_version = "linear-drift-trial-1".to_owned();
    selected.snapshot.probe_serial = Some("Ω-12".to_owned());
    assert!(pdf::check(&selected).is_ok());
}

#[test]
fn a_name_that_leaves_no_room_for_the_graph_is_refused() {
    // Wide letters: the longest accepted name wraps to several lines.
    let name = |words: usize| vec!["WWWWWWWWWW"; words].join(" ");
    let fits = |words| pdf::check(&selection(10, &name(words), Source::AtReportRequest)).is_ok();
    let mut words = 1;
    while fits(words + 1) {
        words += 1;
        assert!(words < 200, "every name fits");
    }
    assert!(words >= 12, "{words}");
    let error = pdf::check(&selection(10, &name(words + 1), Source::AtReportRequest));
    assert_eq!(error, Err(pdf::ReportError::NameTooLong));

    // A long text of the file is not reported as a long sample name.
    let mut selected = selection(10, "Sample 014", Source::AtReportRequest);
    selected.snapshot.method_version = name(200);
    let error = pdf::check(&selected).unwrap_err();
    assert_eq!(error, pdf::ReportError::DetailsTooLong);
    assert!(error.to_string().contains("method in the file"), "{error}");

    // The longest accepted name still has the graph.
    if !tool("pdftotext") {
        eprintln!("skipped: pdftotext is not installed");
        return;
    }
    let dir = TempDir::new("long-name");
    let path = dir.join("long.pdf");
    let selected = selection(10, &name(words), Source::AtReportRequest);
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    assert!(text.contains("Time (min)"), "{text}");
}

#[test]
fn write_atomic_keeps_the_destination_on_failure() {
    let dir = TempDir::new("atomic");
    std::fs::create_dir(dir.join("taken.pdf")).unwrap();
    assert!(storage::write_atomic(&dir.join("taken.pdf"), b"%PDF-").is_err());
    assert_eq!(dir.entries(), ["taken.pdf"]);
}

#[test]
fn a_changed_equilibrium_marker_is_printed_as_a_warning() {
    let mut selected = selection(50, "Sample 014", Source::AtEquilibrium);
    let recomputed = selected.snapshot.first_equilibrium;
    selected.snapshot.marker_check = water_activity::measurement::MarkerCheck::Differs(None);
    assert!(pdf::check(&selected).is_ok());
    if !tool("pdftotext") {
        eprintln!("skipped: pdftotext is not installed");
        return;
    }
    let dir = TempDir::new("marker-warning");
    let path = dir.join("warning.pdf");
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.split(' ').any(|word| word == "Check"), "{flat}");
    assert!(
        flat.contains(
            "Warning: the stored equilibrium does not agree with the samples, which give no equilibrium."
        ),
        "{flat}"
    );
    assert!(flat.contains("Time (min)"), "{flat}");

    selected.snapshot.marker_check = water_activity::measurement::MarkerCheck::Confirmed;
    assert!(recomputed.is_some());
    std::fs::write(&path, pdf::render(&selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    assert!(!text.contains("Warning"), "{text}");
}

/// The flat text of the report of `selected`, or `None` without `pdftotext`.
fn report_text(name: &str, selected: &ReportSelection) -> Option<String> {
    if !tool("pdftotext") {
        return None;
    }
    let dir = TempDir::new(name);
    let path = dir.join("report.pdf");
    std::fs::write(&path, pdf::render(selected, generated())).unwrap();
    let text = pdf_text(path.to_str().unwrap());
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[test]
fn a_later_reading_prints_both_times_in_the_result() {
    let selected = selection(50, "Later", Source::AtReportRequest);
    assert_eq!(selected.reading.source, Source::AtReportRequest);
    let first = selected.snapshot.first_equilibrium.unwrap().elapsed;
    if let Some(flat) = report_text("later", &selected) {
        let expected = format!(
            "Equilibrium reached at {}, reading taken at 50:00",
            water_activity::display::elapsed_text(first)
        );
        // The result is wrapped in its column, so other text can stand between the lines.
        for word in expected.split(' ') {
            assert!(flat.contains(word), "{word} not in {flat}");
        }
        assert!(flat.contains("taken at"), "{flat}");
    }
    let selected = selection(50, "Equilibrium", Source::AtEquilibrium);
    if let Some(flat) = report_text("at-equilibrium", &selected) {
        assert!(!flat.contains("taken at"), "{flat}");
    }
}

#[test]
fn an_unchecked_equilibrium_is_printed() {
    let mut selected = selection(50, "Sample 014", Source::AtEquilibrium);
    selected.snapshot.marker_check = water_activity::measurement::MarkerCheck::Unchecked;
    assert!(pdf::check(&selected).is_ok());
    if let Some(flat) = report_text("unchecked", &selected) {
        assert!(flat.contains("The equilibrium was not checked"), "{flat}");
    }
}

/// The largest values that the reader accepts must not stop the program.
#[test]
fn the_largest_accepted_method_values_can_be_printed() {
    let mut file: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/run-v1/completed.json")).unwrap();
    let day = 24 * 60 * 60 * 1000u64;
    for field in ["window_ms", "hold_ms", "expected_interval_ms"] {
        file["method"][field] = serde_json::json!(day);
    }
    file["method"]["gap_intervals"] = serde_json::json!(1000);
    file["elapsed_end_ms"] = serde_json::json!(3650 * day);
    let saved = storage::from_json(&file.to_string()).unwrap();
    let ReportPlan::Direct(selected) = plan(saved).unwrap() else {
        panic!("the last sample is the equilibrium sample");
    };
    pdf::check(&selected).unwrap();
    assert!(pdf::render(&selected, generated()).starts_with(b"%PDF-"));
}
