//! Headless rendering of the main window for tests.
#![allow(dead_code)]

use water_activity::app::WaterActivityApp;
use water_activity::eframe::egui::{self, Event, Pos2, Rect, Vec2};

/// One text shape as painted, in points.
#[derive(Debug, Clone)]
pub struct Text {
    pub text: String,
    pub rect: Rect,
    pub clip: Rect,
}

/// A headless egui context with the screen of the target display at one scaling factor.
pub struct Harness {
    pub ctx: egui::Context,
    pub scale: f32,
    /// Window size in physical pixels.
    pub pixels: Vec2,
}

impl Harness {
    /// `scale` is the display scaling (1.0, 1.25 or 1.5) of a 1920 x 1080 screen.
    pub fn new(scale: f32) -> Self {
        Self::sized(scale, Vec2::new(1920.0, 1080.0))
    }

    /// A window of `pixels` physical pixels at display scaling `scale`.
    pub fn sized(scale: f32, pixels: Vec2) -> Self {
        Self {
            ctx: egui::Context::default(),
            scale,
            pixels,
        }
    }

    pub fn screen(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, self.pixels / self.scale)
    }

    fn input(&self, events: Vec<Event>) -> egui::RawInput {
        let mut input = egui::RawInput {
            screen_rect: Some(self.screen()),
            events,
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.scale);
        input
    }

    /// Runs one frame with `events` and returns the painted texts.
    pub fn frame(&self, app: &mut WaterActivityApp, events: Vec<Event>) -> Vec<Text> {
        let output = self.ctx.run_ui(self.input(events), |ui| app.show(ui));
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, clipped.clip_rect, &mut texts);
        }
        texts
    }

    /// Runs one frame in which the window manager asks to close the window. Returns
    /// `true` if the app canceled the close.
    pub fn request_close(&self, app: &mut WaterActivityApp) -> bool {
        let mut input = self.input(Vec::new());
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        let output = self.ctx.run_ui(input, |ui| app.show(ui));
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.commands.contains(&egui::ViewportCommand::CancelClose))
    }

    /// The painted texts as the operator sees them: a truncated text ends with "…".
    pub fn painted_rows(&self, app: &mut WaterActivityApp) -> Vec<String> {
        let output = self.ctx.run_ui(self.input(Vec::new()), |ui| app.show(ui));
        let mut rows = Vec::new();
        for clipped in &output.shapes {
            collect_rows(&clipped.shape, &mut rows);
        }
        rows
    }

    /// The accessibility names of the radio buttons. Needs `ctx.enable_accesskit()`.
    pub fn radio_names(&self, app: &mut WaterActivityApp) -> Vec<String> {
        let output = self.ctx.run_ui(self.input(Vec::new()), |ui| app.show(ui));
        let update = output.platform_output.accesskit_update.expect("accesskit");
        update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::RadioButton)
            .map(|(_, node)| node.label().unwrap_or_default().to_owned())
            .collect()
    }

    /// Runs frames until the style is installed and the layout is stable.
    pub fn settle(&self, app: &mut WaterActivityApp) -> Vec<Text> {
        let mut texts = Vec::new();
        for _ in 0..3 {
            texts = self.frame(app, Vec::new());
        }
        texts
    }

    /// Clicks the centre of the painted text `label`, then runs one more frame.
    pub fn click(&self, app: &mut WaterActivityApp, label: &str) -> Vec<Text> {
        let texts = self.settle(app);
        let target = find(&texts, label).rect.center();
        let button = |pressed| Event::PointerButton {
            pos: target,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(app, vec![Event::PointerMoved(target)]);
        self.frame(app, vec![button(true)]);
        self.frame(app, vec![button(false)]);
        self.settle(app)
    }
}

fn collect(shape: &egui::Shape, clip: Rect, out: &mut Vec<Text>) {
    match shape {
        egui::Shape::Text(text) => out.push(Text {
            text: text.galley.text().to_owned(),
            rect: text.galley.rect.translate(text.pos.to_vec2()),
            clip,
        }),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, clip, out)),
        _ => {}
    }
}

fn collect_rows(shape: &egui::Shape, out: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(text) => out.extend(text.galley.rows.iter().map(|row| row.text())),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_rows(s, out)),
        _ => {}
    }
}

pub fn find<'a>(texts: &'a [Text], label: &str) -> &'a Text {
    texts
        .iter()
        .find(|t| t.text == label)
        .unwrap_or_else(|| panic!("{label:?} not painted; texts: {:?}", names(texts)))
}

pub fn has(texts: &[Text], label: &str) -> bool {
    texts.iter().any(|t| t.text == label)
}

pub fn names(texts: &[Text]) -> Vec<&str> {
    texts.iter().map(|t| t.text.as_str()).collect()
}
