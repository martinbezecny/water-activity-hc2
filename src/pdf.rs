//! One-page A4 PDF report from a [`ReportSelection`].
//!
//! Text uses subsets of the bundled Noto Sans with a ToUnicode map, so the PDF shows °C
//! and diacritics and its text can be extracted. The chart is vector graphics drawn
//! with the axes, ticks and gap segments of `plot`.

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, FixedOffset};
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};

use crate::display::{aw_text, elapsed_text, temperature_text};
use crate::plot::{self, TimeWindow};
use crate::report::{Outcome, ReportSelection};

/// A4 in points.
pub const PAGE_WIDTH: f32 = 595.276;
pub const PAGE_HEIGHT: f32 = 841.89;
const MARGIN: f32 = 50.0;
/// Smallest height of the chart's plot area. A report with less room is refused.
const MIN_PLOT_HEIGHT: f32 = 160.0;

const REGULAR: &[u8] = include_bytes!("../assets/fonts/NotoSans-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../assets/fonts/NotoSans-Bold.ttf");

type Rgb = (f32, f32, f32);
const TEXT: Rgb = (0.114, 0.114, 0.106);
const MUTED: Rgb = (0.42, 0.416, 0.392);
const RED: Rgb = (0.855, 0.020, 0.067);
const BLUE: Rgb = (0.145, 0.388, 0.667);
const GRID: Rgb = (0.86, 0.85, 0.83);

/// A font in use: the glyphs drawn so far and their widths.
struct Font {
    data: &'static [u8],
    face: ttf_parser::Face<'static>,
    remapper: subsetter::GlyphRemapper,
    /// New glyph ID to (character, advance in 1/1000 em).
    used: BTreeMap<u16, (char, f32)>,
    /// Characters drawn so far that the font has no glyph for, in order of use.
    missing: Vec<char>,
}

impl Font {
    fn new(data: &'static [u8]) -> Self {
        Self {
            data,
            face: ttf_parser::Face::parse(data, 0).expect("bundled font parses"),
            remapper: subsetter::GlyphRemapper::new(),
            used: BTreeMap::new(),
            missing: Vec::new(),
        }
    }

    fn per_mille(&self, units: f32) -> f32 {
        units * 1000.0 / f32::from(self.face.units_per_em())
    }

    fn advance(&self, c: char) -> f32 {
        let glyph = self.face.glyph_index(c).unwrap_or(ttf_parser::GlyphId(0));
        self.per_mille(f32::from(self.face.glyph_hor_advance(glyph).unwrap_or(0)))
    }

    /// Width of `text` at `size` points.
    fn width(&self, text: &str, size: f32) -> f32 {
        text.chars().map(|c| self.advance(c)).sum::<f32>() * size / 1000.0
    }

    /// Two-byte glyph codes for `text`, registering each glyph for the subset.
    fn encode(&mut self, text: &str) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(text.len() * 2);
        for c in text.chars() {
            let old = match self.face.glyph_index(c) {
                Some(glyph) => glyph.0,
                None => {
                    if !self.missing.contains(&c) {
                        self.missing.push(c);
                    }
                    0
                }
            };
            let new = self.remapper.remap(old);
            let advance = self.advance(c);
            self.used.entry(new).or_insert((c, advance));
            bytes.extend_from_slice(&new.to_be_bytes());
        }
        bytes
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    Regular,
    Bold,
}

struct Page {
    content: Content,
    regular: Font,
    bold: Font,
}

impl Page {
    fn font(&mut self, weight: Weight) -> &mut Font {
        match weight {
            Weight::Regular => &mut self.regular,
            Weight::Bold => &mut self.bold,
        }
    }

    fn width(&mut self, text: &str, size: f32, weight: Weight) -> f32 {
        self.font(weight).width(text, size)
    }

    /// Draws `text` with its baseline starting at (`x`, `y`), measured from the top.
    fn text(&mut self, x: f32, y: f32, text: &str, size: f32, weight: Weight, color: Rgb) {
        let bytes = self.font(weight).encode(text);
        let name = match weight {
            Weight::Regular => Name(b"F1"),
            Weight::Bold => Name(b"F2"),
        };
        self.content.set_fill_rgb(color.0, color.1, color.2);
        self.content.begin_text();
        self.content.set_font(name, size);
        self.content
            .set_text_matrix([1.0, 0.0, 0.0, 1.0, x, PAGE_HEIGHT - y]);
        self.content.show(Str(&bytes));
        self.content.end_text();
    }

    fn text_right(
        &mut self,
        right: f32,
        y: f32,
        text: &str,
        size: f32,
        weight: Weight,
        color: Rgb,
    ) {
        let width = self.width(text, size, weight);
        self.text(right - width, y, text, size, weight, color);
    }

    fn text_centre(
        &mut self,
        centre: f32,
        y: f32,
        text: &str,
        size: f32,
        weight: Weight,
        color: Rgb,
    ) {
        let width = self.width(text, size, weight);
        self.text(centre - width / 2.0, y, text, size, weight, color);
    }

    fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Rgb) {
        self.content.set_stroke_rgb(color.0, color.1, color.2);
        self.content.set_line_width(width);
        self.content.move_to(from.0, PAGE_HEIGHT - from.1);
        self.content.line_to(to.0, PAGE_HEIGHT - to.1);
        self.content.stroke();
    }

    fn polyline(&mut self, points: &[(f32, f32)], width: f32, color: Rgb) {
        let Some((first, rest)) = points.split_first() else {
            return;
        };
        self.content.set_stroke_rgb(color.0, color.1, color.2);
        self.content.set_line_width(width);
        self.content.move_to(first.0, PAGE_HEIGHT - first.1);
        for p in rest {
            self.content.line_to(p.0, PAGE_HEIGHT - p.1);
        }
        self.content.stroke();
    }

    fn rect_fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: Rgb) {
        self.content.set_fill_rgb(color.0, color.1, color.2);
        self.content.rect(x, PAGE_HEIGHT - y - h, w, h);
        self.content.fill_nonzero();
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, color: Rgb) {
        self.rect_fill(x - r, y - r, 2.0 * r, 2.0 * r, color);
    }

    /// Splits `text` into lines no wider than `width`, at spaces where possible.
    fn wrap(&mut self, text: &str, size: f32, weight: Weight, width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        for word in text.split(' ') {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if self.width(&candidate, size, weight) <= width || line.is_empty() {
                line = candidate;
            } else {
                lines.push(std::mem::take(&mut line));
                line = word.to_owned();
            }
            // A single word wider than the line is split by characters.
            while self.width(&line, size, weight) > width && line.chars().count() > 1 {
                let mut head = String::new();
                for c in line.chars() {
                    if self.width(&format!("{head}{c}"), size, weight) > width {
                        break;
                    }
                    head.push(c);
                }
                if head.is_empty() {
                    break;
                }
                line = line[head.len()..].to_owned();
                lines.push(head);
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
    }
}

/// Why a selection cannot be printed faithfully on the one-page report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportError {
    /// The report text (the sample name, or the device name, probe serial or method
    /// of an opened file) has characters that the embedded font cannot show.
    UnsupportedCharacters(Vec<char>),
    /// The wrapped sample name leaves too little room for the graph.
    NameTooLong,
    /// The device name, probe serial or method of an opened file leaves too little room
    /// for the graph, whatever the sample name is.
    DetailsTooLong,
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedCharacters(chars) => {
                let list: Vec<String> = chars.iter().map(char::to_string).collect();
                write!(
                    f,
                    "the PDF font cannot show these characters: {}",
                    list.join(" ")
                )
            }
            Self::NameTooLong => write!(
                f,
                "the sample name is too long for the one-page report with its graph"
            ),
            Self::DetailsTooLong => write!(
                f,
                "the device name, probe serial or method in the file is too long for the \
                 one-page report with its graph"
            ),
        }
    }
}

impl std::error::Error for ReportError {}

/// Checks that [`render`] can print `selection` with every character of its text
/// and with the graph.
pub fn check(selection: &ReportSelection) -> Result<(), ReportError> {
    let mut page = Page {
        content: Content::new(),
        regular: Font::new(REGULAR),
        bold: Font::new(BOLD),
    };
    let placeholder = DateTime::UNIX_EPOCH.fixed_offset();
    let graph = draw(&mut page, selection, placeholder);
    let mut missing = page.bold.missing;
    for c in page.regular.missing {
        if !missing.contains(&c) {
            missing.push(c);
        }
    }
    if !missing.is_empty() {
        Err(ReportError::UnsupportedCharacters(missing))
    } else if graph {
        Ok(())
    } else {
        let mut short = selection.clone();
        "-".clone_into(&mut short.snapshot.name);
        let mut page = Page {
            content: Content::new(),
            regular: Font::new(REGULAR),
            bold: Font::new(BOLD),
        };
        if draw(&mut page, &short, placeholder) {
            Err(ReportError::NameTooLong)
        } else {
            Err(ReportError::DetailsTooLong)
        }
    }
}

/// Renders the report. `generated` is the wall-clock time printed in the footer.
/// Use [`check`] first: without room for the graph, the page has no graph.
pub fn render(selection: &ReportSelection, generated: DateTime<FixedOffset>) -> Vec<u8> {
    let mut page = Page {
        content: Content::new(),
        regular: Font::new(REGULAR),
        bold: Font::new(BOLD),
    };
    draw(&mut page, selection, generated);
    finish(page, &selection.snapshot.name)
}

/// Draws the page. Returns `false` if the graph did not fit.
fn draw(page: &mut Page, selection: &ReportSelection, generated: DateTime<FixedOffset>) -> bool {
    let snapshot = &selection.snapshot;
    let reading = &selection.reading;
    let right = PAGE_WIDTH - MARGIN;
    let width = right - MARGIN;

    // Header.
    page.rect_fill(MARGIN, 46.0, 4.0, 20.0, RED);
    page.text(
        MARGIN + 12.0,
        62.0,
        "Water Activity report",
        18.0,
        Weight::Bold,
        TEXT,
    );
    page.line((MARGIN, 78.0), (right, 78.0), 0.6, GRID);

    // Sample name, wrapped.
    let mut y = 104.0;
    page.text(MARGIN, y, "Sample", 10.0, Weight::Regular, MUTED);
    y += 22.0;
    for line in page.wrap(&snapshot.name, 18.0, Weight::Bold, width) {
        page.text(MARGIN, y, &line, 18.0, Weight::Bold, TEXT);
        y += 23.0;
    }

    // Result: the selected pair, its source and time, and the outcome.
    y += 14.0;
    let column = width / 3.0;
    page.text(MARGIN, y, "Aw", 10.0, Weight::Regular, MUTED);
    page.text(
        MARGIN + column,
        y,
        "Temperature",
        10.0,
        Weight::Regular,
        MUTED,
    );
    page.text(
        MARGIN + 2.0 * column,
        y,
        "Result",
        10.0,
        Weight::Regular,
        MUTED,
    );
    y += 34.0;
    page.text(MARGIN, y, &aw_text(reading.aw), 32.0, Weight::Bold, RED);
    page.text(
        MARGIN + column,
        y,
        &temperature_text(reading.temperature_c),
        32.0,
        Weight::Bold,
        BLUE,
    );
    let outcome_color = match selection.outcome {
        Outcome::EquilibriumReached | Outcome::LaterReading { .. } => TEXT,
        Outcome::EquilibriumNotReached => RED,
    };
    let outcome = selection.outcome.text();
    let lines = page.wrap(&outcome, 15.0, Weight::Bold, column);
    let mut oy = y - 14.0;
    for line in lines {
        page.text(
            MARGIN + 2.0 * column,
            oy,
            &line,
            15.0,
            Weight::Bold,
            outcome_color,
        );
        oy += 18.0;
    }
    y = (y + 22.0).max(oy + 4.0);
    let source = format!(
        "Reading used: {}, {} elapsed. Recorded values: {} Aw, {} °C.",
        reading.source.label().to_lowercase(),
        elapsed_text(reading.elapsed),
        reading.aw,
        reading.temperature_c
    );
    for line in page.wrap(&source, 10.0, Weight::Regular, width) {
        page.text(MARGIN, y, &line, 10.0, Weight::Regular, TEXT);
        y += 14.0;
    }

    // Details.
    y += 12.0;
    page.line((MARGIN, y - 10.0), (right, y - 10.0), 0.6, GRID);
    let criteria = &snapshot.criteria;
    let equilibrium = snapshot
        .first_equilibrium
        .map_or("not reached".to_owned(), |e| {
            format!("at {}", elapsed_text(e.elapsed))
        });
    let probe = match (&snapshot.device_name, &snapshot.probe_serial) {
        (Some(name), Some(serial)) => format!("{name}, serial {serial}"),
        (None, Some(serial)) => format!("serial {serial}"),
        (Some(name), None) => format!("{name}, serial unknown"),
        (None, None) => "unknown".to_owned(),
    };
    let details = [
        (
            "Started",
            snapshot
                .started_wall
                .format("%Y-%m-%d %H:%M:%S %:z")
                .to_string(),
        ),
        ("Elapsed", elapsed_text(snapshot.end)),
        ("First equilibrium", equilibrium),
        ("Probe", probe),
        (
            "Stability criteria",
            format!(
                "below {} Aw/min and {} °C/min over {} with a {} hold; qualification restarts after a gap of more than {} ({} expected intervals of {})",
                criteria.aw_per_minute,
                criteria.temperature_c_per_minute,
                duration_text(criteria.window),
                duration_text(criteria.hold),
                duration_text(crate::measurement::longest_interval(
                    snapshot.expected_interval,
                    criteria.gap_intervals
                )),
                criteria.gap_intervals,
                duration_text(snapshot.expected_interval)
            ),
        ),
        ("Method", snapshot.method_version.clone()),
    ];
    let warning = crate::display::marker_warning(snapshot.marker_check);
    let details = details.into_iter().chain(warning.map(|w| ("Check", w)));
    for (label, value) in details {
        page.text(MARGIN, y, label, 10.0, Weight::Regular, MUTED);
        for line in page.wrap(&value, 10.0, Weight::Regular, width - 120.0) {
            page.text(MARGIN + 120.0, y, &line, 10.0, Weight::Regular, TEXT);
            y += 14.0;
        }
        y += 2.0;
    }

    // Chart of the full run through the report click.
    let chart_top = y + 18.0;
    let chart_bottom = PAGE_HEIGHT - 92.0;
    let charted = chart(page, selection, MARGIN, chart_top, right, chart_bottom);

    // Footer.
    page.line(
        (MARGIN, PAGE_HEIGHT - 50.0),
        (right, PAGE_HEIGHT - 50.0),
        0.6,
        GRID,
    );
    page.text(
        MARGIN,
        PAGE_HEIGHT - 36.0,
        &format!(
            "Generated {} by Water Activity {}",
            generated.format("%Y-%m-%d %H:%M %:z"),
            env!("CARGO_PKG_VERSION")
        ),
        8.0,
        Weight::Regular,
        MUTED,
    );
    page.text_right(
        right,
        PAGE_HEIGHT - 36.0,
        "Page 1 of 1",
        8.0,
        Weight::Regular,
        MUTED,
    );
    charted
}

/// A method duration without rounding: whole minutes, else whole seconds, else
/// milliseconds (the precision of the run file).
fn duration_text(d: Duration) -> String {
    let ms = d.as_millis();
    if ms.is_multiple_of(60_000) {
        format!("{} min", ms / 60_000)
    } else if ms.is_multiple_of(1000) {
        format!("{} s", ms / 1000)
    } else {
        format!("{ms} ms")
    }
}

/// The dual-axis chart inside (left, top)-(right, bottom), y measured from the page top.
/// Returns `false` and draws nothing if the plot area would be lower than
/// [`MIN_PLOT_HEIGHT`].
fn chart(
    page: &mut Page,
    selection: &ReportSelection,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
) -> bool {
    let snapshot = &selection.snapshot;
    let plot_left = left + 44.0;
    let plot_right = right - 44.0;
    let plot_top = top + 8.0;
    let plot_bottom = bottom - 34.0;
    if plot_bottom - plot_top < MIN_PLOT_HEIGHT {
        return false;
    }
    let (aw_axis, t_axis) = plot::value_axes(&snapshot.samples);
    let window = TimeWindow::full(snapshot.end);
    let time = plot::time_axis(window);
    let ticks = plot::time_ticks(&time);
    let x = |minutes: f64| time.map(minutes, plot_left, plot_right);
    let y_aw = |v: f64| aw_axis.map(v, plot_bottom, plot_top);
    let y_t = |v: f64| t_axis.map(v, plot_bottom, plot_top);

    for tick in aw_axis.ticks() {
        page.line((plot_left, y_aw(tick)), (plot_right, y_aw(tick)), 0.4, GRID);
        page.line(
            (plot_left - 4.0, y_aw(tick)),
            (plot_left, y_aw(tick)),
            0.8,
            RED,
        );
        page.text_right(
            plot_left - 6.0,
            y_aw(tick) + 3.0,
            &aw_axis.label(tick),
            8.0,
            Weight::Regular,
            RED,
        );
    }
    for tick in t_axis.ticks() {
        page.line(
            (plot_right, y_t(tick)),
            (plot_right + 4.0, y_t(tick)),
            0.8,
            BLUE,
        );
        page.text(
            plot_right + 6.0,
            y_t(tick) + 3.0,
            &t_axis.label(tick),
            8.0,
            Weight::Regular,
            BLUE,
        );
    }
    for &tick in &ticks {
        page.line((x(tick), plot_top), (x(tick), plot_bottom), 0.4, GRID);
        page.line(
            (x(tick), plot_bottom),
            (x(tick), plot_bottom + 4.0),
            0.8,
            TEXT,
        );
        page.text_centre(
            x(tick),
            plot_bottom + 14.0,
            &time.label(tick),
            8.0,
            Weight::Regular,
            TEXT,
        );
    }
    page.line((plot_left, plot_top), (plot_left, plot_bottom), 1.0, RED);
    page.line((plot_right, plot_top), (plot_right, plot_bottom), 1.0, BLUE);
    page.line(
        (plot_left, plot_bottom),
        (plot_right, plot_bottom),
        1.0,
        TEXT,
    );
    page.text_centre(
        (plot_left + plot_right) / 2.0,
        bottom - 4.0,
        "Time (min)",
        9.0,
        Weight::Regular,
        TEXT,
    );
    page.text(left, plot_top - 6.0 + 0.0, "Aw", 9.0, Weight::Regular, RED);
    page.text_right(right, plot_top - 6.0, "°C", 9.0, Weight::Regular, BLUE);

    for segment in plot::segments(&snapshot.samples, &snapshot.gaps) {
        let samples = &snapshot.samples[segment];
        let at = |s: &crate::measurement::RunSample| x(plot::minutes(s.elapsed));
        let t: Vec<(f32, f32)> = samples
            .iter()
            .map(|s| (at(s), y_t(s.reading.temperature_c.to_f64())))
            .collect();
        let aw: Vec<(f32, f32)> = samples
            .iter()
            .map(|s| (at(s), y_aw(s.reading.aw.to_f64())))
            .collect();
        for (points, color) in [(t, BLUE), (aw, RED)] {
            if points.len() == 1 {
                page.dot(points[0].0, points[0].1, 1.2, color);
            } else {
                page.polyline(&points, 1.2, color);
            }
        }
    }

    if let Some(marker) = snapshot.first_equilibrium {
        let mx = x(plot::minutes(marker.elapsed));
        page.content.save_state();
        page.content.set_dash_pattern([4.0, 3.0], 0.0);
        page.line((mx, plot_top), (mx, plot_bottom), 0.8, TEXT);
        page.content.restore_state();
    }

    // The reading used for the result.
    let reading = &selection.reading;
    let rx = x(plot::minutes(reading.elapsed));
    page.dot(rx, y_aw(reading.aw.to_f64()), 2.6, RED);
    page.dot(rx, y_t(reading.temperature_c.to_f64()), 2.6, BLUE);
    true
}

/// Writes the document: catalog, one page, the two font subsets and the content.
fn finish(page: Page, title: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let pages = Ref::new(2);
    let page_id = Ref::new(3);
    let content_id = Ref::new(4);
    let info = Ref::new(5);
    let mut next = 6;
    let mut alloc = || {
        let r = Ref::new(next);
        next += 1;
        r
    };
    let regular_id = alloc();
    let bold_id = alloc();

    pdf.catalog(catalog).pages(pages);
    pdf.pages(pages).kids([page_id]).count(1);
    let mut p = pdf.page(page_id);
    p.media_box(Rect::new(0.0, 0.0, PAGE_WIDTH, PAGE_HEIGHT));
    p.parent(pages);
    p.contents(content_id);
    let mut resources = p.resources();
    let mut fonts = resources.fonts();
    fonts.pair(Name(b"F1"), regular_id);
    fonts.pair(Name(b"F2"), bold_id);
    fonts.finish();
    resources.finish();
    p.finish();

    let content = page.content.finish();
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&content, 6);
    pdf.stream(content_id, &compressed)
        .filter(Filter::FlateDecode);

    let mut document = pdf.document_info(info);
    document.title(TextStr(title));
    document.producer(TextStr(concat!(
        "Water Activity ",
        env!("CARGO_PKG_VERSION")
    )));
    document.finish();

    for (font, id, name) in [
        (&page.regular, regular_id, "WAAAAA+NotoSans-Regular"),
        (&page.bold, bold_id, "WAAAAB+NotoSans-Bold"),
    ] {
        write_font(&mut pdf, font, id, name, &mut alloc);
    }
    pdf.finish()
}

fn write_font(pdf: &mut Pdf, font: &Font, type0: Ref, name: &str, alloc: &mut impl FnMut() -> Ref) {
    let cid = alloc();
    let descriptor = alloc();
    let file = alloc();
    let unicode = alloc();
    let base = Name(name.as_bytes());
    let info = SystemInfo {
        registry: Str(b"Adobe"),
        ordering: Str(b"Identity"),
        supplement: 0,
    };

    pdf.type0_font(type0)
        .base_font(base)
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(cid)
        .to_unicode(unicode);

    let mut cid_font = pdf.cid_font(cid);
    cid_font
        .subtype(CidFontType::Type2)
        .base_font(base)
        .system_info(info)
        .font_descriptor(descriptor)
        .default_width(0.0)
        .cid_to_gid_map_predefined(Name(b"Identity"));
    let mut widths = cid_font.widths();
    for (&gid, &(_, advance)) in &font.used {
        widths.consecutive(gid, [advance]);
    }
    widths.finish();
    cid_font.finish();

    let face = &font.face;
    let bbox = face.global_bounding_box();
    pdf.font_descriptor(descriptor)
        .name(base)
        .flags(FontFlags::NON_SYMBOLIC)
        .bbox(Rect::new(
            font.per_mille(f32::from(bbox.x_min)),
            font.per_mille(f32::from(bbox.y_min)),
            font.per_mille(f32::from(bbox.x_max)),
            font.per_mille(f32::from(bbox.y_max)),
        ))
        .italic_angle(0.0)
        .ascent(font.per_mille(f32::from(face.ascender())))
        .descent(font.per_mille(f32::from(face.descender())))
        .cap_height(font.per_mille(f32::from(face.capital_height().unwrap_or(face.ascender()))))
        .stem_v(80.0)
        .font_file2(file);

    let subset = subsetter::subset(font.data, 0, &font.remapper).expect("bundled font subsets");
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&subset, 6);
    pdf.stream(file, &compressed)
        .filter(Filter::FlateDecode)
        .pair(Name(b"Length1"), subset.len() as i32);

    let mut cmap = UnicodeCmap::new(Name(b"Custom"), info);
    for (&gid, &(c, _)) in &font.used {
        cmap.pair(gid, c);
    }
    pdf.cmap(unicode, &cmap.finish());
}
