//! End-to-end inspect and render checks.
//!
//! These tests generate short clips with FFmpeg. When `ffmpeg` or `ffprobe`
//! is missing, the test returns without failing so `cargo test` still passes
//! on a machine that only has the Rust toolchain.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use shorts_engine::{Profile, inspect_project, render_project};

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

struct TempProject {
    dir: PathBuf,
}

impl TempProject {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "shorts-engine-pipeline-{}-{}",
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

fn generate_clip(path: &Path, with_audio: bool) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    if with_audio {
        command.args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=12",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100",
            "-t",
            "1",
            "-shortest",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ]);
    } else {
        command.args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x480:rate=24",
            "-t",
            "1",
            "-pix_fmt",
            "yuv420p",
        ]);
    }
    let output = command.arg(path).output().expect("ffmpeg should start");
    assert!(
        output.status.success(),
        "ffmpeg failed to create {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn inspects_and_renders_synthetic_scenes_in_order() {
    if !tools_installed() {
        eprintln!("skipping render pipeline test: ffmpeg or ffprobe is not on PATH");
        return;
    }

    let project = TempProject::new();
    generate_clip(&project.path().join("scenes/hook clip.mp4"), false);
    generate_clip(&project.path().join("scenes/tone.mp4"), true);
    fs::write(
        project.path().join("project.json"),
        r#"{
            "name": "phase-two",
            "scenes": [
                { "id": "silent", "file": "scenes/hook clip.mp4" },
                { "id": "tone", "file": "scenes/tone.mp4" }
            ]
        }"#,
    )
    .unwrap();

    let report = inspect_project(project.path()).unwrap();
    assert_eq!(report.len(), 2);
    assert_eq!(report[0].id.as_deref(), Some("silent"));
    assert_eq!(report[0].info.width, 640);
    assert_eq!(report[0].info.height, 480);
    assert_eq!(report[0].info.video_codec, "h264");
    assert!(!report[0].info.has_audio);
    assert_eq!(report[1].id.as_deref(), Some("tone"));
    assert!(report[1].info.has_audio);
    assert!(report[0].info.duration_seconds > 0.5);
    assert!(report[1].info.duration_seconds > 0.5);

    let text = shorts_engine::format_inspection(&report);
    let silent_at = text.find("scene 1 (silent)").expect("silent scene");
    let tone_at = text.find("scene 2 (tone)").expect("tone scene");
    assert!(silent_at < tone_at, "{text}");

    let rendered = render_project(project.path(), Profile::Preview).unwrap();
    assert_eq!(
        rendered,
        project.path().join("output").join("phase-two-preview.mp4")
    );
    assert!(rendered.is_file());

    let check = TempProject::new();
    fs::copy(&rendered, check.path().join("rendered.mp4")).unwrap();
    fs::write(
        check.path().join("project.json"),
        r#"{ "name": "check", "scenes": [{ "file": "rendered.mp4" }] }"#,
    )
    .unwrap();
    let checked = inspect_project(check.path()).unwrap();
    let info = &checked[0].info;
    assert_eq!(info.width, 1080);
    assert_eq!(info.height, 1920);
    assert_eq!(info.video_codec, "h264");
    assert!((info.frame_rate.as_fps() - 30.0).abs() < 0.05);
    assert!(info.has_audio);
    assert!(
        (1.5..2.8).contains(&info.duration_seconds),
        "duration {}",
        info.duration_seconds
    );
}

#[test]
fn failed_render_does_not_leave_an_output_file() {
    if !tools_installed() {
        eprintln!("skipping failed-render test: ffmpeg or ffprobe is not on PATH");
        return;
    }

    let project = TempProject::new();
    fs::create_dir_all(project.path().join("scenes")).unwrap();
    fs::write(project.path().join("scenes/bad.mp4"), b"not a video").unwrap();
    fs::write(
        project.path().join("project.json"),
        r#"{ "name": "broken", "scenes": [{ "id": "bad", "file": "scenes/bad.mp4" }] }"#,
    )
    .unwrap();

    let err = render_project(project.path(), Profile::Preview).unwrap_err();
    let message = format!("{err:#}");
    assert!(
        message.contains("bad") || message.contains("ffprobe") || message.contains("ffmpeg"),
        "{message}"
    );
    assert!(!project.path().join("output/broken-preview.mp4").exists());
    assert!(
        !project
            .path()
            .join("output/broken-preview.mp4.partial")
            .exists()
    );
}
