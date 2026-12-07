// Release builds on Windows open no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use water_activity::app::{APP_TITLE, WaterActivityApp};
use water_activity::awake::SystemKeepAwake;
use water_activity::device::{self, PortAccess, PortChoice, Worker, WorkerConfig};
use water_activity::dialogs::NativeDialogs;
use water_activity::eframe;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size(water_activity::app::MIN_WINDOW)
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png"))
                    .expect("bundled icon decodes"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            let worker = Worker::spawn(
                PortChoice::Automatic,
                PortAccess::system(),
                WorkerConfig::default(),
                Box::new(move || ctx.request_repaint()),
            );
            let ports = device::list_ports().unwrap_or_default();
            let mut app = WaterActivityApp::with_worker(worker, PortChoice::Automatic, ports);
            app.set_dialogs(Box::new(NativeDialogs));
            app.set_keep_awake(Box::new(SystemKeepAwake));
            Ok(Box::new(app))
        }),
    )
}
