//! Project scaffolding, asset catalog, and scene mapping.
//!
//! Media fixtures come from FFmpeg lavfi. Tests that need FFmpeg skip when
//! the tools are not installed. The other tests still run.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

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
        let dir = std::env::temp_dir().join(format!(
            "shorts-engine-assets-cli-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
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

fn engine(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("shorts-engine should start")
}

fn text(output: &Output) -> String {
    format!(
        "status: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn initializes_a_template_and_refuses_to_replace_it() {
    let scratch = Scratch::new("init");
    let project = scratch.path().join("night watch");
    let created = engine(&[
        "init",
        project.to_str().unwrap(),
        "--name",
        "night watch",
        "--template",
        "horror",
    ]);
    assert!(created.status.success(), "{}", text(&created));
    for folder in [
        "characters",
        "scenes",
        "audio",
        "subtitles",
        "thumbnails",
        "output",
    ] {
        assert!(project.join(folder).is_dir(), "{folder}");
    }
    let project_json = fs::read(project.join("project.json")).unwrap();
    let manifest = fs::read(project.join("manifest.json")).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&project_json).unwrap();
    assert_eq!(parsed["name"], "night watch");
    assert_eq!(parsed["scenes"][0]["id"], "hook");
    assert_eq!(parsed["scenes"][1]["id"], "clue");
    assert_eq!(parsed["scenes"][2]["id"], "reveal");
    assert!(parsed.get("audio").is_none());
    fs::write(project.join("scenes/hook.mp4"), b"keep").unwrap();
    fs::write(project.join("scenes/clue.mp4"), b"keep").unwrap();
    fs::write(project.join("scenes/reveal.mp4"), b"keep").unwrap();
    let validated = engine(&["validate", project.to_str().unwrap()]);
    assert!(validated.status.success(), "{}", text(&validated));

    let again = engine(&[
        "init",
        project.to_str().unwrap(),
        "--name",
        "other",
        "--template",
        "funny",
    ]);
    assert!(!again.status.success(), "{}", text(&again));
    assert_eq!(
        fs::read(project.join("project.json")).unwrap(),
        project_json
    );
    assert_eq!(fs::read(project.join("manifest.json")).unwrap(), manifest);
    assert_eq!(fs::read(project.join("scenes/hook.mp4")).unwrap(), b"keep");
}

#[test]
fn keeps_a_legacy_project_valid_without_creating_a_manifest() {
    let scratch = Scratch::new("legacy");
    let project = scratch.path().join("old");
    fs::create_dir_all(project.join("scenes")).unwrap();
    fs::write(project.join("scenes/a.mp4"), b"legacy").unwrap();
    let json = "{\n  \"name\": \"legacy\",\n  \"scenes\": [{ \"file\": \"scenes/a.mp4\" }]\n}\n";
    fs::write(project.join("project.json"), json).unwrap();
    let validated = engine(&["validate", project.to_str().unwrap()]);
    assert!(validated.status.success(), "{}", text(&validated));
    let verified = engine(&["assets", "verify", project.to_str().unwrap()]);
    assert!(!verified.status.success(), "{}", text(&verified));
    let stdout = String::from_utf8_lossy(&verified.stdout);
    assert!(stdout.contains("manifest: not found"), "{stdout}");
    assert!(stdout.contains("scenes/a.mp4"), "{stdout}");
    assert!(!project.join("manifest.json").exists());
    assert_eq!(
        fs::read(project.join("project.json")).unwrap(),
        json.as_bytes()
    );
    assert_eq!(fs::read(project.join("scenes/a.mp4")).unwrap(), b"legacy");
}

#[test]
fn cli_verify_reports_duplicates_without_changing_files() {
    let scratch = Scratch::new("dupes");
    let project = scratch.path().join("demo");
    let created = engine(&[
        "init",
        project.to_str().unwrap(),
        "--name",
        "demo",
        "--template",
        "funny",
    ]);
    assert!(created.status.success(), "{}", text(&created));
    let outside = scratch.path().join("incoming");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("take a.mp4"), b"same-bytes").unwrap();
    fs::write(outside.join("take b.mp4"), b"same-bytes").unwrap();
    for file in ["take a.mp4", "take b.mp4"] {
        let imported = engine(&[
            "assets",
            "import",
            project.to_str().unwrap(),
            "--type",
            "scene_video",
            "--file",
            outside.join(file).to_str().unwrap(),
        ]);
        assert!(imported.status.success(), "{}", text(&imported));
    }
    fs::write(project.join("scenes/loose.mp4"), b"loose").unwrap();
    let project_json = fs::read(project.join("project.json")).unwrap();
    let kept = fs::read(project.join("scenes/take a.mp4")).unwrap();
    let verified = engine(&["assets", "verify", project.to_str().unwrap()]);
    assert!(!verified.status.success(), "{}", text(&verified));
    let stdout = String::from_utf8_lossy(&verified.stdout);
    assert!(stdout.contains("scenes/loose.mp4"), "{stdout}");
    assert!(stdout.contains("scenes/take a.mp4"), "{stdout}");
    assert!(stdout.contains("scenes/take b.mp4"), "{stdout}");
    assert!(stdout.contains("missing scenes:"), "{stdout}");
    assert_eq!(
        fs::read(project.join("project.json")).unwrap(),
        project_json
    );
    assert_eq!(fs::read(project.join("scenes/take a.mp4")).unwrap(), kept);
    assert_eq!(
        fs::read(project.join("scenes/loose.mp4")).unwrap(),
        b"loose"
    );
}

#[test]
fn inspects_imported_video_and_audio_and_maps_scenes() {
    if !tools_installed() {
        eprintln!("skipping asset media inspection: ffmpeg or ffprobe is not on PATH");
        return;
    }
    let scratch = Scratch::new("media");
    let project = scratch.path().join("short");
    let created = engine(&[
        "init",
        project.to_str().unwrap(),
        "--name",
        "short",
        "--template",
        "survival",
    ]);
    assert!(created.status.success(), "{}", text(&created));
    let project_json = fs::read(project.join("project.json")).unwrap();

    let video = scratch.path().join("café hook.mp4");
    let audio = scratch.path().join("bed tone.wav");
    make_video(&video);
    make_tone(&audio);
    let video_bytes = fs::read(&video).unwrap();
    let audio_bytes = fs::read(&audio).unwrap();

    let imported = engine(&[
        "assets",
        "import",
        project.to_str().unwrap(),
        "--type",
        "scene_video",
        "--file",
        video.to_str().unwrap(),
        "--scene",
        "setup",
        "--description",
        "downloaded clip",
    ]);
    assert!(imported.status.success(), "{}", text(&imported));
    let voiced = engine(&[
        "assets",
        "import",
        project.to_str().unwrap(),
        "--type",
        "background_music",
        "--file",
        audio.to_str().unwrap(),
    ]);
    assert!(voiced.status.success(), "{}", text(&voiced));

    let inspection = engine(&["assets", "inspect", project.to_str().unwrap()]);
    assert!(inspection.status.success(), "{}", text(&inspection));
    let stdout = String::from_utf8_lossy(&inspection.stdout);
    assert!(stdout.contains("1080x1920"), "{stdout}");
    assert!(stdout.contains("h264"), "{stdout}");
    assert!(stdout.contains("pcm_s16le"), "{stdout}");
    assert!(stdout.contains("48000"), "{stdout}");
    assert!(stdout.contains("scenes/café hook.mp4"), "{stdout}");
    assert!(stdout.contains("audio/bed tone.wav"), "{stdout}");

    let scenes = engine(&["scenes", project.to_str().unwrap()]);
    let scene_text = String::from_utf8_lossy(&scenes.stdout);
    let setup = scene_text.find("scene 1 (setup)").expect(&scene_text);
    let attempt = scene_text.find("scene 2 (attempt)").expect(&scene_text);
    let result = scene_text.find("scene 3 (result)").expect(&scene_text);
    assert!(setup < attempt && attempt < result, "{scene_text}");
    let setup_block = &scene_text[setup..attempt];
    assert!(setup_block.contains("assets: café_hook"), "{setup_block}");
    assert!(
        scene_text[attempt..result].contains("status: missing"),
        "{scene_text}"
    );
    assert!(!scenes.status.success(), "{}", text(&scenes));

    let portrait = scratch.path().join("host.png");
    fs::write(&portrait, b"png-bytes").unwrap();
    let character = engine(&[
        "characters",
        "add",
        project.to_str().unwrap(),
        "--id",
        "host",
        "--name",
        "Host",
        "--image",
        portrait.to_str().unwrap(),
        "--notes",
        "organization only",
    ]);
    assert!(character.status.success(), "{}", text(&character));
    assert_eq!(
        fs::read(project.join("characters/host.png")).unwrap(),
        b"png-bytes"
    );

    let listed = engine(&["assets", "list", project.to_str().unwrap()]);
    assert!(listed.status.success(), "{}", text(&listed));
    assert!(String::from_utf8_lossy(&listed.stdout).contains("host  Host"));

    assert_eq!(
        fs::read(project.join("project.json")).unwrap(),
        project_json
    );
    assert_eq!(fs::read(&video).unwrap(), video_bytes);
    assert_eq!(fs::read(&audio).unwrap(), audio_bytes);
    assert_eq!(
        fs::read(project.join("scenes/café hook.mp4")).unwrap(),
        video_bytes
    );
    assert!(project.join("scenes/café hook.mp4").is_file());
    assert!(project.join("audio/bed tone.wav").is_file());
}

fn make_video(path: &Path) {
    let output = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=1080x1920:r=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "0.5",
            "-shortest",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            path.to_str().unwrap(),
        ])
        .output()
        .expect("ffmpeg should start");
    assert!(
        output.status.success(),
        "video fixture: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn make_tone(path: &Path) {
    let output = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:sample_rate=48000:duration=0.4",
            "-c:a",
            "pcm_s16le",
            path.to_str().unwrap(),
        ])
        .output()
        .expect("ffmpeg should start");
    assert!(
        output.status.success(),
        "tone fixture: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
