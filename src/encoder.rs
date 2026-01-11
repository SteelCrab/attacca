//! Video encoding module using ffmpeg-next

use crate::capture::CapturedFrame;
use anyhow::Result;
use ffmpeg::format::Pixel;
use ffmpeg::util::frame::Video;
use ffmpeg_next as ffmpeg;
use std::path::Path;
use thiserror::Error;

/// Custom error type for video encoding operations.
#[derive(Error, Debug)]
pub enum EncoderError {
    /// FFmpeg library initialization failed.
    #[error("FFmpeg initialization failed: {0}")]
    InitializationFailed(String),
    /// The required H.264 encoder was not found on the system.
    #[error("Encoder not found (H.264 required)")]
    EncoderNotFound,
    /// Failed to create the output media context/file.
    #[error("Failed to create output context for {0}")]
    OutputContextCreationFailed(String),
    /// A generic error occurred with the Codec, Stream, or Encoder context.
    #[error("Codec error: {0}")]
    CodecError(String),
    /// Failed to initialize or run the Software Scaling (SWS) context for pixel format conversion.
    #[error("Scaling context error (format conversion failed)")]
    SwsError,
    /// An error reported by the FFmpeg library.
    #[error("FFmpeg error: {0}")]
    FfmpegError(#[from] ffmpeg::Error),
    /// An IO error occurred.
    #[error("I/O error: {0}")]
    IoError(#[from] std::io::Error),
    /// No frames were provided to encode.
    #[error("No frames captured to encode")]
    NoFrames,
    /// The captured frame format is not supported by the encoder.
    #[error("Unsupported frame format")]
    UnsupportedFormat,
}

/// Encodes a sequence of captured frames into an MP4 video file.
///
/// This function uses `ffmpeg-next` to create an H.264 encoded MP4 file.
/// It handles pixel format conversion (BGRA -> YUV420P) and timestamp rescaling.
///
/// # Arguments
/// * `frames` - A slice of `CapturedFrame`s containing the raw image data.
/// * `output_path` - The destination path for the output MP4 file.
/// * `fps` - The target frame rate for the video.
///
/// # Returns
/// * `Ok(())` if encoding succeeds.
/// * `Err(EncoderError)` if any part of the encoding process fails (e.g. IO error, codec error).
pub fn encode_frames_to_mp4(
    frames: &[CapturedFrame],
    output_path: &Path,
    fps: u32,
) -> Result<(), EncoderError> {
    ffmpeg::init().map_err(|e| EncoderError::InitializationFailed(e.to_string()))?;

    if frames.is_empty() {
        return Err(EncoderError::NoFrames);
    }

    // Get dimensions from first frame
    let first_frame = &frames[0].frame;
    let (width, height) = match first_frame {
        scap::frame::Frame::BGRA(f) => (f.width as u32, f.height as u32),
        scap::frame::Frame::BGR0(f) => (f.width as u32, f.height as u32),
        scap::frame::Frame::RGB(f) => (f.width as u32, f.height as u32),
        _ => return Err(EncoderError::UnsupportedFormat),
    };

    log::info!(
        "Starting video encoding: {}x{} @ {}fps, {} frames",
        width,
        height,
        fps,
        frames.len()
    );

    let mut ictx = ffmpeg::format::output(&output_path).map_err(|_| {
        EncoderError::OutputContextCreationFailed(output_path.display().to_string())
    })?;

    let global_header = ictx
        .format()
        .flags()
        .contains(ffmpeg::format::Flags::GLOBAL_HEADER);

    let codec =
        ffmpeg::encoder::find(ffmpeg::codec::Id::H264).ok_or(EncoderError::EncoderNotFound)?;

    let mut stream = ictx
        .add_stream(codec)
        .map_err(|e| EncoderError::CodecError(format!("Stream creation failed: {}", e)))?;

    let codec_ctx = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        .map_err(|e| EncoderError::CodecError(format!("Context creation failed: {}", e)))?;
    let mut encoder = codec_ctx
        .encoder()
        .video()
        .map_err(|e| EncoderError::CodecError(format!("Encoder creation failed: {}", e)))?;

    encoder.set_width(width);
    encoder.set_height(height);
    encoder.set_format(Pixel::YUV420P);
    encoder.set_time_base((1, fps as i32));
    encoder.set_frame_rate(Some((fps as i32, 1)));

    if global_header {
        encoder.set_flags(ffmpeg::codec::Flags::GLOBAL_HEADER);
    }

    let mut options = ffmpeg::Dictionary::new();
    options.set("preset", "medium");
    options.set("crf", "23");

    let mut encoder = encoder
        .open_as_with(codec, options)
        .map_err(|e| EncoderError::CodecError(format!("Failed to open encoder: {}", e)))?;

    stream.set_parameters(&encoder);
    let stream_time_base = stream.time_base();
    drop(stream); // Release borrow on ictx

    ictx.write_header()
        .map_err(|e| EncoderError::CodecError(format!("Failed to write header: {}", e)))?;

    // Sws context for pixel format conversion (BGRA/RGB -> YUV420P)
    let mut sws = ffmpeg::software::scaling::context::Context::get(
        Pixel::BGRA, // Input
        width,
        height,
        Pixel::YUV420P, // Output
        width,
        height,
        ffmpeg::software::scaling::flag::Flags::BILINEAR,
    )
    .map_err(|_| EncoderError::SwsError)?;

    let mut packet = ffmpeg::Packet::empty();

    for (i, captured) in frames.iter().enumerate() {
        // Prepare input data buffer
        let data = match &captured.frame {
            scap::frame::Frame::BGRA(f) => &f.data,
            _ => continue, // Skip unsupported frames for now
        };

        let mut input_frame = Video::new(Pixel::BGRA, width, height);
        input_frame.data_mut(0).copy_from_slice(data);

        let mut yuv_frame = Video::new(Pixel::YUV420P, width, height); // Initialize yuv_frame here
        sws.run(&input_frame, &mut yuv_frame)?;
        yuv_frame.set_pts(Some(i as i64));

        encoder.send_frame(&yuv_frame)?;
        while encoder.receive_packet(&mut packet).is_ok() {
            packet.set_stream(0);
            packet.rescale_ts((1, fps as i32), stream_time_base);
            packet.write_interleaved(&mut ictx)?;
        }

        if (i + 1) % 50 == 0 {
            log::debug!("Encoded {}/{} frames", i + 1, frames.len());
        }
    }

    // Flush encoder
    encoder.send_eof()?;
    while encoder.receive_packet(&mut packet).is_ok() {
        packet.set_stream(0);
        packet.rescale_ts((1, fps as i32), stream_time_base);
        packet.write_interleaved(&mut ictx)?;
    }

    ictx.write_trailer()?;
    log::info!("Video encoding completed: {:?}", output_path);

    Ok(())
}
