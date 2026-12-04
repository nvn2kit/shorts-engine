//! Reliability checks for path escaping, mixed media, and failed renders.
//!
//! The engine binary is started as a separate process so these tests can
//! point `PATH` and `TMPDIR` at fixtures without affecting the test runner.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_shorts-engine");

fn unique_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "shorts-engine-{label}-{}-{}",
        std::process::id(),
        n
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        Self {
            dir: unique_dir(label),
        }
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

fn find_tool(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for candidate in [name.to_string(), format!("{name}.exe")] {
            let path = dir.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn tools_installed() -> bool {
    find_tool("ffmpeg").is_some() && find_tool("ffprobe").is_some()
}

fn run_engine(args: &[&str], path: &Path, tmp: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("PATH", path)
        .env("TMPDIR", tmp)
        .output()
        .expect("shorts-engine should start")
}

fn ffmpeg_output(args: &[&str]) -> Output {
    Command::new(find_tool("ffmpeg").expect("ffmpeg"))
        .args(args)
        .output()
        .expect("ffmpeg should start")
}

fn make_clip(path: &Path, color: &str, seconds: &str, rate: &str, size: &str, audio: bool) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut args = vec![
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
    ];
    let source = format!("color=c={color}:s={size}:r={rate}");
    args.push(&source);
    if audio {
        args.extend([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:sample_rate=22050",
            "-shortest",
            "-c:a",
            "aac",
        ]);
    }
    args.extend(["-t", seconds, "-pix_fmt", "yuv420p"]);
    let path_string = path.display().to_string();
    args.push(&path_string);
    let output = ffmpeg_output(&args);
    assert!(
        output.status.success(),
        "failed to create {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn probe(path: &Path) -> Value {
    let output = Command::new(find_tool("ffprobe").expect("ffprobe"))
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
            path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ffprobe failed: {}",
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
        .unwrap_or_else(|| panic!("missing {kind} stream"))
}

fn field(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_i64().map(|number| number.to_string()))
        .unwrap_or_else(|| value.to_string())
}

fn center_rgb(path: &Path, seconds: &str) -> (u8, u8, u8) {
    let output = ffmpeg_output(&[
        "-hide_banner",
        "-loglevel",
        "error",
        "-ss",
        seconds,
        "-i",
        path.to_str().unwrap(),
        "-frames:v",
        "1",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-",
    ]);
    assert!(
        output.status.success(),
        "failed to read a frame: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let width = 1080usize;
    let height = 1920usize;
    assert!(output.stdout.len() >= width * height * 3);
    let index = ((height / 2) * width + (width / 2)) * 3;
    let pixel = &output.stdout[index..index + 3];
    (pixel[0], pixel[1], pixel[2])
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
    let partials: Vec<_> = fs::read_dir(project)
        .unwrap()
        .flat_map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                fs::read_dir(path)
                    .unwrap()
                    .map(|nested| nested.unwrap().path())
                    .collect()
            } else {
                vec![path]
            }
        })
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

#[cfg(unix)]
fn write_ffmpeg_wrapper(dir: &Path, fail_on: &str, real_ffmpeg: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("ffmpeg");
    let real = real_ffmpeg.display().to_string().replace('\'', r"'\''");
    let body = format!(
        "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"{fail_on}\" ]; then\n    echo \"forced {fail_on} failure\" >&2\n    exit 1\n  fi\ndone\nexec '{real}' \"$@\"\n"
    );
    fs::write(&script, body).unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).unwrap();
}

#[test]
fn renders_mixed_scenes_with_special_paths() {
    if !tools_installed() {
        eprintln!("skipping reliability render: ffmpeg or ffprobe is not on PATH");
        return;
    }

    let scratch = Scratch::new("mixed");
    let project = scratch.path().join("proj");
    let scenes = project.join("scenes #1");
    fs::create_dir_all(&scenes).unwrap();
    make_clip(
        &scenes.join("wide clip.mp4"),
        "red",
        "1.0",
        "24",
        "1920x1080",
        true,
    );
    make_clip(
        &scenes.join("tall clip.mp4"),
        "blue",
        "2.0",
        "60",
        "720x1280",
        false,
    );
    let square_name = "square's\\cut.mp4";
    make_clip(
        &scenes.join(square_name),
        "green",
        "0.5",
        "25",
        "800x800",
        true,
    );
    let manifest = serde_json::json!({
        "name": "review",
        "scenes": [
            { "id": "land", "file": "scenes #1/wide clip.mp4" },
            { "id": "port", "file": "scenes #1/tall clip.mp4" },
            { "id": "sq", "file": format!("scenes #1/{square_name}") }
        ]
    });
    fs::write(
        project.join("project.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let tmp = scratch.path().join("work dir's #t\\dir");
    fs::create_dir_all(&tmp).unwrap();
    let output = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        Path::new(&std::env::var("PATH").unwrap()),
        &tmp,
    );
    assert!(
        output.status.success(),
        "render failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let rendered = project.join("output/review-preview.mp4");
    assert!(rendered.is_file());
    let info = probe(&rendered);
    let video = stream(&info, "video");
    let audio = stream(&info, "audio");
    assert_eq!(field(&video["codec_name"]), "h264");
    assert_eq!(field(&video["width"]), "1080");
    assert_eq!(field(&video["height"]), "1920");
    assert_eq!(field(&video["avg_frame_rate"]), "30/1");
    assert_eq!(field(&video["nb_frames"]), "105");
    assert_eq!(field(&audio["codec_name"]), "aac");
    let video_duration: f64 = field(&video["duration"]).parse().unwrap();
    assert!(
        (video_duration - 3.5).abs() < 0.05,
        "video duration {video_duration}"
    );

    let red = center_rgb(&rendered, "0.4");
    let blue = center_rgb(&rendered, "1.5");
    let green = center_rgb(&rendered, "3.2");
    assert!(red.0 > 200 && red.1 < 40 && red.2 < 40, "red {red:?}");
    assert!(blue.2 > 200 && blue.0 < 40 && blue.1 < 40, "blue {blue:?}");
    assert!(
        green.1 > 80 && green.0 < 40 && green.2 < 40,
        "green {green:?}"
    );
    assert_clean(&tmp, &project);
}

#[test]
fn missing_tools_fail_and_leave_no_files() {
    let scratch = Scratch::new("missing");
    let project = scratch.path().join("proj");
    fs::create_dir_all(project.join("scenes")).unwrap();
    fs::write(project.join("scenes/a.mp4"), b"not a video").unwrap();
    fs::write(
        project.join("project.json"),
        r#"{ "name": "missing", "scenes": [{ "file": "scenes/a.mp4" }] }"#,
    )
    .unwrap();
    let empty_path = scratch.path().join("empty-path");
    fs::create_dir_all(&empty_path).unwrap();
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();

    let inspected = run_engine(&["inspect", project.to_str().unwrap()], &empty_path, &tmp);
    assert!(!inspected.status.success());
    let stderr = String::from_utf8_lossy(&inspected.stderr);
    assert!(
        stderr.contains("ffprobe") && stderr.contains("not found"),
        "{stderr}"
    );

    let rendered = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        &empty_path,
        &tmp,
    );
    assert!(!rendered.status.success());
    let stderr = String::from_utf8_lossy(&rendered.stderr);
    assert!(
        stderr.contains("ffprobe") && stderr.contains("not found"),
        "{stderr}"
    );
    assert!(!project.join("output/missing-preview.mp4").exists());
    assert_clean(&tmp, &project);
}

#[test]
fn existing_output_survives_a_failed_render() {
    let scratch = Scratch::new("keep");
    let project = scratch.path().join("proj");
    fs::create_dir_all(project.join("scenes")).unwrap();
    fs::write(project.join("scenes/a.mp4"), b"scene").unwrap();
    fs::write(
        project.join("project.json"),
        r#"{ "name": "keep", "scenes": [{ "file": "scenes/a.mp4" }] }"#,
    )
    .unwrap();
    let destination = project.join("output/keep-preview.mp4");
    fs::create_dir_all(destination.parent().unwrap()).unwrap();
    fs::write(&destination, b"keep-me-safe").unwrap();
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();

    let rendered = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        Path::new(&std::env::var("PATH").unwrap()),
        &tmp,
    );
    assert!(!rendered.status.success());
    let stderr = String::from_utf8_lossy(&rendered.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    assert_eq!(fs::read(&destination).unwrap(), b"keep-me-safe");
    assert_clean(&tmp, &project);
}

#[cfg(unix)]
#[test]
fn normalize_failure_cleans_up_without_writing_output() {
    if !tools_installed() {
        eprintln!("skipping normalize-failure test: ffmpeg or ffprobe is not on PATH");
        return;
    }
    let scratch = Scratch::new("norm-fail");
    let project = scratch.path().join("proj");
    fs::create_dir_all(project.join("scenes")).unwrap();
    make_clip(
        &project.join("scenes/clip.mp4"),
        "red",
        "0.2",
        "24",
        "320x240",
        false,
    );
    fs::write(
        project.join("project.json"),
        r#"{ "name": "norm", "scenes": [{ "file": "scenes/clip.mp4" }] }"#,
    )
    .unwrap();
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_ffmpeg_wrapper(&bin_dir, "libx264", &find_tool("ffmpeg").unwrap());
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
        stderr.contains("normalize") || stderr.contains("libx264"),
        "{stderr}"
    );
    assert!(!project.join("output/norm-preview.mp4").exists());
    assert_clean(&tmp, &project);
}

#[cfg(unix)]
#[test]
fn concat_failure_cleans_up_without_writing_output() {
    if !tools_installed() {
        eprintln!("skipping concat-failure test: ffmpeg or ffprobe is not on PATH");
        return;
    }
    let scratch = Scratch::new("concat-fail");
    let project = scratch.path().join("proj");
    fs::create_dir_all(project.join("scenes")).unwrap();
    make_clip(
        &project.join("scenes/clip.mp4"),
        "red",
        "0.2",
        "24",
        "320x240",
        true,
    );
    fs::write(
        project.join("project.json"),
        r#"{ "name": "join", "scenes": [{ "file": "scenes/clip.mp4" }] }"#,
    )
    .unwrap();
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_ffmpeg_wrapper(&bin_dir, "concat", &find_tool("ffmpeg").unwrap());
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
        stderr.contains("concat") || stderr.contains("concatenate"),
        "{stderr}"
    );
    assert!(!project.join("output/join-preview.mp4").exists());
    assert_clean(&tmp, &project);
}

#[cfg(unix)]
#[test]
fn ffmpeg_missing_after_probe_leaves_no_output() {
    if !tools_installed() {
        eprintln!("skipping missing-ffmpeg test: ffprobe is not on PATH");
        return;
    }
    let scratch = Scratch::new("no-ffmpeg");
    let project = scratch.path().join("proj");
    fs::create_dir_all(project.join("scenes")).unwrap();
    make_clip(
        &project.join("scenes/clip.mp4"),
        "red",
        "0.2",
        "24",
        "320x240",
        false,
    );
    fs::write(
        project.join("project.json"),
        r#"{ "name": "nofm", "scenes": [{ "file": "scenes/clip.mp4" }] }"#,
    )
    .unwrap();
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    std::os::unix::fs::symlink(find_tool("ffprobe").unwrap(), bin_dir.join("ffprobe")).unwrap();
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();

    let rendered = run_engine(
        &["render", project.to_str().unwrap(), "--profile", "preview"],
        &bin_dir,
        &tmp,
    );
    assert!(!rendered.status.success());
    let stderr = String::from_utf8_lossy(&rendered.stderr);
    assert!(
        stderr.contains("ffmpeg") && stderr.contains("not found"),
        "{stderr}"
    );
    assert!(!project.join("output/nofm-preview.mp4").exists());
    assert_clean(&tmp, &project);
}
