//! Check that a project directory is safe to hand to a later render step.
//!
//! The validator does not render video. It confirms the directory, the
//! manifest, the required fields, and every referenced file.
//!
//! File checks are collected and reported together. A missing scene and a
//! missing music file both show up in one run.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::config::{
    self, MAX_FADE_MS, MAX_FONT_SIZE, MAX_MARGIN_BOTTOM, MAX_OUTLINE, MAX_START_MS, MAX_VOLUME,
    MIN_FONT_SIZE, ProjectConfig,
};
use crate::subtitles;

/// Load `project_dir/project.json` and check the project.
///
/// `Result` is Rust's normal way to return either a value (`Ok`) or a
/// failure (`Err`). The `?` operator returns early on `Err`.
pub fn validate_project(project_dir: &Path) -> Result<ProjectConfig> {
    if !project_dir.exists() {
        bail!("project directory not found: {}", project_dir.display());
    }
    if !project_dir.is_dir() {
        bail!("project path is not a directory: {}", project_dir.display());
    }

    let manifest = project_dir.join("project.json");
    if !manifest.is_file() {
        bail!("project.json not found in {}", project_dir.display());
    }

    let config = config::load_project_file(&manifest)?;
    let issues = collect_issues(project_dir, &config);
    if !issues.is_empty() {
        bail!(
            "project validation failed:\n{}",
            issues
                .iter()
                .map(|issue| format!("- {issue}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    Ok(config)
}

fn collect_issues(project_dir: &Path, config: &ProjectConfig) -> Vec<String> {
    let mut issues = Vec::new();

    if config.name.trim().is_empty() {
        issues.push("name must not be empty".to_string());
    }
    if config.scenes.is_empty() {
        issues.push("scenes must contain at least one scene".to_string());
    }

    for (index, scene) in config.scenes.iter().enumerate() {
        let label = match scene.id.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => format!("scene {} ({id}) file", index + 1),
            _ => format!("scene {} file", index + 1),
        };
        check_asset(project_dir, &scene.file, &label, &mut issues);
    }

    if let Some(audio) = &config.audio {
        if let Some(path) = &audio.voiceover {
            check_asset(project_dir, path, "voiceover file", &mut issues);
        }
        check_volume("voiceover", audio.voiceover_volume, &mut issues);
        check_ms(
            "voiceover start time",
            audio.voiceover_start_ms,
            MAX_START_MS,
            &mut issues,
        );
        if let Some(path) = &audio.music {
            check_asset(project_dir, path, "music file", &mut issues);
        }
        check_volume("music", audio.music_volume, &mut issues);
        check_ms(
            "music start time",
            audio.music_start_ms,
            MAX_START_MS,
            &mut issues,
        );
        check_ms(
            "music fade-in",
            audio.music_fade_in_ms,
            MAX_FADE_MS,
            &mut issues,
        );
        check_ms(
            "music fade-out",
            audio.music_fade_out_ms,
            MAX_FADE_MS,
            &mut issues,
        );
        for (index, effect) in audio.effects.iter().enumerate() {
            let label = format!("sound effect {} file", index + 1);
            check_asset(project_dir, &effect.file, &label, &mut issues);
            check_volume(
                &format!("sound effect {}", index + 1),
                effect.volume,
                &mut issues,
            );
            check_ms(
                &format!("sound effect {} start time", index + 1),
                effect.start_ms,
                MAX_START_MS,
                &mut issues,
            );
        }
    }

    if let Some(subtitles) = &config.subtitles {
        check_subtitles(project_dir, subtitles, &mut issues);
    }

    issues
}

fn check_subtitles(
    project_dir: &Path,
    subtitles: &config::SubtitleConfig,
    issues: &mut Vec<String>,
) {
    check_asset(project_dir, &subtitles.file, "subtitle file", issues);
    if !subtitles.file.as_os_str().is_empty() && !is_srt(&subtitles.file) {
        issues.push(format!(
            "subtitle file must be an .srt file: {}",
            subtitles.file.display()
        ));
    }
    if !(MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&subtitles.font_size) {
        issues.push(format!(
            "subtitle font size must be between {MIN_FONT_SIZE} and {MAX_FONT_SIZE} pixels, got {}",
            subtitles.font_size
        ));
    }
    if subtitles.outline > MAX_OUTLINE {
        issues.push(format!(
            "subtitle outline must be between 0 and {MAX_OUTLINE} pixels, got {}",
            subtitles.outline
        ));
    }
    if subtitles.margin_bottom > MAX_MARGIN_BOTTOM {
        issues.push(format!(
            "subtitle margin_bottom must be between 0 and {MAX_MARGIN_BOTTOM} pixels, got {}",
            subtitles.margin_bottom
        ));
    }
    if subtitles::parse_font_color(&subtitles.font_color).is_err() {
        issues.push(format!(
            "subtitle font color '{}' is not a known name or #RGB/#RRGGBB/#RRGGBBAA hex",
            subtitles.font_color
        ));
    }
    if let Some(font) = &subtitles.font_file {
        check_asset(project_dir, font, "subtitle font", issues);
        if !font.as_os_str().is_empty() && !is_font_file(font) {
            issues.push(format!(
                "subtitle font must be a .ttf or .otf file: {}",
                font.display()
            ));
        }
    } else if subtitles::resolve_font(None).is_err() {
        issues.push(
            "no font available for subtitles; set subtitles.font_file to a .ttf or .otf file"
                .to_string(),
        );
    }

    let resolved = resolve_project_path(project_dir, &subtitles.file);
    if resolved.is_file() && is_srt(&subtitles.file) {
        match std::fs::read_to_string(&resolved) {
            Ok(text) => {
                if let Err(err) = subtitles::parse_srt(&text) {
                    issues.push(format!("subtitle file: {err}"));
                }
            }
            Err(err) => issues.push(format!(
                "subtitle file is not valid UTF-8: {} ({err})",
                resolved.display()
            )),
        }
    }
}

fn check_volume(label: &str, volume: f64, issues: &mut Vec<String>) {
    if !volume.is_finite() || !(0.0..=MAX_VOLUME).contains(&volume) {
        issues.push(format!(
            "{label} volume must be between 0.0 and {MAX_VOLUME}, got {volume}"
        ));
    }
}

fn check_ms(label: &str, value: i64, max: i64, issues: &mut Vec<String>) {
    if !(0..=max).contains(&value) {
        issues.push(format!(
            "{label} must be between 0 and {max} milliseconds, got {value}"
        ));
    }
}

fn is_srt(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("srt"))
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf"))
}

fn check_asset(project_dir: &Path, configured: &Path, label: &str, issues: &mut Vec<String>) {
    if configured.as_os_str().is_empty() {
        issues.push(format!("{label} path is empty"));
        return;
    }

    let resolved = resolve_project_path(project_dir, configured);
    if resolved.is_dir() {
        issues.push(format!(
            "{label} is a directory, expected a file: {}",
            resolved.display()
        ));
    } else if !resolved.is_file() {
        issues.push(format!("{label} not found: {}", resolved.display()));
    }
}

/// Relative paths are resolved from the project directory.
/// Absolute paths are used as given, on both macOS and Windows.
pub(crate) fn resolve_project_path(project_dir: &Path, configured: &Path) -> PathBuf {
    if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        project_dir.join(configured)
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
            let dir =
                std::env::temp_dir().join(format!("shorts-engine-{}-{}", std::process::id(), n));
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

    fn write_manifest(project: &TempProject, json: &str) {
        fs::write(project.path().join("project.json"), json).unwrap();
    }

    fn touch(project: &TempProject, relative: &str) {
        let path = project.path().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"placeholder").unwrap();
    }

    #[test]
    fn accepts_a_complete_project() {
        let project = TempProject::new();
        touch(&project, "scenes/hook.mp4");
        touch(&project, "scenes/payoff.mp4");
        touch(&project, "audio/voice.wav");
        touch(&project, "audio/bed.mp3");
        write_manifest(
            &project,
            r#"{
                "name": "obby-fail",
                "scenes": [
                    { "id": "hook", "file": "scenes/hook.mp4" },
                    { "file": "scenes/payoff.mp4" }
                ],
                "audio": {
                    "voiceover": "audio/voice.wav",
                    "music": "audio/bed.mp3"
                }
            }"#,
        );

        let config = validate_project(project.path()).unwrap();
        assert_eq!(config.name, "obby-fail");
        assert_eq!(config.scenes.len(), 2);
    }

    #[test]
    fn accepts_a_project_without_audio() {
        let project = TempProject::new();
        touch(&project, "scenes/only.mp4");
        write_manifest(
            &project,
            r#"{ "name": "silent", "scenes": [{ "file": "scenes/only.mp4" }] }"#,
        );

        let config = validate_project(project.path()).unwrap();
        assert!(config.audio.is_none());
    }

    #[test]
    fn rejects_a_missing_directory() {
        let missing = std::env::temp_dir().join(format!(
            "shorts-engine-missing-{}-{}",
            std::process::id(),
            std::process::id()
        ));
        let err = validate_project(&missing).unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
    }

    #[test]
    fn rejects_a_path_that_is_not_a_directory() {
        let project = TempProject::new();
        let file_path = project.path().join("not-a-dir");
        fs::write(&file_path, b"file").unwrap();

        let err = validate_project(&file_path).unwrap_err();
        assert!(err.to_string().contains("not a directory"), "{err}");
    }

    #[test]
    fn rejects_a_missing_manifest() {
        let project = TempProject::new();
        let err = validate_project(project.path()).unwrap_err();
        assert!(err.to_string().contains("project.json"), "{err}");
    }

    #[test]
    fn rejects_an_empty_name_and_empty_scene_list() {
        let project = TempProject::new();
        write_manifest(&project, r#"{ "name": "   ", "scenes": [] }"#);

        let err = validate_project(project.path()).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("name must not be empty"), "{message}");
        assert!(
            message.contains("scenes must contain at least one scene"),
            "{message}"
        );
    }

    #[test]
    fn reports_missing_scene_and_audio_files_together() {
        let project = TempProject::new();
        write_manifest(
            &project,
            r#"{
                "name": "broken",
                "scenes": [
                    { "id": "hook", "file": "scenes/missing.mp4" }
                ],
                "audio": { "music": "audio/missing.mp3" }
            }"#,
        );

        let err = validate_project(project.path()).unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("scene 1 (hook) file not found"),
            "{message}"
        );
        assert!(message.contains("music file not found"), "{message}");
        assert!(
            !message.contains("voiceover"),
            "voiceover was not configured: {message}"
        );
    }

    #[test]
    fn rejects_an_empty_scene_path() {
        let project = TempProject::new();
        write_manifest(
            &project,
            r#"{ "name": "demo", "scenes": [{ "file": "" }] }"#,
        );

        let err = validate_project(project.path()).unwrap_err();
        assert!(err.to_string().contains("path is empty"), "{err}");
    }

    #[test]
    fn rejects_a_scene_path_that_is_a_directory() {
        let project = TempProject::new();
        fs::create_dir_all(project.path().join("scenes/clip.mp4")).unwrap();
        write_manifest(
            &project,
            r#"{ "name": "demo", "scenes": [{ "file": "scenes/clip.mp4" }] }"#,
        );

        let err = validate_project(project.path()).unwrap_err();
        assert!(err.to_string().contains("is a directory"), "{err}");
    }

    #[test]
    fn resolves_an_absolute_scene_path() {
        let project = TempProject::new();
        let clip = project.path().join("clip.mp4");
        fs::write(&clip, b"placeholder").unwrap();
        // Build the JSON with serde so backslashes in a Windows path stay valid.
        let json = serde_json::json!({
            "name": "demo",
            "scenes": [{ "file": clip }]
        });
        write_manifest(&project, &json.to_string());

        assert!(validate_project(project.path()).is_ok());
    }

    #[test]
    fn accepts_audio_effects_and_subtitles() {
        let project = TempProject::new();
        touch(&project, "scenes/a.mp4");
        touch(&project, "audio/voice.wav");
        touch(&project, "audio/bed.mp3");
        touch(&project, "audio/hit.wav");
        touch(&project, "audio/cheer.wav");
        touch(&project, "subs/captions.srt");
        fs::write(
            project.path().join("subs/captions.srt"),
            "1\n00:00:00,000 --> 00:00:01,000\nHello café\n",
        )
        .unwrap();
        write_manifest(
            &project,
            r#"{
                "name": "mixed",
                "scenes": [{ "file": "scenes/a.mp4" }],
                "audio": {
                    "voiceover": "audio/voice.wav",
                    "music": "audio/bed.mp3",
                    "effects": [
                        { "file": "audio/hit.wav", "start_ms": 100 },
                        { "file": "audio/cheer.wav", "start_ms": 800, "volume": 0.5 }
                    ]
                },
                "subtitles": { "file": "subs/captions.srt" }
            }"#,
        );

        assert!(validate_project(project.path()).is_ok());
    }

    #[test]
    fn reports_missing_effect_and_subtitle_files() {
        let project = TempProject::new();
        touch(&project, "scenes/a.mp4");
        write_manifest(
            &project,
            r#"{
                "name": "broken",
                "scenes": [{ "file": "scenes/a.mp4" }],
                "audio": {
                    "effects": [{ "file": "audio/missing.wav" }]
                },
                "subtitles": { "file": "subs/missing.srt" }
            }"#,
        );

        let message = validate_project(project.path()).unwrap_err().to_string();
        assert!(
            message.contains("sound effect 1 file not found"),
            "{message}"
        );
        assert!(message.contains("subtitle file not found"), "{message}");
    }

    #[test]
    fn rejects_invalid_volume_timestamp_and_fade() {
        let project = TempProject::new();
        touch(&project, "scenes/a.mp4");
        touch(&project, "audio/voice.wav");
        touch(&project, "audio/bed.mp3");
        write_manifest(
            &project,
            r#"{
                "name": "broken",
                "scenes": [{ "file": "scenes/a.mp4" }],
                "audio": {
                    "voiceover": "audio/voice.wav",
                    "voiceover_volume": 5,
                    "voiceover_start_ms": -5,
                    "music": "audio/bed.mp3",
                    "music_fade_in_ms": 120000,
                    "effects": [{ "file": "audio/voice.wav", "volume": -0.2 }]
                }
            }"#,
        );

        let message = validate_project(project.path()).unwrap_err().to_string();
        assert!(message.contains("voiceover volume"), "{message}");
        assert!(message.contains("voiceover start time"), "{message}");
        assert!(message.contains("music fade-in"), "{message}");
        assert!(message.contains("sound effect 1 volume"), "{message}");
    }

    #[test]
    fn rejects_invalid_subtitle_settings() {
        let project = TempProject::new();
        touch(&project, "scenes/a.mp4");
        touch(&project, "subs/captions.txt");
        write_manifest(
            &project,
            r#"{
                "name": "broken",
                "scenes": [{ "file": "scenes/a.mp4" }],
                "subtitles": {
                    "file": "subs/captions.txt",
                    "font_size": 4,
                    "font_color": "nope",
                    "outline": 20,
                    "margin_bottom": 5000
                }
            }"#,
        );

        let message = validate_project(project.path()).unwrap_err().to_string();
        assert!(message.contains("must be an .srt file"), "{message}");
        assert!(message.contains("font size"), "{message}");
        assert!(message.contains("font color"), "{message}");
        assert!(message.contains("outline"), "{message}");
        assert!(message.contains("margin_bottom"), "{message}");
    }

    #[test]
    fn rejects_a_subtitle_file_with_a_bad_timestamp() {
        let project = TempProject::new();
        touch(&project, "scenes/a.mp4");
        fs::create_dir_all(project.path().join("subs")).unwrap();
        fs::write(
            project.path().join("subs/captions.srt"),
            "1\n00:00:02,000 --> 00:00:01,000\nToo soon\n",
        )
        .unwrap();
        write_manifest(
            &project,
            r#"{
                "name": "broken",
                "scenes": [{ "file": "scenes/a.mp4" }],
                "subtitles": { "file": "subs/captions.srt" }
            }"#,
        );

        let message = validate_project(project.path()).unwrap_err().to_string();
        assert!(message.contains("subtitle file"), "{message}");
        assert!(message.contains("ends before it starts"), "{message}");
    }
}
