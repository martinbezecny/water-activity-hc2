// Release builds on Windows open no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitCode;

use water_activity::app::{APP_TITLE, WaterActivityApp};
use water_activity::awake::SystemKeepAwake;
use water_activity::device::{self, PortAccess, PortChoice, Worker, WorkerConfig};
use water_activity::dialogs::{self, NativeDialogs};
use water_activity::{crash, eframe, recovery};

fn main() -> ExitCode {
    let directory = recovery::data_directory();
    let log = directory.as_ref().and_then(|d| crash::install(d).ok());
    let message = match catch_unwind(AssertUnwindSafe(|| run(directory))) {
        Ok(Ok(())) => return ExitCode::SUCCESS,
        Ok(Err(e)) => {
            log::error!("the window failed: {e}");
            format!("{APP_TITLE} cannot open its window: {e}")
        }
        // The panic hook wrote the details.
        Err(_) => format!(
            "{APP_TITLE} stopped because of an internal error. \
             An unsaved measurement opens again at the next start."
        ),
    };
    let details = log.map_or(String::new(), |path| {
        format!("\n\nDetails are in {}", path.display())
    });
    dialogs::show_error(&format!("{message}{details}"));
    ExitCode::FAILURE
}

fn run(directory: Option<PathBuf>) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            // The name of the desktop file, so that a Linux desktop finds the icon.
            .with_app_id("water-activity")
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
            app.set_keep_awake(Box::new(SystemKeepAwake::default()));
            if let Some(directory) = directory {
                app.enable_recovery(directory);
            }
            Ok(Box::new(app))
        }),
    )
}
