//! Check a finished MP4 against the shorts output contract.
//!
//! QC reads container and stream metadata with FFprobe. It does not watch the
//! picture, score speech, or measure clipping.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::ffmpeg::{self, RawProbe, RawStream};

const EXPECTED_WIDTH: u32 = 1080;
const EXPECTED_HEIGHT: u32 = 1920;
const EXPECTED_FPS: f64 = 30.0;
const FPS_TOLERANCE: f64 = 0.05;

/// What `qc` should require beyond the fixed shorts frame.
#[derive(Debug, Clone)]
pub struct QcOptions {
    /// Shorts renders always have an audio stream, including silent ones.
    pub expect_audio: bool,
    /// When set, the container duration must land within `duration_tolerance_seconds`.
    pub expected_duration_seconds: Option<f64>,
    pub duration_tolerance_seconds: f64,
}

impl Default for QcOptions {
    fn default() -> Self {
        Self {
            expect_audio: true,
            expected_duration_seconds: None,
            duration_tolerance_seconds: 0.25,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QcStatus {
    Pass,
    Fail,
}

/// Metadata for one elementary stream.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StreamMetadata {
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f64>,
    pub duration_seconds: Option<f64>,
}

/// Result of checking one file. A failed check list is empty on pass.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QualityReport {
    pub status: QcStatus,
    pub failed_checks: Vec<String>,
    pub container: Option<String>,
    pub video: Option<StreamMetadata>,
    pub audio: Option<StreamMetadata>,
    pub duration_seconds: Option<f64>,
    pub file_size_bytes: u64,
}

impl QualityReport {
    pub fn passed(&self) -> bool {
        self.status == QcStatus::Pass
    }
}

/// Probe `path` and check the shorts contract.
///
/// A missing file or a missing ffprobe binary is an error. A file that exists
/// but does not meet the contract is a failed report.
pub fn check_video(path: &Path, options: &QcOptions) -> Result<QualityReport> {
    if !path.exists() {
        bail!("video file not found: {}", path.display());
    }
    if path.is_dir() {
        bail!("video path is a directory: {}", path.display());
    }
    let file_size_bytes = fs::metadata(path)
        .with_context(|| format!("failed to read {}", path.display()))?
        .len();
    let probe = match ffmpeg::probe_raw(path) {
        Ok(probe) => Ok(probe),
        Err(err) => Err(format!("{err:#}")),
    };
    Ok(assess(file_size_bytes, probe.as_ref(), options))
}

pub(crate) fn assess(
    file_size_bytes: u64,
    probe: Result<&RawProbe, &String>,
    options: &QcOptions,
) -> QualityReport {
    let mut failed = Vec::new();
    if file_size_bytes == 0 {
        failed.push("file size is 0 bytes".to_string());
    }

    let (container, video, audio, duration) = match probe {
        Ok(probe) => {
            let video_stream = probe.streams.iter().find(|stream| {
                stream.codec_type.as_deref() == Some("video") && !stream.attached_pic
            });
            let audio_stream = probe
                .streams
                .iter()
                .find(|stream| stream.codec_type.as_deref() == Some("audio"));
            if probe.format_name.as_deref().is_none_or(str::is_empty) {
                failed.push("container format is missing".to_string());
            } else if !is_mp4(probe.format_name.as_deref().unwrap_or("")) {
                failed.push(format!(
                    "container format is {}, expected mp4",
                    probe.format_name.as_deref().unwrap_or("unknown")
                ));
            }
            match video_stream {
                None => failed.push("video stream is missing".to_string()),
                Some(stream) => check_video_stream(stream, &mut failed),
            }
            match audio_stream {
                Some(stream) => check_audio_stream(stream, &mut failed),
                None if options.expect_audio => {
                    failed.push("audio stream is missing".to_string());
                }
                None => {}
            }
            let duration = probe
                .duration_seconds
                .or_else(|| video_stream.and_then(|stream| stream.duration_seconds));
            check_duration(duration, options, &mut failed);
            (
                probe.format_name.clone(),
                video_stream.map(stream_metadata),
                audio_stream.map(stream_metadata),
                duration,
            )
        }
        Err(err) => {
            failed.push(format!("metadata probe failed: {err}"));
            (None, None, None, None)
        }
    };

    let status = if failed.is_empty() {
        QcStatus::Pass
    } else {
        QcStatus::Fail
    };
    QualityReport {
        status,
        failed_checks: failed,
        container,
        video,
        audio,
        duration_seconds: duration,
        file_size_bytes,
    }
}

/// Text report for the `qc` command.
pub fn format_qc(path: &Path, report: &QualityReport) -> String {
    let mut text = String::new();
    let label = match report.status {
        QcStatus::Pass => "PASS",
        QcStatus::Fail => "FAIL",
    };
    text.push_str(&format!("{label} {}\n", path.display()));
    for check in &report.failed_checks {
        text.push_str(&format!("- {check}\n"));
    }
    text.push_str(&format!(
        "container: {}\n",
        report.container.as_deref().unwrap_or("unknown")
    ));
    text.push_str(&format!(
        "video: {}\n",
        format_stream(report.video.as_ref())
    ));
    text.push_str(&format!(
        "audio: {}\n",
        format_stream(report.audio.as_ref())
    ));
    match report.duration_seconds {
        Some(duration) => text.push_str(&format!("duration: {duration:.3}s\n")),
        None => text.push_str("duration: unknown\n"),
    }
    text.push_str(&format!("size: {} bytes\n", report.file_size_bytes));
    text
}

fn check_video_stream(stream: &RawStream, failed: &mut Vec<String>) {
    match stream.codec_name.as_deref() {
        Some(codec) if codec.eq_ignore_ascii_case("h264") => {}
        Some(codec) => failed.push(format!("video codec is {codec}, expected h264")),
        None => failed.push("video codec is missing".to_string()),
    }
    match (stream.width, stream.height) {
        (Some(width), Some(height)) if width == EXPECTED_WIDTH && height == EXPECTED_HEIGHT => {}
        (Some(width), Some(height)) => failed.push(format!(
            "resolution is {width}x{height}, expected {EXPECTED_WIDTH}x{EXPECTED_HEIGHT}"
        )),
        _ => failed.push(format!(
            "resolution is missing, expected {EXPECTED_WIDTH}x{EXPECTED_HEIGHT}"
        )),
    }
    match stream.frame_rate.map(crate::ffmpeg::FrameRate::as_fps) {
        Some(fps) if (fps - EXPECTED_FPS).abs() <= FPS_TOLERANCE => {}
        Some(fps) => failed.push(format!("frame rate is {fps:.3}, expected {EXPECTED_FPS}")),
        None => failed.push(format!("frame rate is missing, expected {EXPECTED_FPS}")),
    }
}

fn check_audio_stream(stream: &RawStream, failed: &mut Vec<String>) {
    match stream.codec_name.as_deref() {
        Some(codec) if codec.eq_ignore_ascii_case("aac") => {}
        Some(codec) => failed.push(format!("audio codec is {codec}, expected aac")),
        None => failed.push("audio codec is missing".to_string()),
    }
}

fn check_duration(duration: Option<f64>, options: &QcOptions, failed: &mut Vec<String>) {
    let Some(duration) = duration else {
        failed.push("duration is missing".to_string());
        return;
    };
    if !duration.is_finite() || duration <= 0.0 {
        failed.push(format!("duration {duration:.3}s is not usable"));
        return;
    }
    if let Some(expected) = options.expected_duration_seconds {
        let tolerance = options.duration_tolerance_seconds.abs();
        if (duration - expected).abs() > tolerance {
            failed.push(format!(
                "duration {duration:.3}s is outside {expected:.3}s ± {tolerance:.3}s"
            ));
        }
    }
}

fn is_mp4(format_name: &str) -> bool {
    format_name
        .split(',')
        .any(|part| part.trim().eq_ignore_ascii_case("mp4"))
}

fn stream_metadata(stream: &RawStream) -> StreamMetadata {
    StreamMetadata {
        codec: stream.codec_name.clone(),
        width: stream.width,
        height: stream.height,
        frame_rate: stream.frame_rate.map(crate::ffmpeg::FrameRate::as_fps),
        duration_seconds: stream.duration_seconds,
    }
}

fn format_stream(stream: Option<&StreamMetadata>) -> String {
    let Some(stream) = stream else {
        return "none".to_string();
    };
    let codec = stream.codec.as_deref().unwrap_or("unknown");
    match (stream.width, stream.height, stream.frame_rate) {
        (Some(width), Some(height), Some(fps)) => format!("{codec} {width}x{height} {fps:.3} fps"),
        _ => codec.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::{FrameRate, RawStream};

    fn video(codec: &str, width: u32, height: u32, fps: u32) -> RawStream {
        RawStream {
            codec_type: Some("video".to_string()),
            codec_name: Some(codec.to_string()),
            width: Some(width),
            height: Some(height),
            frame_rate: Some(FrameRate {
                numerator: fps,
                denominator: 1,
            }),
            duration_seconds: Some(1.0),
            sample_rate: None,
            channels: None,
            attached_pic: false,
        }
    }

    fn audio(codec: &str) -> RawStream {
        RawStream {
            codec_type: Some("audio".to_string()),
            codec_name: Some(codec.to_string()),
            width: None,
            height: None,
            frame_rate: None,
            duration_seconds: Some(1.0),
            sample_rate: Some(48_000),
            channels: Some(2),
            attached_pic: false,
        }
    }

    fn probe(streams: Vec<RawStream>) -> RawProbe {
        RawProbe {
            format_name: Some("mov,mp4,m4a,3gp,3g2,mj2".to_string()),
            duration_seconds: Some(1.0),
            streams,
        }
    }

    #[test]
    fn passes_a_shorts_file() {
        let raw = probe(vec![video("h264", 1080, 1920, 30), audio("aac")]);
        let report = assess(1200, Ok(&raw), &QcOptions::default());
        assert!(report.passed(), "{:?}", report.failed_checks);
        assert_eq!(
            report.video.as_ref().unwrap().codec.as_deref(),
            Some("h264")
        );
        assert_eq!(report.audio.as_ref().unwrap().codec.as_deref(), Some("aac"));
        assert_eq!(report.file_size_bytes, 1200);
    }

    #[test]
    fn fails_wrong_resolution_codec_and_missing_audio() {
        let raw = probe(vec![video("mpeg4", 640, 480, 24)]);
        let report = assess(800, Ok(&raw), &QcOptions::default());
        assert_eq!(report.status, QcStatus::Fail);
        let text = report.failed_checks.join("\n");
        assert!(text.contains("resolution is 640x480"), "{text}");
        assert!(text.contains("video codec is mpeg4"), "{text}");
        assert!(text.contains("frame rate is 24"), "{text}");
        assert!(text.contains("audio stream is missing"), "{text}");
    }

    #[test]
    fn fails_a_duration_outside_tolerance() {
        let raw = probe(vec![video("h264", 1080, 1920, 30), audio("aac")]);
        let options = QcOptions {
            expected_duration_seconds: Some(3.0),
            duration_tolerance_seconds: 0.1,
            ..QcOptions::default()
        };
        let report = assess(800, Ok(&raw), &options);
        let text = report.failed_checks.join("\n");
        assert!(text.contains("outside"), "{text}");
    }

    #[test]
    fn fails_an_empty_file_and_a_probe_error() {
        let err = "ffprobe failed".to_string();
        let report = assess(0, Err(&err), &QcOptions::default());
        let text = report.failed_checks.join("\n");
        assert!(text.contains("file size is 0"), "{text}");
        assert!(text.contains("metadata probe failed"), "{text}");
    }
}
