#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use safeview::{app, control, video};
use std::path::PathBuf;

fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(app::LOGO).unwrap_or_default()
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|a| a == "clip").unwrap_or(false) {
        #[cfg(windows)]
        unsafe {
            // Release builds have no console; attach to the one we were started from.
            extern "system" {
                fn AttachConsole(pid: u32) -> i32;
            }
            AttachConsole(u32::MAX);
        }
        match video::clip_cli(&args[2..]) {
            Ok(path) => {
                println!("Saved {path}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
    let screenshot: Option<PathBuf> = args
        .iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);

    if screenshot.is_none() && control::hand_over(app::map_argument()) {
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Vigil")
        .with_icon(window_icon())
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([960.0, 620.0]);
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_activate_ignoring_other_apps(false);
        }));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = &mut options;

    eframe::run_native(
        "Vigil",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, screenshot)))),
    )
}
