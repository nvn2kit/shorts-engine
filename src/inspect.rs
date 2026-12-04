//! Report the real measurements of each scene.
//!
//! Inspect loads the same project file as `validate`, then asks `ffmpeg`
//! to probe every scene in `project.json` order.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::config::scene_label;
use crate::ffmpeg::{self, FrameRate, MediaInfo};
use crate::validator;

/// One probed scene, in project order.
#[derive(Debug, Clone)]
pub struct SceneInspection {
    /// One-based position in `project.json`.
    pub index: usize,
    pub id: Option<String>,
    /// Path as written in `project.json`.
    pub file: PathBuf,
    pub info: MediaInfo,
}

/// Probe every scene. The first probe failure stops the command.
pub fn inspect_project(project_dir: &Path) -> Result<Vec<SceneInspection>> {
    let config = validator::validate_project(project_dir)?;
    let mut reports = Vec::with_capacity(config.scenes.len());
    for (index, scene) in config.scenes.iter().enumerate() {
        let resolved = validator::resolve_project_path(project_dir, &scene.file);
        let label = scene_label(index, scene.id.as_deref());
        let info = ffmpeg::probe_file(&resolved)
            .with_context(|| format!("could not inspect {label} ({})", resolved.display()))?;
        reports.push(SceneInspection {
            index: index + 1,
            id: scene.id.clone(),
            file: scene.file.clone(),
            info,
        });
    }
    Ok(reports)
}

/// Plain-text report printed by the `inspect` command.
pub fn format_inspection(scenes: &[SceneInspection]) -> String {
    let mut report = String::new();
    for (offset, scene) in scenes.iter().enumerate() {
        if offset > 0 {
            report.push('\n');
        }
        push_line(
            &mut report,
            &scene_label(scene.index - 1, scene.id.as_deref()),
        );
        push_line(&mut report, &format!("  file: {}", scene.file.display()));
        push_line(
            &mut report,
            &format!("  resolution: {}x{}", scene.info.width, scene.info.height),
        );
        push_line(
            &mut report,
            &format!("  duration: {:.3}s", scene.info.duration_seconds),
        );
        push_line(
            &mut report,
            &format!("  frame rate: {}", format_fps(scene.info.frame_rate)),
        );
        push_line(&mut report, &format!("  codec: {}", scene.info.video_codec));
    }
    report
}

fn format_fps(rate: FrameRate) -> String {
    if rate.denominator != 0 && rate.numerator.is_multiple_of(rate.denominator) {
        format!("{}", rate.numerator / rate.denominator)
    } else {
        format!("{:.2}", rate.as_fps())
    }
}

fn push_line(report: &mut String, line: &str) {
    report.push_str(line);
    report.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_scene_measurements() {
        let scenes = vec![SceneInspection {
            index: 1,
            id: Some("hook".to_string()),
            file: PathBuf::from("scenes/hook.mp4"),
            info: MediaInfo {
                width: 640,
                height: 480,
                duration_seconds: 1.5,
                video_duration_seconds: 1.5,
                frame_rate: FrameRate {
                    numerator: 30,
                    denominator: 1,
                },
                video_codec: "h264".to_string(),
                has_audio: false,
                audio_codec: None,
                audio_duration_seconds: None,
            },
        }];
        let text = format_inspection(&scenes);
        assert!(text.contains("scene 1 (hook)\n"), "{text}");
        assert!(text.contains("file: scenes/hook.mp4"), "{text}");
        assert!(text.contains("resolution: 640x480"), "{text}");
        assert!(text.contains("duration: 1.500s"), "{text}");
        assert!(text.contains("frame rate: 30\n"), "{text}");
        assert!(text.contains("codec: h264"), "{text}");
    }

    #[test]
    fn formats_fractional_frame_rates() {
        assert_eq!(
            format_fps(FrameRate {
                numerator: 30000,
                denominator: 1001
            }),
            "29.97"
        );
        assert_eq!(
            format_fps(FrameRate {
                numerator: 24,
                denominator: 1
            }),
            "24"
        );
    }
}
