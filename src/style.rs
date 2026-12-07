//! Colors, fonts and icons of the main window.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, Vec2};

pub const BACKGROUND: Color32 = Color32::from_rgb(0xf8, 0xf7, 0xf3);
pub const TEXT: Color32 = Color32::from_rgb(0x1d, 0x1d, 0x1b);
pub const MUTED: Color32 = Color32::from_rgb(0x6b, 0x6a, 0x64);
pub const DIVIDER: Color32 = Color32::from_rgb(0xdd, 0xda, 0xd3);
pub const RED: Color32 = Color32::from_rgb(0xda, 0x05, 0x11);
pub const BLUE: Color32 = Color32::from_rgb(0x25, 0x63, 0xaa);
pub const CONNECTED: Color32 = Color32::from_rgb(0x1a, 0x9a, 0x4b);
pub const WARNING: Color32 = Color32::from_rgb(0xc9, 0x8a, 0x00);
pub const FIELD: Color32 = Color32::WHITE;

/// Font family of the bundled Noto Sans Bold.
pub const BOLD: &str = "bold";

pub const TITLE_SIZE: f32 = 22.0;
pub const BODY_SIZE: f32 = 17.0;
pub const READOUT_SIZE: f32 = 56.0;
pub const STATUS_SIZE: f32 = 22.0;
pub const ICON_SIZE: f32 = 20.0;

pub fn body() -> FontId {
    FontId::proportional(BODY_SIZE)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// Bundled Lucide icons (`assets/lucide`, ISC license).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Usb,
    FolderOpen,
    Save,
    FileText,
    CircleCheck,
    CircleAlert,
    CircleX,
    Play,
    Check,
    Hourglass,
    Minus,
    Plus,
    X,
}

impl Icon {
    const ALL: [Icon; 13] = [
        Icon::Usb,
        Icon::FolderOpen,
        Icon::Save,
        Icon::FileText,
        Icon::CircleCheck,
        Icon::CircleAlert,
        Icon::CircleX,
        Icon::Play,
        Icon::Check,
        Icon::Hourglass,
        Icon::Minus,
        Icon::Plus,
        Icon::X,
    ];

    fn svg(self) -> &'static str {
        match self {
            Icon::Usb => include_str!("../assets/lucide/usb.svg"),
            Icon::FolderOpen => include_str!("../assets/lucide/folder-open.svg"),
            Icon::Save => include_str!("../assets/lucide/save.svg"),
            Icon::FileText => include_str!("../assets/lucide/file-text.svg"),
            Icon::CircleCheck => include_str!("../assets/lucide/circle-check.svg"),
            Icon::CircleAlert => include_str!("../assets/lucide/circle-alert.svg"),
            Icon::CircleX => include_str!("../assets/lucide/circle-x.svg"),
            Icon::Play => include_str!("../assets/lucide/play.svg"),
            Icon::Check => include_str!("../assets/lucide/check.svg"),
            Icon::Hourglass => include_str!("../assets/lucide/hourglass.svg"),
            Icon::Minus => include_str!("../assets/lucide/minus.svg"),
            Icon::Plus => include_str!("../assets/lucide/plus.svg"),
            Icon::X => include_str!("../assets/lucide/x.svg"),
        }
    }

    fn uri(self) -> String {
        format!("bytes://lucide/{self:?}.svg")
    }

    /// The icon in `color`. The SVG strokes are drawn white and tinted.
    pub fn image(self, color: Color32, size: f32) -> egui::Image<'static> {
        egui::Image::new(self.uri())
            .tint(color)
            .fit_to_exact_size(Vec2::splat(size))
    }
}

/// Installs fonts, visuals and icons once per context.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "noto-sans".into(),
        FontData::from_static(include_bytes!("../assets/fonts/NotoSans-Regular.ttf")).into(),
    );
    fonts.font_data.insert(
        "noto-sans-bold".into(),
        FontData::from_static(include_bytes!("../assets/fonts/NotoSans-Bold.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "noto-sans".into());
    fonts.families.insert(
        FontFamily::Name(BOLD.into()),
        vec!["noto-sans-bold".into(), "noto-sans".into()],
    );
    ctx.set_fonts(fonts);

    egui_extras::install_image_loaders(ctx);
    for icon in Icon::ALL {
        let svg = icon.svg().replace("currentColor", "#ffffff");
        ctx.include_bytes(icon.uri(), svg.into_bytes());
    }

    ctx.set_theme(egui::Theme::Light);
    ctx.style_mut_of(egui::Theme::Light, |style| {
        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = BACKGROUND;
        visuals.extreme_bg_color = FIELD;
        visuals.override_text_color = Some(TEXT);
        visuals.selection.bg_fill = RED.gamma_multiply(0.25);
        visuals.selection.stroke.color = RED;
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.corner_radius = egui::CornerRadius::same(6);
        }
        visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, DIVIDER);
        style.spacing.button_padding = Vec2::new(14.0, 8.0);
        style.spacing.item_spacing = Vec2::new(10.0, 8.0);
        for (text_style, size) in [
            (egui::TextStyle::Body, BODY_SIZE),
            (egui::TextStyle::Button, BODY_SIZE),
            (egui::TextStyle::Heading, TITLE_SIZE),
        ] {
            style
                .text_styles
                .insert(text_style, FontId::proportional(size));
        }
    });
}
