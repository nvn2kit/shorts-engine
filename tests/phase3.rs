//! Audio mixing and subtitle burn-in.
//!
//! Clips and tones come from FFmpeg lavfi. The rendered file is checked with
//! ffprobe, a loudness window, or a decoded frame. Tests skip when the tools
//! are not installed. Failure cases start the engine binary so PATH and TMPDIR
//! can point at fixtures.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use shorts_engine::{Profile, render_project};

const BIN: &str = env!("CARGO_BIN_EXE_shorts-engine");

fn tools_installed() -> bool {
    ["ffmpeg", "ffprobe"].into_iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    })
}

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "shorts-engine-phase3-{label}-{}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn ffmpeg(args: &[String]) -> Output {
    Command::new("ffmpeg")
        .args(args)
        .output()
        .expect("ffmpeg should start")
}

fn make_video(path: &Path, color: &str, seconds: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let source = format!("color=c={color}:s=640x360:r=24:d={seconds}");
    let output = ffmpeg(&[
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        source,
        "-pix_fmt".into(),
        "yuv420p".into(),
        path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "video fixture: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn make_tone(path: &Path, frequency: &str, seconds: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let source = format!("sine=frequency={frequency}:sample_rate=48000:duration={seconds}");
    let output = ffmpeg(&[
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        source,
        "-c:a".into(),
        "pcm_s16le".into(),
        path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "tone fixture: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn probe(path: &Path) -> Value {
    let output = Command::new("ffprobe")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ffprobe: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn stream<'a>(info: &'a Value, kind: &str) -> &'a Value {
    info["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|stream| stream["codec_type"] == kind)
        .unwrap_or_else(|| panic!("missing {kind} stream in {info}"))
}

fn number(value: &Value) -> f64 {
    value
        .as_str()
        .and_then(|text| text.parse().ok())
        .or_else(|| value.as_f64())
        .unwrap_or_else(|| panic!("not a number: {value}"))
}

fn assert_shorts(path: &Path, expected_seconds: f64) {
    let info = probe(path);
    let video = stream(&info, "video");
    let audio = stream(&info, "audio");
    assert_eq!(video["codec_name"], "h264");
    assert_eq!(video["width"], 1080);
    assert_eq!(video["height"], 1920);
    assert_eq!(video["avg_frame_rate"], "30/1");
    assert_eq!(audio["codec_name"], "aac");
    let video_duration = number(&video["duration"]);
    let audio_duration = number(&audio["duration"]);
    assert!(
        (video_duration - expected_seconds).abs() < 0.12,
        "video duration {video_duration} expected {expected_seconds}"
    );
    assert!(
        audio_duration <= video_duration + 0.25,
        "audio duration {audio_duration} extends past video {video_duration}"
    );
    assert!(
        audio_duration + 0.05 >= video_duration.min(expected_seconds) * 0.5,
        "audio duration {audio_duration} is unexpectedly short"
    );
}

fn mean_db(path: &Path, start: &str, length: &str) -> f64 {
    let output = ffmpeg(&[
        "-hide_banner".into(),
        "-ss".into(),
        start.into(),
        "-t".into(),
        length.into(),
        "-i".into(),
        path.display().to_string(),
        "-af".into(),
        "volumedetect".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let line = stderr
        .lines()
        .find(|line| line.contains("mean_volume:"))
        .unwrap_or_else(|| panic!("no mean_volume in {stderr}"));
    let value = line
        .split("mean_volume:")
        .nth(1)
        .unwrap()
        .split("dB")
        .next()
        .unwrap()
        .trim();
    if value.contains("inf") {
        -120.0
    } else {
        value.parse().expect(value)
    }
}

fn frame(path: &Path, seconds: &str) -> Vec<u8> {
    let output = ffmpeg(&[
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-ss".into(),
        seconds.into(),
        "-i".into(),
        path.display().to_string(),
        "-frames:v".into(),
        "1".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgb24".into(),
        "-".into(),
    ]);
    assert!(
        output.status.success(),
        "frame: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.len() >= 1080 * 1920 * 3);
    output.stdout
}

fn bright_pixels(frame: &[u8], y0: usize, y1: usize) -> usize {
    let mut count = 0;
    for y in y0..y1 {
        for x in 0..1080 {
            let index = (y * 1080 + x) * 3;
            if frame[index] > 160 && frame[index + 1] > 160 && frame[index + 2] > 160 {
                count += 1;
            }
        }
    }
    count
}

fn render(project: &Path) -> PathBuf {
    match render_project(project, Profile::Preview) {
        Ok(path) => path,
        Err(err) => panic!("render failed: {err:#}"),
    }
}

#[test]
fn renders_a_project_without_audio_or_subtitles() {
    if !tools_installed() {
        eprintln!("skipping phase 3 render: ffmpeg or ffprobe is not on PATH");
        return;
    }
    let scratch = Scratch::new("silent");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "0.6");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "silent",
            "scenes": [{ "file": "scenes/clip.mp4" }]
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 0.6);
    let picture = frame(&output, "0.2");
    assert_eq!(bright_pixels(&picture, 1400, 1800), 0);
}

#[test]
fn renders_voiceover_only() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("voice");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "1.0");
    make_tone(&project.join("audio/voice.wav"), "440", "0.8");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "voice",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": {
                "voiceover": "audio/voice.wav",
                "voiceover_start_ms": 100,
                "voiceover_volume": 1.0
            }
        }),
    );
    let output = render_project(&project, Profile::Production).expect("production render");
    assert_shorts(&output, 1.0);
    assert!(mean_db(&output, "0.15", "0.5") > -35.0);
}

#[test]
fn renders_voiceover_and_background_music() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("bed");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "1.0");
    make_tone(&project.join("audio/voice.wav"), "440", "0.8");
    make_tone(&project.join("audio/bed.wav"), "110", "3.0");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "bed",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": {
                "voiceover": "audio/voice.wav",
                "voiceover_volume": 1.0,
                "music": "audio/bed.wav",
                "music_volume": 0.25
            }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 1.0);
    let info = probe(&output);
    let audio_duration = number(&stream(&info, "audio")["duration"]);
    assert!(
        audio_duration < 1.4,
        "3s music extended the render to {audio_duration}s"
    );
    assert!(mean_db(&output, "0.1", "0.6") > -40.0);
}

#[test]
fn mixes_sound_effects_at_different_timestamps() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("sfx");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "1.4");
    make_tone(&project.join("audio/early.wav"), "880", "0.15");
    make_tone(&project.join("audio/late.wav"), "660", "0.15");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "sfx",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": {
                "effects": [
                    { "file": "audio/early.wav", "start_ms": 0, "volume": 1.0 },
                    { "file": "audio/late.wav", "start_ms": 800, "volume": 1.0 }
                ]
            }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 1.4);
    let early = mean_db(&output, "0.00", "0.12");
    let gap = mean_db(&output, "0.40", "0.20");
    let late = mean_db(&output, "0.82", "0.12");
    assert!(early > gap + 6.0, "early {early} gap {gap}");
    assert!(late > gap + 6.0, "late {late} gap {gap}");
}

#[test]
fn pads_background_music_shorter_than_the_video() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("short-bed");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "1.2");
    make_tone(&project.join("audio/bed.wav"), "220", "0.25");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "short-bed",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": { "music": "audio/bed.wav", "music_volume": 1.0 }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 1.2);
    let audio_duration = number(&stream(&probe(&output), "audio")["duration"]);
    assert!(
        audio_duration > 1.0,
        "short music was not padded to the video: {audio_duration}"
    );
    assert!(mean_db(&output, "0.00", "0.15") > -30.0);
}

#[test]
fn trims_background_music_longer_than_the_video() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("long-bed");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "navy", "0.8");
    make_tone(&project.join("audio/bed.wav"), "180", "4.0");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "long-bed",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": { "music": "audio/bed.wav", "music_volume": 0.8 }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 0.8);
    let audio_duration = number(&stream(&probe(&output), "audio")["duration"]);
    assert!(
        audio_duration < 1.2,
        "4s music extended audio to {audio_duration}s"
    );
    assert!(mean_db(&output, "0.1", "0.4") > -35.0);
}

#[test]
fn fades_background_music_in_and_out() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("fade");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "1.6");
    make_tone(&project.join("audio/bed.wav"), "220", "2.0");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "fade",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": {
                "music": "audio/bed.wav",
                "music_volume": 1.0,
                "music_fade_in_ms": 700,
                "music_fade_out_ms": 500
            }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 1.6);
    let start = mean_db(&output, "0.00", "0.12");
    let middle = mean_db(&output, "0.75", "0.25");
    let end = mean_db(&output, "1.45", "0.12");
    assert!(
        middle > start + 4.0,
        "fade-in start {start} middle {middle}"
    );
    assert!(middle > end + 3.0, "fade-out end {end} middle {middle}");
}

#[test]
fn burns_subtitle_text_into_the_frame() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("subs");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "1.0");
    fs::create_dir_all(project.join("subs")).unwrap();
    fs::write(
        project.join("subs/captions.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nHELLO\n",
    )
    .unwrap();
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "subs",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "subtitles": {
                "file": "subs/captions.srt",
                "font_size": 96,
                "font_color": "white",
                "outline": 2,
                "margin_bottom": 220
            }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 1.0);
    let picture = frame(&output, "0.4");
    let text = bright_pixels(&picture, 1450, 1800);
    let top = bright_pixels(&picture, 0, 200);
    assert!(
        text > 100,
        "subtitle glyphs are not visible: {text} bright pixels"
    );
    assert!(text < 80_000, "subtitle region is a solid block: {text}");
    assert_eq!(top, 0, "subtitle leaked into the top of the frame");
}

#[test]
fn burns_unicode_subtitle_text() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("utf8");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "1.0");
    fs::create_dir_all(project.join("subs")).unwrap();
    fs::write(
        project.join("subs/captions.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\ncafé こんにちは\n",
    )
    .unwrap();
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "utf8",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "subtitles": {
                "file": "subs/captions.srt",
                "font_size": 72,
                "font_color": "#FFFFFF",
                "outline": 2,
                "margin_bottom": 240
            }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 1.0);
    let picture = frame(&output, "0.4");
    let text = bright_pixels(&picture, 1450, 1850);
    assert!(
        text > 80,
        "unicode subtitle is not visible: {text} bright pixels"
    );
}

#[test]
fn renders_paths_with_spaces_and_special_characters() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("paths");
    let project = scratch.path().join("take's #1");
    make_video(&project.join("scenes/hook clip.mp4"), "black", "0.8");
    make_tone(&project.join("audio/my voice.wav"), "440", "0.6");
    fs::create_dir_all(project.join("subs")).unwrap();
    fs::write(
        project.join("subs/captions #1.srt"),
        "1\n00:00:00,000 --> 00:00:00,800\nGO\n",
    )
    .unwrap();
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "paths",
            "scenes": [{ "file": "scenes/hook clip.mp4" }],
            "audio": { "voiceover": "audio/my voice.wav" },
            "subtitles": {
                "file": "subs/captions #1.srt",
                "font_size": 90,
                "margin_bottom": 200
            }
        }),
    );
    let output = render(&project);
    assert_shorts(&output, 0.8);
    assert!(mean_db(&output, "0.1", "0.4") > -35.0);
    let text = bright_pixels(&frame(&output, "0.3"), 1450, 1850);
    assert!(
        text > 40,
        "subtitle in a special path was not visible: {text}"
    );
}

fn run_engine(args: &[&str], path: &Path, tmp: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("PATH", path)
        .env("TMPDIR", tmp)
        .output()
        .expect("shorts-engine should start")
}

fn assert_clean(tmp: &Path, project: &Path) {
    let leftovers: Vec<_> = fs::read_dir(tmp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
    let partials: Vec<_> = walk(project)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".partial"))
        })
        .collect();
    assert!(
        partials.is_empty(),
        "partial output left behind: {partials:?}"
    );
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[cfg(unix)]
fn write_wrapper(dir: &Path, needle: &str, real_ffmpeg: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("ffmpeg");
    let real = real_ffmpeg.display().to_string().replace('\'', r"'\''");
    let body = format!(
        "#!/bin/sh\nfor arg in \"$@\"; do\n  case \"$arg\" in\n    *{needle}*)\n      echo \"forced failure\" >&2\n      exit 1\n      ;;\n  esac\ndone\nexec '{real}' \"$@\"\n"
    );
    fs::write(&script, body).unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).unwrap();
}

#[cfg(unix)]
fn tool_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("{name} not on PATH");
}

#[cfg(unix)]
#[test]
fn ffmpeg_failure_during_mixing_cleans_up() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("mix-fail");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "red", "0.4");
    make_tone(&project.join("audio/voice.wav"), "440", "0.3");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "mixfail",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": { "voiceover": "audio/voice.wav" }
        }),
    );
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_wrapper(&bin_dir, "amix=", &tool_path("ffmpeg"));
    let path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap());
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let rendered = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        Path::new(&path),
        &tmp,
    );
    assert!(!rendered.status.success());
    let stderr = String::from_utf8_lossy(&rendered.stderr);
    assert!(
        stderr.contains("mix audio") || stderr.contains("forced failure"),
        "{stderr}"
    );
    assert!(!project.join("output/mixfail-preview.mp4").exists());
    assert_clean(&tmp, &project);
}

#[cfg(unix)]
#[test]
fn ffmpeg_failure_during_subtitles_cleans_up() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("sub-fail");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "red", "0.4");
    fs::create_dir_all(project.join("subs")).unwrap();
    fs::write(
        project.join("subs/captions.srt"),
        "1\n00:00:00,000 --> 00:00:00,400\nNOPE\n",
    )
    .unwrap();
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "subfail",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "subtitles": { "file": "subs/captions.srt" }
        }),
    );
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_wrapper(&bin_dir, "overlay=", &tool_path("ffmpeg"));
    let path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap());
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let rendered = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        Path::new(&path),
        &tmp,
    );
    assert!(!rendered.status.success());
    let stderr = String::from_utf8_lossy(&rendered.stderr);
    assert!(
        stderr.contains("subtitles") || stderr.contains("forced failure"),
        "{stderr}"
    );
    assert!(!project.join("output/subfail-preview.mp4").exists());
    assert_clean(&tmp, &project);
}

#[cfg(unix)]
#[test]
fn existing_output_stays_unchanged_when_mixing_would_fail() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("keep");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "red", "0.4");
    make_tone(&project.join("audio/voice.wav"), "440", "0.3");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "keep",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": { "voiceover": "audio/voice.wav" }
        }),
    );
    let destination = project.join("output/keep-preview.mp4");
    fs::create_dir_all(destination.parent().unwrap()).unwrap();
    fs::write(&destination, b"keep-me-safe").unwrap();
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_wrapper(&bin_dir, "amix=", &tool_path("ffmpeg"));
    let path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap());
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let rendered = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        Path::new(&path),
        &tmp,
    );
    assert!(!rendered.status.success());
    let stderr = String::from_utf8_lossy(&rendered.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    assert!(
        !stderr.contains("forced failure"),
        "mixing started before the existing output was protected: {stderr}"
    );
    assert_eq!(fs::read(&destination).unwrap(), b"keep-me-safe");
    assert_clean(&tmp, &project);
}

#[cfg(unix)]
#[test]
fn successful_mix_removes_temporary_files() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("clean");
    let project = scratch.path().join("proj");
    make_video(&project.join("scenes/clip.mp4"), "black", "0.4");
    make_tone(&project.join("audio/voice.wav"), "440", "0.3");
    write_json(
        &project.join("project.json"),
        &json!({
            "name": "clean",
            "scenes": [{ "file": "scenes/clip.mp4" }],
            "audio": { "voiceover": "audio/voice.wav" }
        }),
    );
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let rendered = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        Path::new(&std::env::var("PATH").unwrap()),
        &tmp,
    );
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    assert!(project.join("output/clean-preview.mp4").is_file());
    assert_clean(&tmp, &project);
}
