//! Attacca - Cross-platform screen recorder built with egui
//!
//! Supports Windows, macOS, and Linux

//! Attacca - A high-performance screen recorder for macOS.
//!
//! This is the main entry point of the application. It handles command-line argument parsing
//! using `clap`, initializes the `env_logger`, and launches the `eframe` (egui) application.

mod app;
mod capture;
mod encoder;

use crate::app::RecorderApp;
use clap::Parser;
use eframe::NativeOptions;

/// Command-line arguments for the application.
#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Enable debug mode.
    ///
    /// When set, the log level is set to `debug` via `RUST_LOG`, providing detailed
    /// logging output for troubleshooting.
    #[arg(short = 'd', long)]
    debug: bool,
}

/// The main entry point of the application.
///
/// It performs the following steps:
/// 1. Parses command-line arguments.
/// 2. Initializes the logger configuration based on the debug flag.
/// 3. Sets up `eframe` native options (viewport size, vsync, wgpu backend).
/// 4. Launches the `RecorderApp`.
fn main() -> eframe::Result<()> {
    let args = Args::parse();

    // Initialize logger
    if args.debug {
        std::env::set_var("RUST_LOG", "debug");
        log::info!("Debug mode enabled");
    } else {
        if std::env::var("RUST_LOG").is_err() {
            std::env::set_var("RUST_LOG", "info");
        }
    }
    env_logger::init();

    let options = NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([400.0, 300.0])
            .with_min_inner_size([300.0, 200.0])
            .with_title("Attacca"),
        ..Default::default()
    };

    log::info!("Launching Attacca application...");

    if let Err(e) = eframe::run_native(
        "Attacca",
        options,
        Box::new(|cc| Ok(Box::new(RecorderApp::new(cc)))),
    ) {
        log::error!("Application crashed: {}", e);
        eprintln!("Critical failure: {}", e);
    }

    Ok(())
}
