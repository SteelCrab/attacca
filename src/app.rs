//! Main application UI using egui
//!
//! This module defines the `RecorderApp` struct which holds the state of the application,
//! including the capture state, recording status, and UI elements. It implements the
//! `eframe::App` trait to render the GUI.

use crate::capture::CaptureState;
use crate::encoder;
use eframe::CreationContext;
use egui::{CentralPanel, Color32, Context, RichText, Stroke, Vec2, Visuals};
use scap::Target;
use std::path::PathBuf;
use std::sync::Arc;

/// Recording status
/// Represents the current status of the recording process.
#[derive(Debug, PartialEq, Clone)]
pub enum RecordingStatus {
    /// The application is ready to start recording.
    Idle,
    /// Recording is currently in progress.
    Recording,
    /// Recording has stopped and frames are being saved/encoded.
    Saving,
    /// The recording process has completed successfully.
    /// Contains the path to the saved file.
    Completed(PathBuf),
    /// An error occurred during the recording process.
    /// Contains the error message.
    Error(String),
}

/// Main application state struct.
///
/// This struct manages the lifecycle of the application, handling user interactions,
/// managing the capture state, and updating the UI.
pub struct RecorderApp {
    /// Shared state for screen capture operations.
    capture_state: Arc<CaptureState>,
    /// Current status of the recording/application.
    status: RecordingStatus,
    /// Duration of the current recording in seconds.
    recording_duration: f32,
    /// List of available capture targets (screens/windows).
    targets: Vec<Target>,
    /// Index of the currently selected target in the `targets` list.
    selected_target_index: usize,
}

impl RecorderApp {
    /// Creates a new instance of `RecorderApp`.
    ///
    /// This function:
    /// - Initializes the custom theme.
    /// - Retrieves the list of available capture targets.
    /// - Sets the initial application state to `Idle`.
    pub fn new(cc: &CreationContext) -> Self {
        // Apply custom theme
        setup_theme(&cc.egui_ctx);

        let targets = CaptureState::get_targets();

        Self {
            capture_state: CaptureState::new(),
            status: RecordingStatus::Idle,
            recording_duration: 0.0,
            targets,
            selected_target_index: 0,
        }
    }

    /// Initiates the screen recording process.
    ///
    /// It attempts to start the capture thread with the selected target.
    /// If successful, the status transitions to `Recording`.
    /// If it fails, the status transitions to `Error`.
    fn start_recording(&mut self) {
        log::info!("Start recording requested");

        let target = self.targets.get(self.selected_target_index).cloned();

        if let Err(e) = CaptureState::start_recording(Arc::clone(&self.capture_state), target) {
            log::error!("Failed to start recording: {}", e);
            self.status = RecordingStatus::Error(format!("Capture failed: {}", e));
            return;
        }
        self.status = RecordingStatus::Recording;
        self.recording_duration = 0.0;
    }

    /// Stops the recording process.
    ///
    /// This function:
    /// 1. Updates status to `Saving`.
    /// 2. Signals the capture thread to stop and retrieves captured frames.
    /// 3. Spawns a background thread to encode the frames to MP4.
    /// 4. Updates the UI asynchronously via a channel (conceptually handled by polling in this simple app,
    ///    but here we do blocking encoding for simplicity in v1, or optimized flow).
    ///
    /// Note: The current implementation performs encoding in a separate thread but the UI
    /// might just wait or show a "Saving" state.
    fn stop_recording(&mut self) {
        log::info!("Stop recording requested");
        self.status = RecordingStatus::Saving;

        let frames = CaptureState::stop_recording(Arc::clone(&self.capture_state));
        log::info!("Captured {} total frames", frames.len());

        if frames.is_empty() {
            self.status = RecordingStatus::Error("No frames captured".to_string());
            return;
        }

        // Save to user's home directory
        let output_base = dirs::video_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("attacca_recordings");

        let timestamp_str = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
        let output_path = output_base.join(format!("attacca_{}.mp4", timestamp_str));

        // Ensure directory exists
        if let Some(parent) = output_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        // Encode to MP4 (targeting 60fps as configured in capture.rs)
        match encoder::encode_frames_to_mp4(&frames, &output_path, 60) {
            Ok(_) => {
                log::info!("Video saved successfully to: {:?}", output_path);
                self.status = RecordingStatus::Completed(output_path);
            }
            Err(e) => {
                log::error!("Encoding failed: {}", e);
                self.status = RecordingStatus::Error(format!("Encoding failed: {}", e));
            }
        }
    }
}

impl eframe::App for RecorderApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        // Check for capture errors
        if let Some(error) = self.capture_state.get_error() {
            self.status = RecordingStatus::Error(format!("Capture error: {}", error));
            self.capture_state.clear_error();
        }

        // Update recording duration
        if self.status == RecordingStatus::Recording {
            self.recording_duration += ctx.input(|i| i.stable_dt);
            ctx.request_repaint(); // Keep updating while recording
        }

        CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);

                // Title
                ui.heading(RichText::new("🎬 Attacca").size(24.0));
                ui.add_space(20.0);

                // Status display
                let (status_text, status_color) = match &self.status {
                    RecordingStatus::Idle => ("Ready to record", Color32::GRAY),
                    RecordingStatus::Recording => ("🔴 Recording...", Color32::RED),
                    RecordingStatus::Saving => ("💾 Saving...", Color32::YELLOW),
                    RecordingStatus::Completed(_) => ("✅ Completed!", Color32::GREEN),
                    RecordingStatus::Error(_) => ("❌ Error", Color32::RED),
                };

                ui.label(RichText::new(status_text).size(18.0).color(status_color));
                ui.add_space(10.0);

                // Target Selection (Display when idle)
                if self.status == RecordingStatus::Idle
                    || matches!(self.status, RecordingStatus::Completed(_))
                    || matches!(self.status, RecordingStatus::Error(_))
                {
                    ui.group(|ui| {
                        ui.set_width(320.0);
                        ui.label(RichText::new("Target Selection").strong());
                        ui.add_space(5.0);

                        egui::ComboBox::new("target_select", "Target Selection")
                            .width(300.0)
                            .selected_text(get_target_name(
                                self.targets.get(self.selected_target_index),
                            ))
                            .show_ui(ui, |ui| {
                                for (i, target) in self.targets.iter().enumerate() {
                                    ui.selectable_value(
                                        &mut self.selected_target_index,
                                        i,
                                        get_target_name(Some(target)),
                                    );
                                }
                            });

                        if ui.button("🔄 Refresh Targets").clicked() {
                            self.targets = CaptureState::get_targets();
                        }
                    });
                    ui.add_space(20.0);
                }

                // Recording duration / frame count
                if self.status == RecordingStatus::Recording {
                    let minutes = (self.recording_duration / 60.0) as u32;
                    let seconds = (self.recording_duration % 60.0) as u32;
                    ui.label(
                        RichText::new(format!(
                            "⏱ {:02}:{:02} | 📷 {} frames",
                            minutes,
                            seconds,
                            self.capture_state.frame_count()
                        ))
                        .size(16.0)
                        .monospace(),
                    );
                }
                ui.add_space(20.0);

                // Record/Stop button
                let button_size = Vec2::new(150.0, 50.0);

                match &self.status {
                    RecordingStatus::Idle
                    | RecordingStatus::Completed(_)
                    | RecordingStatus::Error(_) => {
                        if ui
                            .add_sized(
                                button_size,
                                egui::Button::new(RichText::new("⏺ Start Recording").size(16.0))
                                    .fill(Color32::from_rgb(99, 102, 241)), // Indigo primary
                            )
                            .clicked()
                        {
                            self.start_recording();
                        }
                    }
                    RecordingStatus::Recording => {
                        if ui
                            .add_sized(
                                button_size,
                                egui::Button::new(RichText::new("⏹ Stop Recording").size(16.0))
                                    .fill(Color32::from_rgb(239, 68, 68)), // Red accent
                            )
                            .clicked()
                        {
                            self.stop_recording();
                        }
                    }
                    RecordingStatus::Saving => {
                        ui.add_sized(
                            button_size,
                            egui::Button::new(RichText::new("Saving...").size(16.0)),
                        );
                    }
                }

                ui.add_space(20.0);

                // Show output path or error
                match &self.status {
                    RecordingStatus::Completed(path) => {
                        ui.label("Saved to:");
                        ui.label(
                            RichText::new(path.display().to_string())
                                .small()
                                .monospace(),
                        );
                    }
                    RecordingStatus::Error(err) => {
                        ui.label(RichText::new(err).color(Color32::RED).small());
                    }
                    _ => {}
                }
            });
        });
    }
}

fn setup_theme(ctx: &Context) {
    let mut visuals = Visuals::dark();

    // Custom colors
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(15, 23, 42); // slate-900
    visuals.widgets.noninteractive.fg_stroke =
        Stroke::new(1.0, Color32::from_rgba_premultiplied(148, 163, 184, 150)); // slate-400

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 41, 59); // slate-800
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(51, 65, 85); // slate-700
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);

    visuals.widgets.active.bg_fill = Color32::from_rgb(71, 85, 105); // slate-600
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);

    visuals.window_corner_radius = egui::CornerRadius::same(12);
    visuals.window_shadow.blur = 20;
    visuals.window_shadow.color = Color32::from_black_alpha(100);

    ctx.set_visuals(visuals);
}

fn get_target_name(target: Option<&Target>) -> String {
    match target {
        Some(Target::Display(d)) => format!("🖥 Display {}", d.id),
        Some(Target::Window(w)) => format!("🪟 {}", w.title),
        _ => "Select Target".to_string(),
    }
}
