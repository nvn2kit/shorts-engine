//! Turn a validated project into one vertical MP4.
//!
//! The renderer decides profile settings, scene order, and where the finished
//! file goes. `ffmpeg` only builds and runs the commands it is given.
//!
//! Finished output is written to a partial file in the destination directory
//! and renamed into place. An existing output file is left untouched.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::config::{self, scene_label};
use crate::ffmpeg::{self, MixTrack, OverlayCue, TrackRole, VideoSpec};
use crate::subtitles::{self, DrawStyle};
use crate::validator;

const OUTPUT_WIDTH: u32 = 1080;
const OUTPUT_HEIGHT: u32 = 1920;
const OUTPUT_FPS: u32 = 30;

/// Encode speed and bitrate. Both profiles use the same frame size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Preview,
    Production,
}

impl Profile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Production => "production",
        }
    }

    fn video_spec(self) -> VideoSpec {
        let (preset, video_bitrate, audio_bitrate) = match self {
            Self::Preview => ("veryfast", "4M", "128k"),
            Self::Production => ("medium", "12M", "192k"),
        };
        VideoSpec {
            width: OUTPUT_WIDTH,
            height: OUTPUT_HEIGHT,
            fps: OUTPUT_FPS,
            video_bitrate: video_bitrate.to_string(),
            audio_bitrate: audio_bitrate.to_string(),
            preset: preset.to_string(),
        }
    }
}

/// Render `project_dir` and return the finished MP4 path.
pub fn render_project(project_dir: &Path, profile: Profile) -> Result<PathBuf> {
    let config = validator::validate_project(project_dir)?;
    let destination = output_path(project_dir, &config.name, profile);
    ensure_output_available(&destination)?;

    let work = WorkDir::create()?;
    let normalized = normalize_scenes(project_dir, &config.scenes, &work, profile)?;
    let staged = work.path.join("combined.mp4");
    concatenate(&normalized, &work.path.join("concat.txt"), &staged)?;
    let timeline = ffmpeg::probe_file(&staged).context("could not inspect the joined scenes")?;
    let finished = mix_and_burn(project_dir, &config, profile, &staged, &timeline, &work)?;
    verify_output(&finished, timeline.video_duration_seconds)?;
    publish_output(&finished, &destination)?;
    Ok(destination)
}

fn mix_and_burn(
    project_dir: &Path,
    config: &config::ProjectConfig,
    profile: Profile,
    combined: &Path,
    timeline: &ffmpeg::MediaInfo,
    work: &WorkDir,
) -> Result<PathBuf> {
    let mix = collect_mix(
        project_dir,
        config.audio.as_ref(),
        timeline.video_duration_seconds,
    )?;
    let overlays = collect_overlays(project_dir, config.subtitles.as_ref(), work)?;
    if mix.is_empty() && overlays.is_empty() {
        return Ok(combined.to_path_buf());
    }

    let output = work.path.join("finished.mp4");
    let spec = profile.video_spec();
    let args = ffmpeg::finish_args(&ffmpeg::FinishRequest {
        input: combined,
        output: &output,
        duration_seconds: timeline.video_duration_seconds,
        spec: &spec,
        mix: &mix,
        overlays: &overlays,
    })?;
    let step = match (mix.is_empty(), overlays.is_empty()) {
        (false, false) => "failed to mix audio and burn subtitles",
        (true, false) => "failed to burn subtitles",
        _ => "failed to mix audio",
    };
    ffmpeg::run(ffmpeg::FFMPEG, &args).context(step)?;
    Ok(output)
}

fn collect_mix(
    project_dir: &Path,
    audio: Option<&config::AudioConfig>,
    video_duration: f64,
) -> Result<Vec<MixTrack>> {
    let Some(audio) = audio else {
        return Ok(Vec::new());
    };
    let mut tracks = Vec::new();
    if let Some(path) = &audio.voiceover {
        tracks.push(MixTrack {
            path: validator::resolve_project_path(project_dir, path),
            role: TrackRole::Voice,
            start_ms: milliseconds(audio.voiceover_start_ms, "voiceover start time")?,
            volume: audio.voiceover_volume,
            source_duration_seconds: video_duration,
            fade_in_ms: 0,
            fade_out_ms: 0,
        });
    }
    if let Some(path) = &audio.music {
        let resolved = validator::resolve_project_path(project_dir, path);
        let source_duration = if audio.music_fade_in_ms > 0 || audio.music_fade_out_ms > 0 {
            ffmpeg::probe_duration(&resolved).context("could not read background music duration")?
        } else {
            video_duration
        };
        tracks.push(MixTrack {
            path: resolved,
            role: TrackRole::Music,
            start_ms: milliseconds(audio.music_start_ms, "music start time")?,
            volume: audio.music_volume,
            source_duration_seconds: source_duration,
            fade_in_ms: milliseconds(audio.music_fade_in_ms, "music fade-in")?,
            fade_out_ms: milliseconds(audio.music_fade_out_ms, "music fade-out")?,
        });
    }
    for effect in &audio.effects {
        tracks.push(MixTrack {
            path: validator::resolve_project_path(project_dir, &effect.file),
            role: TrackRole::Effect,
            start_ms: milliseconds(effect.start_ms, "sound effect start time")?,
            volume: effect.volume,
            source_duration_seconds: video_duration,
            fade_in_ms: 0,
            fade_out_ms: 0,
        });
    }
    Ok(tracks)
}

fn collect_overlays(
    project_dir: &Path,
    subtitles: Option<&config::SubtitleConfig>,
    work: &WorkDir,
) -> Result<Vec<OverlayCue>> {
    let Some(subtitles) = subtitles else {
        return Ok(Vec::new());
    };
    let path = validator::resolve_project_path(project_dir, &subtitles.file);
    let text = fs::read_to_string(&path)
        .with_context(|| format!("failed to read subtitles {}", path.display()))?;
    let cues = subtitles::parse_srt(&text).context("invalid subtitle file")?;
    if cues.is_empty() {
        return Ok(Vec::new());
    }
    let resolved_font = subtitles
        .font_file
        .as_ref()
        .map(|configured| validator::resolve_project_path(project_dir, configured));
    let font = subtitles::resolve_font(resolved_font.as_deref())?;
    let color = subtitles::parse_font_color(&subtitles.font_color)?;
    let placed = subtitles::render_cues(
        &font,
        &cues,
        DrawStyle {
            font_size: subtitles.font_size as f32,
            color,
            outline: subtitles.outline,
            margin_bottom: subtitles.margin_bottom,
        },
        OUTPUT_WIDTH,
        OUTPUT_HEIGHT,
        &work.path,
    )?;
    Ok(placed
        .into_iter()
        .map(|cue| OverlayCue {
            path: cue.path,
            x: cue.x,
            y: cue.y,
            start_seconds: cue.start_seconds,
            end_seconds: cue.end_seconds,
        })
        .collect())
}

fn milliseconds(value: i64, label: &str) -> Result<u64> {
    u64::try_from(value).with_context(|| format!("{label} must not be negative"))
}

fn verify_output(path: &Path, expected_video_duration: f64) -> Result<()> {
    let info = ffmpeg::probe_file(path).context("could not verify the rendered file")?;
    if info.width != OUTPUT_WIDTH || info.height != OUTPUT_HEIGHT {
        bail!(
            "rendered video is {}x{}, expected {OUTPUT_WIDTH}x{OUTPUT_HEIGHT}",
            info.width,
            info.height
        );
    }
    if info.video_codec != "h264" {
        bail!(
            "rendered video codec is {}, expected h264",
            info.video_codec
        );
    }
    let fps = info.frame_rate.as_fps();
    if (fps - f64::from(OUTPUT_FPS)).abs() > 0.05 {
        bail!("rendered frame rate is {fps:.3}, expected {OUTPUT_FPS}");
    }
    if !info.has_audio {
        bail!("rendered video has no audio stream");
    }
    let audio_codec = info.audio_codec.as_deref().unwrap_or("missing");
    if audio_codec != "aac" {
        bail!("rendered audio codec is {audio_codec}, expected aac");
    }
    if (info.video_duration_seconds - expected_video_duration).abs() > 0.15 {
        bail!(
            "rendered video duration {:.3}s does not match the scene timeline {:.3}s",
            info.video_duration_seconds,
            expected_video_duration
        );
    }
    if let Some(audio_duration) = info.audio_duration_seconds
        && audio_duration > info.video_duration_seconds + 0.25
    {
        bail!(
            "rendered audio duration {audio_duration:.3}s is longer than the video {:.3}s",
            info.video_duration_seconds
        );
    }
    Ok(())
}

fn normalize_scenes(
    project_dir: &Path,
    scenes: &[crate::config::Scene],
    work: &WorkDir,
    profile: Profile,
) -> Result<Vec<PathBuf>> {
    let spec = profile.video_spec();
    let mut normalized = Vec::with_capacity(scenes.len());
    for (index, scene) in scenes.iter().enumerate() {
        let input = validator::resolve_project_path(project_dir, &scene.file);
        let label = scene_label(index, scene.id.as_deref());
        let info = ffmpeg::probe_file(&input)
            .with_context(|| format!("could not inspect {label} before rendering"))?;
        let output = work.path.join(format!("scene-{index:03}.mp4"));
        let args = ffmpeg::normalize_args(
            &input,
            &output,
            &spec,
            info.has_audio,
            info.duration_seconds,
        );
        ffmpeg::run(ffmpeg::FFMPEG, &args)
            .with_context(|| format!("failed to normalize {label}"))?;
        normalized.push(output);
    }
    Ok(normalized)
}

fn concatenate(segments: &[PathBuf], list_path: &Path, staged: &Path) -> Result<()> {
    fs::write(list_path, ffmpeg::concat_list(segments))
        .with_context(|| format!("failed to write {}", list_path.display()))?;
    let args = ffmpeg::concat_args(list_path, staged);
    ffmpeg::run(ffmpeg::FFMPEG, &args).context("failed to concatenate scenes")
}

pub(crate) fn output_path(project_dir: &Path, project_name: &str, profile: Profile) -> PathBuf {
    project_dir.join("output").join(format!(
        "{}-{}.mp4",
        sanitize_file_stem(project_name),
        profile.as_str()
    ))
}

fn ensure_output_available(path: &Path) -> Result<()> {
    if path.exists() {
        bail!(
            "output already exists: {} (remove it before rendering again)",
            path.display()
        );
    }
    Ok(())
}

/// Copy the finished render next to the destination, then rename it.
///
/// The rename stays inside one directory, so it still works when the system
/// temp directory is on another drive. The existing destination is never opened
/// for writing.
fn publish_output(staged: &Path, destination: &Path) -> Result<()> {
    ensure_output_available(destination)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    let partial = partial_path(destination);
    if partial.exists() {
        fs::remove_file(&partial)
            .with_context(|| format!("failed to remove leftover {}", partial.display()))?;
    }
    if let Err(err) = fs::copy(staged, &partial) {
        let _ = fs::remove_file(&partial);
        return Err(err)
            .with_context(|| format!("failed to write rendered file to {}", partial.display()));
    }
    if destination.exists() {
        let _ = fs::remove_file(&partial);
        bail!(
            "output already exists: {} (remove it before rendering again)",
            destination.display()
        );
    }
    if let Err(err) = fs::rename(&partial, destination) {
        let _ = fs::remove_file(&partial);
        return Err(err).with_context(|| {
            format!(
                "failed to move rendered file into {}",
                destination.display()
            )
        });
    }
    Ok(())
}

fn partial_path(destination: &Path) -> PathBuf {
    let mut name = destination.as_os_str().to_owned();
    name.push(".partial");
    PathBuf::from(name)
}

fn sanitize_file_stem(name: &str) -> String {
    let mut stem: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    while stem.ends_with([' ', '.']) {
        stem.pop();
    }
    if stem.is_empty() || stem.chars().all(|ch| ch == '_' || ch == ' ') {
        "project".to_string()
    } else {
        stem
    }
}

struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    fn create() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "shorts-engine-{}-{}-{n}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&path)
            .with_context(|| format!("failed to create working directory {}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    struct TempProject {
        dir: PathBuf,
    }

    impl TempProject {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "shorts-engine-render-{}-{}",
                std::process::id(),
                n
            ));
            fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }

        fn path(&self) -> &Path {
            &self.dir
        }
    }

    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn profiles_share_the_shorts_frame_and_differ_in_bitrate() {
        let preview = Profile::Preview.video_spec();
        let production = Profile::Production.video_spec();

        assert_eq!(preview.width, 1080);
        assert_eq!(preview.height, 1920);
        assert_eq!(preview.fps, 30);
        assert_eq!(production.width, 1080);
        assert_eq!(production.height, 1920);
        assert_eq!(production.fps, 30);
        assert_eq!(preview.preset, "veryfast");
        assert_eq!(preview.video_bitrate, "4M");
        assert_eq!(preview.audio_bitrate, "128k");
        assert_eq!(production.preset, "medium");
        assert_eq!(production.video_bitrate, "12M");
        assert_eq!(production.audio_bitrate, "192k");
    }

    #[test]
    fn output_path_uses_the_project_name_and_profile() {
        let path = output_path(Path::new("projects/demo"), "obby-fail", Profile::Production);
        assert_eq!(
            path,
            PathBuf::from("projects/demo/output/obby-fail-production.mp4")
        );
    }

    #[test]
    fn output_path_replaces_unsafe_characters() {
        let path = output_path(Path::new("proj"), "a/b:c", Profile::Preview);
        assert_eq!(path, PathBuf::from("proj/output/a_b_c-preview.mp4"));

        let blank = output_path(Path::new("proj"), "...", Profile::Preview);
        assert_eq!(
            blank.file_name().and_then(|name| name.to_str()),
            Some("project-preview.mp4")
        );
        let reserved = output_path(Path::new("proj"), "***", Profile::Preview);
        assert_eq!(
            reserved.file_name().and_then(|name| name.to_str()),
            Some("project-preview.mp4")
        );
    }

    #[test]
    fn publish_output_moves_a_finished_file_into_place() {
        let dir = TempProject::new();
        let staged = dir.path().join("staged.mp4");
        fs::write(&staged, b"video").unwrap();
        let destination = dir.path().join("output").join("done.mp4");

        publish_output(&staged, &destination).unwrap();

        assert_eq!(fs::read(&destination).unwrap(), b"video");
        assert!(!partial_path(&destination).exists());
    }

    #[test]
    fn publish_output_leaves_an_existing_file_untouched() {
        let dir = TempProject::new();
        let staged = dir.path().join("staged.mp4");
        fs::write(&staged, b"new").unwrap();
        let destination = dir.path().join("done.mp4");
        fs::write(&destination, b"old").unwrap();

        let err = publish_output(&staged, &destination).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(fs::read(&destination).unwrap(), b"old");
        assert!(!partial_path(&destination).exists());
    }

    #[test]
    fn does_not_overwrite_an_existing_render() {
        let project = TempProject::new();
        fs::create_dir_all(project.path().join("scenes")).unwrap();
        fs::write(project.path().join("scenes/a.mp4"), b"scene").unwrap();
        fs::write(
            project.path().join("project.json"),
            br#"{"name":"keep-me","scenes":[{"file":"scenes/a.mp4"}]}"#,
        )
        .unwrap();
        let destination = output_path(project.path(), "keep-me", Profile::Preview);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, b"keep").unwrap();

        let err = render_project(project.path(), Profile::Preview).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(fs::read(&destination).unwrap(), b"keep");
    }
}
