//! One production run: scaffold, import, render, QC, publish, and analytics.
//!
//! Media comes from FFmpeg lavfi. The test skips the render when FFmpeg or
//! FFprobe is missing. Help and version still run. Nothing here calls an AI
//! service or YouTube.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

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
            "shorts-engine-release-{label}-{}-{}",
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

fn must_ok(output: &Output) {
    assert!(output.status.success(), "{}", text(output));
}

fn ffmpeg(args: &[String]) -> Output {
    Command::new("ffmpeg")
        .args(args)
        .output()
        .expect("ffmpeg should start")
}

fn make_video(path: &Path, color: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let source = format!("color=c={color}:s=1080x1920:r=30:d=0.5");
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
        "-c:v".into(),
        "libx264".into(),
        path.display().to_string(),
    ]);
    assert!(
        output.status.success(),
        "video fixture {}: {}",
        path.display(),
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
        "tone fixture {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write_png(path: &Path, width: u32, height: u32) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let pixels = vec![40_u8; width as usize * height as usize * 3];
        writer.write_image_data(&pixels).unwrap();
    }
    fs::write(path, encoded).unwrap();
}

fn arg(path: &Path) -> String {
    path.to_str()
        .expect("test path should be utf-8")
        .to_string()
}

#[test]
fn help_version_and_error_exit_codes_are_consistent() {
    let version = engine(&["version"]);
    must_ok(&version);
    let version_text = String::from_utf8_lossy(&version.stdout);
    assert!(version_text.contains("shorts-engine"));
    assert!(version_text.contains(env!("CARGO_PKG_VERSION")));

    let help = engine(&["--help"]);
    must_ok(&help);
    let help_text = String::from_utf8_lossy(&help.stdout);
    for command in [
        "init",
        "validate",
        "inspect",
        "render",
        "batch",
        "qc",
        "assets",
        "characters",
        "scenes",
        "publish",
        "analytics",
        "version",
    ] {
        assert!(help_text.contains(command), "help missing {command}");
    }

    for command in [
        "init",
        "validate",
        "inspect",
        "render",
        "batch",
        "qc",
        "assets",
        "characters",
        "scenes",
        "publish",
        "analytics",
    ] {
        let output = engine(&[command, "--help"]);
        must_ok(&output);
        assert!(
            !String::from_utf8_lossy(&output.stdout).is_empty(),
            "{command} help was empty"
        );
    }

    let missing = engine(&[]);
    assert_eq!(missing.status.code(), Some(2), "{}", text(&missing));

    let bad_render = engine(&["render", "projects/missing"]);
    assert_eq!(bad_render.status.code(), Some(2), "{}", text(&bad_render));

    let bad_validate = engine(&["validate", "projects/does-not-exist"]);
    assert_eq!(
        bad_validate.status.code(),
        Some(1),
        "{}",
        text(&bad_validate)
    );
    assert!(String::from_utf8_lossy(&bad_validate.stderr).starts_with("error:"));

    let bad_qc = engine(&["qc", "missing-file.mp4"]);
    assert_eq!(bad_qc.status.code(), Some(1), "{}", text(&bad_qc));
    assert!(String::from_utf8_lossy(&bad_qc.stderr).starts_with("error:"));
}

#[test]
fn produces_a_short_from_init_through_analytics() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("workflow");
    let project = scratch.path().join("night-watch");
    let project_arg = arg(&project);
    let media = scratch.path().join("incoming");
    fs::create_dir_all(&media).unwrap();

    must_ok(&engine(&[
        "init",
        &project_arg,
        "--name",
        "night-watch",
        "--template",
        "survival",
    ]));
    let created: Value =
        serde_json::from_str(&fs::read_to_string(project.join("project.json")).unwrap()).unwrap();
    assert_eq!(
        created["scenes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|scene| scene["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["setup", "attempt", "result"]
    );

    for (name, color) in [("setup", "red"), ("attempt", "green"), ("result", "blue")] {
        make_video(&media.join(format!("{name}.mp4")), color);
        must_ok(&engine(&[
            "assets",
            "import",
            &project_arg,
            "--type",
            "scene_video",
            "--file",
            &arg(&media.join(format!("{name}.mp4"))),
            "--scene",
            name,
        ]));
    }
    make_tone(&media.join("voiceover.wav"), "220", "1.2");
    make_tone(&media.join("music.wav"), "110", "2.0");
    make_tone(&media.join("sfx-hit.wav"), "880", "0.2");
    make_tone(&media.join("sfx-cheer.wav"), "660", "0.2");
    for (kind, file) in [
        ("voiceover", "voiceover.wav"),
        ("background_music", "music.wav"),
        ("sound_effect", "sfx-hit.wav"),
        ("sound_effect", "sfx-cheer.wav"),
    ] {
        must_ok(&engine(&[
            "assets",
            "import",
            &project_arg,
            "--type",
            kind,
            "--file",
            &arg(&media.join(file)),
        ]));
    }
    fs::write(
        media.join("captions.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nNight watch\n",
    )
    .unwrap();
    must_ok(&engine(&[
        "assets",
        "import",
        &project_arg,
        "--type",
        "subtitle",
        "--file",
        &arg(&media.join("captions.srt")),
    ]));
    write_png(&media.join("host.png"), 64, 64);
    must_ok(&engine(&[
        "characters",
        "add",
        &project_arg,
        "--id",
        "host",
        "--name",
        "Host",
        "--image",
        &arg(&media.join("host.png")),
    ]));
    write_png(&media.join("cover.png"), 1280, 720);
    must_ok(&engine(&[
        "assets",
        "import",
        &project_arg,
        "--type",
        "thumbnail",
        "--file",
        &arg(&media.join("cover.png")),
        "--id",
        "cover",
    ]));

    // project.json is the render contract. Import records files; it does not
    // rewrite scene order, volumes, or the subtitle path.
    let mut contract: Value =
        serde_json::from_str(&fs::read_to_string(project.join("project.json")).unwrap()).unwrap();
    contract["audio"] = json!({
        "voiceover": "audio/voiceover.wav",
        "music": "audio/music.wav",
        "music_volume": 0.25,
        "effects": [
            { "file": "audio/sfx-hit.wav", "start_ms": 200, "volume": 0.8 },
            { "file": "audio/sfx-cheer.wav", "start_ms": 800, "volume": 0.7 }
        ]
    });
    contract["subtitles"] = json!({
        "file": "subtitles/captions.srt",
        "font_size": 48
    });
    fs::write(
        project.join("project.json"),
        format!("{}\n", serde_json::to_string_pretty(&contract).unwrap()),
    )
    .unwrap();
    let contract_bytes = fs::read(project.join("project.json")).unwrap();
    let manifest_bytes = fs::read(project.join("manifest.json")).unwrap();

    must_ok(&engine(&["assets", "verify", &project_arg]));
    must_ok(&engine(&["validate", &project_arg]));
    let inspected = engine(&["inspect", &project_arg]);
    must_ok(&inspected);
    let inspection = String::from_utf8_lossy(&inspected.stdout);
    assert!(inspection.contains("setup"));
    assert!(inspection.contains("attempt"));
    assert!(inspection.contains("result"));
    assert!(inspection.contains("1080x1920"));
    assert!(inspection.contains("h264"));

    let rendered = engine(&["render", &project_arg, "--profile", "preview"]);
    must_ok(&rendered);
    let output = project.join("output/night-watch-preview.mp4");
    assert!(
        output.is_file(),
        "render did not write the preview: {}",
        text(&rendered)
    );
    let output_bytes = fs::read(&output).unwrap();

    let qc = engine(&["qc", &arg(&output)]);
    must_ok(&qc);
    let qc_text = String::from_utf8_lossy(&qc.stdout);
    assert!(qc_text.starts_with("PASS"), "{qc_text}");
    assert!(qc_text.contains("h264 1080x1920"));
    assert!(qc_text.contains("aac"));

    let again = engine(&["render", &project_arg, "--profile", "preview"]);
    assert!(!again.status.success(), "{}", text(&again));
    assert_eq!(fs::read(&output).unwrap(), output_bytes);
    assert!(String::from_utf8_lossy(&again.stderr).starts_with("error:"));

    let prepared = engine(&[
        "publish",
        "prepare",
        &project_arg,
        "--title",
        "Night watch",
        "--description",
        "A synthetic short.",
        "--category",
        "survival",
        "--thumbnail",
        "cover",
        "--tag",
        "roblox",
    ]);
    must_ok(&prepared);
    let checklist =
        fs::read_to_string(project.join("output/publishing/publish-checklist.md")).unwrap();
    assert!(checklist.contains("- [pass] QC passed"), "{checklist}");
    assert!(checklist.contains("- [pass] Thumbnail dimensions: 1280x720"));
    assert!(checklist.contains("- [manual] Upload the video"));
    assert!(checklist.contains("status: draft"));

    must_ok(&engine(&[
        "publish",
        "status",
        &project_arg,
        "--set",
        "uploaded",
    ]));
    must_ok(&engine(&[
        "publish",
        "status",
        &project_arg,
        "--set",
        "published",
        "--url",
        "https://www.youtube.com/shorts/abc123",
    ]));
    let status: Value = serde_json::from_str(
        &fs::read_to_string(project.join("output/publishing/status.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(status["status"], "published");
    assert_eq!(
        status["youtube_url"],
        "https://www.youtube.com/shorts/abc123"
    );
    assert!(status["uploaded_at"].is_string());
    assert!(status["published_at"].is_string());

    let first = engine(&[
        "analytics",
        "record",
        &project_arg,
        "--date",
        "2026-12-01",
        "--views",
        "10",
        "--average-percentage-viewed",
        "40",
    ]);
    must_ok(&first);
    let snapshot = snapshot_file(&first);
    let snapshot_bytes = fs::read(&snapshot).unwrap();
    must_ok(&engine(&[
        "analytics",
        "record",
        &project_arg,
        "--date",
        "2026-12-03",
        "--views",
        "25",
        "--likes",
        "3",
    ]));
    assert_eq!(fs::read(&snapshot).unwrap(), snapshot_bytes);

    let report = engine(&["analytics", "report", &arg(scratch.path())]);
    must_ok(&report);
    let report_text = String::from_utf8_lossy(&report.stdout);
    let json_path = field(&report_text, "json: ");
    let csv_path = field(&report_text, "csv: ");
    let report_json: Value =
        serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
    assert_eq!(report_json["top_by_views"][0]["views"], 25);
    assert!(
        fs::read_to_string(&csv_path)
            .unwrap()
            .contains("night-watch")
    );
    assert!(!json_path.contains("project.json"));

    assert_eq!(
        fs::read(project.join("project.json")).unwrap(),
        contract_bytes
    );
    assert_eq!(
        fs::read(project.join("manifest.json")).unwrap(),
        manifest_bytes
    );
    assert!(project.join("scenes/setup.mp4").is_file());
    assert!(project.join("audio/voiceover.wav").is_file());
    assert!(project.join("audio/music.wav").is_file());
    assert!(project.join("audio/sfx-hit.wav").is_file());
    assert!(project.join("subtitles/captions.srt").is_file());
    assert!(project.join("characters/host.png").is_file());
    assert!(project.join("thumbnails/cover.png").is_file());
}

fn snapshot_file(output: &Output) -> PathBuf {
    let stdout = String::from_utf8_lossy(&output.stdout);
    PathBuf::from(
        field(&stdout, "recorded 2026-")
            .split(" at ")
            .nth(1)
            .unwrap()
            .trim(),
    )
}

fn field(text: &str, prefix: &str) -> String {
    text.lines()
        .find(|line| line.contains(prefix))
        .unwrap_or_else(|| panic!("missing {prefix} in {text}"))
        .split(prefix)
        .nth(1)
        .unwrap()
        .trim()
        .to_string()
}
