//! Load a shorts project from `project.json`.
//!
//! Serde generates the JSON parser from these structs (`Deserialize`).
//! Parsing answers "does this JSON match the expected shape?". It does not
//! check that scene or audio files exist on disk. That check lives in
//! `validator`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;

/// A shorts project loaded from `project.json`.
///
/// `deny_unknown_fields` makes a typo such as `"scene"` fail immediately
/// instead of being ignored.
///
/// `PartialEq` is used instead of `Eq` because volume fields are `f64`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    /// Human-readable project name. Must not be empty.
    pub name: String,
    /// Scene clips, in playback order. Must contain at least one scene.
    pub scenes: Vec<Scene>,
    /// Voiceover, music, and sound effects. Absent means no extra audio.
    ///
    /// `Option` means the value may be missing. `#[serde(default)]` tells
    /// Serde to use `None` when the JSON object omits `audio`. Without it,
    /// Serde treats a missing field as an error even for `Option`.
    #[serde(default)]
    pub audio: Option<AudioConfig>,
    /// Burned-in SRT subtitles. Absent means the picture is left unchanged.
    #[serde(default)]
    pub subtitles: Option<SubtitleConfig>,
}

/// One scene clip referenced by the project.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// Optional label used in validation messages.
    #[serde(default)]
    pub id: Option<String>,
    /// Path to the scene file, relative to the project directory unless absolute.
    pub file: PathBuf,
}

/// Optional narration, music, and sound effects.
///
/// A missing `audio` object, or an object that leaves every file unset, keeps
/// the scene audio only. Volumes are linear gains: `1.0` is unity, `0.0` is
/// silent, and `2.0` is the maximum. Times are milliseconds from the start of
/// the joined video.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioConfig {
    /// Narration file. Checked only when set.
    #[serde(default)]
    pub voiceover: Option<PathBuf>,
    /// When the narration starts, in milliseconds. Default `0`.
    #[serde(default)]
    pub voiceover_start_ms: i64,
    /// Linear narration gain. Default `1.0`. Allowed range `0.0` to `2.0`.
    #[serde(default = "default_voice_volume")]
    pub voiceover_volume: f64,
    /// Background music file. Checked only when set.
    #[serde(default)]
    pub music: Option<PathBuf>,
    /// When the music starts, in milliseconds. Default `0`.
    #[serde(default)]
    pub music_start_ms: i64,
    /// Linear music gain. Default `0.25`, so narration stays in front.
    /// Allowed range `0.0` to `2.0`.
    #[serde(default = "default_music_volume")]
    pub music_volume: f64,
    /// Music fade-in length, in milliseconds. Default `0` (no fade).
    /// Allowed range `0` to `60000`.
    #[serde(default)]
    pub music_fade_in_ms: i64,
    /// Music fade-out length, in milliseconds. Default `0` (no fade).
    /// Allowed range `0` to `60000`. The fade ends when the music ends or
    /// when the video ends, whichever comes first.
    #[serde(default)]
    pub music_fade_out_ms: i64,
    /// Sound effects mixed at their own timestamps. Default empty.
    #[serde(default)]
    pub effects: Vec<SoundEffect>,
}

/// One sound effect mixed onto the joined video.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundEffect {
    /// Audio file. Relative to the project directory unless absolute.
    pub file: PathBuf,
    /// When the effect starts, in milliseconds. Default `0`.
    #[serde(default)]
    pub start_ms: i64,
    /// Linear effect gain. Default `0.8`. Allowed range `0.0` to `2.0`.
    #[serde(default = "default_effect_volume")]
    pub volume: f64,
}

/// SRT subtitles burned into the picture.
///
/// `font_size` and `margin_bottom` are pixels in the 1080x1920 frame.
/// `outline` is the black stroke thickness in pixels. `font_color` is a name
/// (`white`, `black`, `yellow`, `red`, `green`, `blue`, `cyan`, `magenta`,
/// `orange`) or hex (`#RGB`, `#RRGGBB`, `#RRGGBBAA`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubtitleConfig {
    /// Path to a `.srt` file. Relative to the project directory unless absolute.
    pub file: PathBuf,
    /// Glyph size in pixels. Default `48`. Allowed range `8` to `128`.
    #[serde(default = "default_font_size")]
    pub font_size: u32,
    /// Fill color. Default `"white"`.
    #[serde(default = "default_font_color")]
    pub font_color: String,
    /// Black outline thickness in pixels. Default `2`. Allowed range `0` to `8`.
    #[serde(default = "default_outline")]
    pub outline: u32,
    /// Gap between the bottom of the text and the bottom of the frame, in
    /// pixels. Default `160`. Allowed range `0` to `1800`.
    #[serde(default = "default_margin_bottom")]
    pub margin_bottom: u32,
    /// Optional `.ttf` or `.otf` font. When omitted, a common system font is used.
    #[serde(default)]
    pub font_file: Option<PathBuf>,
}

pub(crate) const MAX_VOLUME: f64 = 2.0;
pub(crate) const MAX_START_MS: i64 = 3_600_000;
pub(crate) const MAX_FADE_MS: i64 = 60_000;
pub(crate) const MIN_FONT_SIZE: u32 = 8;
pub(crate) const MAX_FONT_SIZE: u32 = 128;
pub(crate) const MAX_OUTLINE: u32 = 8;
pub(crate) const MAX_MARGIN_BOTTOM: u32 = 1800;

fn default_voice_volume() -> f64 {
    1.0
}

fn default_music_volume() -> f64 {
    0.25
}

fn default_effect_volume() -> f64 {
    0.8
}

fn default_font_size() -> u32 {
    48
}

fn default_font_color() -> String {
    "white".to_string()
}

fn default_outline() -> u32 {
    2
}

fn default_margin_bottom() -> u32 {
    160
}

/// Label used in inspect and render errors. `index` is zero-based.
pub(crate) fn scene_label(index: usize, id: Option<&str>) -> String {
    match id.map(str::trim) {
        Some(id) if !id.is_empty() => format!("scene {} ({id})", index + 1),
        _ => format!("scene {}", index + 1),
    }
}

/// Parse project JSON from text.
///
/// The serde error is included in the message. `Result::to_string` shows only
/// the outer error, so the useful detail has to live in that message.
pub(crate) fn parse_project_config(json: &str) -> Result<ProjectConfig> {
    serde_json::from_str(json).map_err(|err| anyhow!("invalid project.json: {err}"))
}

/// Read and parse a `project.json` file.
pub(crate) fn load_project_file(path: &Path) -> Result<ProjectConfig> {
    let json =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    parse_project_config(&json).map_err(|err| anyhow!("failed to parse {}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_project() {
        let config = parse_project_config(
            r#"{
                "name": "demo",
                "scenes": [{ "file": "scenes/a.mp4" }]
            }"#,
        )
        .unwrap();

        assert_eq!(
            config,
            ProjectConfig {
                name: "demo".to_string(),
                scenes: vec![Scene {
                    id: None,
                    file: PathBuf::from("scenes/a.mp4"),
                }],
                audio: None,
                subtitles: None,
            }
        );
    }

    #[test]
    fn parses_optional_scene_id_and_audio() {
        let config = parse_project_config(
            r#"{
                "name": "demo",
                "scenes": [{ "id": "hook", "file": "scenes/hook.mp4" }],
                "audio": {
                    "voiceover": "audio/voice.wav",
                    "music": "audio/bed.mp3"
                }
            }"#,
        )
        .unwrap();

        assert_eq!(config.scenes[0].id.as_deref(), Some("hook"));
        let audio = config.audio.expect("audio should be present");
        assert_eq!(audio.voiceover, Some(PathBuf::from("audio/voice.wav")));
        assert_eq!(audio.music, Some(PathBuf::from("audio/bed.mp3")));
    }

    #[test]
    fn parses_audio_with_only_one_track() {
        let config = parse_project_config(
            r#"{
                "name": "demo",
                "scenes": [{ "file": "scenes/a.mp4" }],
                "audio": { "voiceover": "audio/voice.wav" }
            }"#,
        )
        .unwrap();

        let audio = config.audio.expect("audio should be present");
        assert_eq!(audio.voiceover, Some(PathBuf::from("audio/voice.wav")));
        assert!(audio.music.is_none());
        assert_eq!(audio.voiceover_volume, 1.0);
        assert_eq!(audio.music_volume, 0.25);
        assert!(audio.effects.is_empty());
        assert!(config.subtitles.is_none());
    }

    #[test]
    fn parses_mix_levels_effects_and_subtitles() {
        let config = parse_project_config(
            r##"{
                "name": "demo",
                "scenes": [{ "file": "scenes/a.mp4" }],
                "audio": {
                    "voiceover": "audio/voice.wav",
                    "voiceover_start_ms": 200,
                    "voiceover_volume": 1.2,
                    "music": "audio/bed.mp3",
                    "music_volume": 0.2,
                    "music_fade_in_ms": 300,
                    "music_fade_out_ms": 400,
                    "effects": [
                        { "file": "audio/hit.wav", "start_ms": 500 },
                        { "file": "audio/cheer.wav", "start_ms": 1200, "volume": 0.5 }
                    ]
                },
                "subtitles": {
                    "file": "subs/captions.srt",
                    "font_size": 64,
                    "font_color": "#FFFFFF",
                    "outline": 3,
                    "margin_bottom": 220
                }
            }"##,
        )
        .unwrap();

        let audio = config.audio.expect("audio");
        assert_eq!(audio.voiceover_start_ms, 200);
        assert_eq!(audio.voiceover_volume, 1.2);
        assert_eq!(audio.music_fade_in_ms, 300);
        assert_eq!(audio.music_fade_out_ms, 400);
        assert_eq!(audio.effects.len(), 2);
        assert_eq!(audio.effects[0].volume, 0.8);
        assert_eq!(audio.effects[1].start_ms, 1200);
        let subtitles = config.subtitles.expect("subtitles");
        assert_eq!(subtitles.file, PathBuf::from("subs/captions.srt"));
        assert_eq!(subtitles.font_size, 64);
        assert_eq!(subtitles.margin_bottom, 220);
        assert!(subtitles.font_file.is_none());
    }

    #[test]
    fn keeps_a_negative_timestamp_for_validation() {
        let config = parse_project_config(
            r#"{
                "name": "demo",
                "scenes": [{ "file": "a.mp4" }],
                "audio": { "voiceover_start_ms": -5 }
            }"#,
        )
        .unwrap();
        let audio = config.audio.expect("audio");
        assert_eq!(audio.voiceover_start_ms, -5);
    }

    #[test]
    fn missing_name_is_an_error() {
        let err = parse_project_config(r#"{"scenes":[{"file":"a.mp4"}]}"#).unwrap_err();
        assert!(err.to_string().contains("name"), "{err}");
    }

    #[test]
    fn missing_scenes_is_an_error() {
        let err = parse_project_config(r#"{"name":"demo"}"#).unwrap_err();
        assert!(err.to_string().contains("scenes"), "{err}");
    }

    #[test]
    fn missing_scene_file_is_an_error() {
        let err = parse_project_config(r#"{"name":"demo","scenes":[{}]}"#).unwrap_err();
        assert!(err.to_string().contains("file"), "{err}");
    }

    #[test]
    fn invalid_json_is_an_error() {
        let err = parse_project_config("{").unwrap_err();
        assert!(err.to_string().contains("invalid project.json"), "{err}");
    }

    #[test]
    fn unknown_field_is_an_error() {
        let err =
            parse_project_config(r#"{"name":"demo","scenes":[{"file":"a.mp4"}],"extra":true}"#)
                .unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
    }

    #[test]
    fn loads_project_file_from_disk() {
        let dir = std::env::temp_dir().join(format!(
            "shorts-engine-config-{}-{}",
            std::process::id(),
            unique_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.json");
        fs::write(
            &path,
            r#"{"name":"from-disk","scenes":[{"file":"scenes/a.mp4"}]}"#,
        )
        .unwrap();

        let config = load_project_file(&path).unwrap();
        assert_eq!(config.name, "from-disk");

        let _ = fs::remove_dir_all(dir);
    }

    fn unique_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
}
