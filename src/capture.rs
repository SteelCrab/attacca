//! Screen capture module using scap

use anyhow::Result;
use parking_lot::Mutex;
use scap::{
    capturer::{Capturer, Options, Resolution},
    frame::Frame,
    Target,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Instant, SystemTime};
use thiserror::Error;

/// Errors that can occur during the screen capture process.
#[derive(Error, Debug, Clone)]
pub enum CaptureError {
    /// Screen capture is not supported on the current platform/OS.
    #[error("Screen capture not supported on this platform")]
    NotSupported,
    /// Permission to record screen was denied by the user.
    #[error("Permission denied")]
    PermissionDenied,
    /// Failed to initialize the capture engine/builder.
    #[error("Failed to build capturer: {0}")]
    BuildFailed(String),
    /// An error occurred during the capture loop.
    #[error("Capture engine error: {0}")]
    EngineError(String),
}

/// Represents a single captured frame along with metadata.
#[derive(Clone)]
pub struct CapturedFrame {
    /// The raw image data of the frame (usually BGRA).
    pub frame: Frame,
    /// The approximate timestamp when the frame was captured (currently unused but reserved).
    #[allow(dead_code)]
    pub timestamp: SystemTime,
}

/// Shared state for the capture thread and the main application thread.
pub struct CaptureState {
    /// Atomic flag to control the recording loop.
    is_recording: AtomicBool,
    /// Buffer storing all captured frames.
    pub frames: Mutex<Vec<CapturedFrame>>,
    /// Timestamp when the recording started.
    pub start_time: Mutex<Option<Instant>>,
    /// Handle to the background capture thread.
    capture_thread: Mutex<Option<JoinHandle<()>>>,
    /// Stores the last error occurred during capture, if any.
    error: Mutex<Option<CaptureError>>,
}

impl CaptureState {
    /// Creates a new, empty `CaptureState`.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            is_recording: AtomicBool::new(false),
            // Pre-allocate memory for ~60 seconds of recording at 60 FPS to minimize re-allocation jitter.
            frames: Mutex::new(Vec::with_capacity(3600)),
            start_time: Mutex::new(None),
            capture_thread: Mutex::new(None),
            error: Mutex::new(None),
        })
    }

    #[allow(dead_code)]
    pub fn is_recording(&self) -> bool {
        self.is_recording.load(Ordering::SeqCst)
    }

    /// Returns the number of frames currently in the buffer.
    pub fn frame_count(&self) -> usize {
        self.frames.lock().len()
    }

    /// Retrieves the last captured error, if any.
    pub fn get_error(&self) -> Option<CaptureError> {
        self.error.lock().clone()
    }

    /// Clears the stored error.
    pub fn clear_error(&self) {
        *self.error.lock() = None;
    }

    /// Checks if the current platform supports screen capture.
    pub fn is_supported() -> bool {
        scap::is_supported()
    }

    /// Checks if the application has screen recording permission.
    pub fn has_permission() -> bool {
        scap::has_permission()
    }

    /// Requests screen recording permission from the user.
    /// Returns `true` if permission is granted.
    pub fn request_permission() -> bool {
        scap::request_permission()
    }

    /// Retrieves a list of all available capture targets (displays and windows).
    pub fn get_targets() -> Vec<Target> {
        scap::get_all_targets()
    }

    /// Starts the recording process in a background thread.
    ///
    /// # Arguments
    /// * `state` - Arc pointer to the shared `CaptureState`.
    /// * `target` - Optional specific target (window/display) to record. If `None`, records the primary display.
    ///
    /// # Returns
    /// * `Ok(())` if recording started successfully.
    /// * `Err(CaptureError)` if permission is denied, platform not supported, or initialization fails.
    pub fn start_recording(state: Arc<Self>, target: Option<Target>) -> Result<(), CaptureError> {
        if state.is_recording.load(Ordering::SeqCst) {
            return Ok(());
        }

        // Check platform support
        if !Self::is_supported() {
            return Err(CaptureError::NotSupported);
        }

        // Check permissions
        if !Self::has_permission() {
            if !Self::request_permission() {
                return Err(CaptureError::PermissionDenied);
            }
        }

        // Clear previous state and pre-allocate for ~1 minute at 60fps
        let mut frames_guard = state.frames.lock();
        frames_guard.clear();
        frames_guard.reserve(3600);
        drop(frames_guard);

        *state.start_time.lock() = Some(Instant::now());
        *state.error.lock() = None;
        state.is_recording.store(true, Ordering::SeqCst);

        let state_clone = Arc::clone(&state);

        // Start capture thread
        let handle = thread::spawn(move || {
            // Configure capture options
            let mut options = Options {
                fps: 60,
                show_cursor: true,
                show_highlight: false,
                output_type: scap::frame::FrameType::BGRAFrame,
                output_resolution: Resolution::_1080p,
                ..Default::default()
            };

            if let Some(t) = target {
                options.target = Some(t);
            }

            // Create capturer using build method
            let mut capturer = match Capturer::build(options) {
                Ok(c) => c,
                Err(e) => {
                    log::error!("Failed to create capturer: {}", e);
                    *state_clone.error.lock() = Some(CaptureError::BuildFailed(e.to_string()));
                    state_clone.is_recording.store(false, Ordering::SeqCst);
                    return;
                }
            };

            // Start capturing (does not return Result)
            capturer.start_capture();
            log::info!("Screen capture started");

            while state_clone.is_recording.load(Ordering::SeqCst) {
                // Get next frame
                match capturer.get_next_frame() {
                    Ok(frame) => {
                        let timestamp = SystemTime::now();

                        let mut frames = state_clone.frames.lock();
                        frames.push(CapturedFrame { frame, timestamp });

                        let count = frames.len();
                        drop(frames); // Release lock as soon as possible

                        // Log every 30 frames to avoid spamming
                        if count % 30 == 0 {
                            log::debug!("Captured {} frames", count);
                        }
                    }
                    Err(e) => {
                        log::error!("Capture error: {:?}", e);
                        let mut err_guard = state_clone.error.lock();
                        *err_guard = Some(CaptureError::EngineError(format!("{:?}", e)));
                        break;
                    }
                }
            }

            // Stop capture
            capturer.stop_capture();
            log::info!("Screen capture stopped");
        });

        *state.capture_thread.lock() = Some(handle);
        Ok(())
    }

    /// Stops the recording and returns all captured frames.
    ///
    /// This function signals the background thread to stop, joins the thread,
    /// and then returns the accumulated frames from the buffer.
    pub fn stop_recording(state: Arc<Self>) -> Vec<CapturedFrame> {
        state.is_recording.store(false, Ordering::SeqCst);

        // Wait for capture thread to finish
        if let Some(handle) = state.capture_thread.lock().take() {
            let _ = handle.join();
        }

        // Return frames
        std::mem::take(&mut *state.frames.lock())
    }
}
