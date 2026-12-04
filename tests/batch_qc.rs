//! Batch rendering and quality checks against synthetic FFmpeg media.
//!
//! These tests render real files and read them back with ffprobe. They skip
//! when ffmpeg or ffprobe is not installed. Failure injection and Ctrl+C use
//! the engine binary so PATH and TMPDIR stay local to that process.

use std::fs;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use serde_json::json;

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
            "shorts-engine-batchqc-{label}-{}-{}",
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

fn ffmpeg(args: &[String]) -> std::process::Output {
    let output = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "ffmpeg fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn make_scene(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let source = "color=c=black:s=320x240:r=24:d=0.4".to_string();
    ffmpeg(&[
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
}

fn write_project(dir: &Path, name: &str) {
    make_scene(&dir.join("scenes/clip.mp4"));
    fs::write(
        dir.join("project.json"),
        json!({
            "name": name,
            "scenes": [{ "file": "scenes/clip.mp4" }]
        })
        .to_string(),
    )
    .unwrap();
}

fn run_batch(content: &Path, extra: &[&str], path_env: &str, tmp: &Path) -> std::process::Output {
    let mut args = vec!["batch", content.to_str().unwrap(), "--profile", "preview"];
    args.extend_from_slice(extra);
    Command::new(BIN)
        .args(args)
        .env("PATH", path_env)
        .env("TMPDIR", tmp)
        .output()
        .expect("shorts-engine should start")
}

fn real_path() -> String {
    std::env::var("PATH").unwrap()
}

fn report(content: &Path) -> Value {
    let output = content.join("output");
    let mut reports: Vec<_> = fs::read_dir(&output)
        .unwrap_or_else(|err| panic!("no batch report in {}: {err}", output.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("batch-report-") && name.ends_with(".json"))
        })
        .collect();
    assert_eq!(reports.len(), 1, "expected one report, found {reports:?}");
    serde_json::from_slice(&fs::read(reports.remove(0)).unwrap()).unwrap()
}

fn project<'a>(report: &'a Value, dir: &str) -> &'a Value {
    report["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["project_dir"] == dir)
        .unwrap_or_else(|| panic!("missing {dir} in {report}"))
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
        "{}",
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
        .unwrap_or_else(|| panic!("missing {kind} in {info}"))
}

fn assert_clean(tmp: &Path) {
    let leftovers: Vec<_> = fs::read_dir(tmp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
}

#[test]
fn renders_one_project_and_writes_a_qc_pass_report() {
    if !tools_installed() {
        eprintln!("skipping batch render: ffmpeg or ffprobe is not on PATH");
        return;
    }
    let scratch = Scratch::new("one");
    let content = scratch.path().join("content");
    write_project(&content.join("demo"), "demo");
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();

    let rendered = run_batch(&content, &[], &real_path(), &tmp);
    assert!(
        rendered.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rendered.stdout),
        String::from_utf8_lossy(&rendered.stderr)
    );
    let saved = report(&content);
    assert_eq!(saved["discovered"], 1);
    assert_eq!(saved["profile"], "preview");
    assert_eq!(saved["jobs"], 1);
    assert_eq!(saved["retries"], 0);
    assert!(saved["batch_id"].as_str().unwrap().starts_with("batch-"));
    assert!(saved["started_at"].as_str().unwrap().contains('T'));
    assert!(saved["finished_at"].as_str().unwrap().contains('T'));
    assert_eq!(saved["successful"], json!(["demo"]));
    assert_eq!(saved["failed"].as_array().unwrap().len(), 0);
    assert_eq!(saved["invalid"].as_array().unwrap().len(), 0);
    assert_eq!(saved["qc_failures"].as_array().unwrap().len(), 0);
    let demo = project(&saved, "demo");
    assert_eq!(demo["status"], "success");
    assert_eq!(demo["attempts"], 1);
    assert_eq!(demo["retry_attempts"], 0);
    assert!(demo["error"].is_null());
    assert!(demo["duration_ms"].as_u64().unwrap() > 0);
    let output = PathBuf::from(demo["output"].as_str().unwrap());
    assert!(output.is_file());
    assert!(fs::metadata(&output).unwrap().len() > 0);
    let info = probe(&output);
    let video = stream(&info, "video");
    let audio = stream(&info, "audio");
    assert_eq!(video["codec_name"], "h264");
    assert_eq!(video["width"], 1080);
    assert_eq!(video["height"], 1920);
    assert_eq!(video["avg_frame_rate"], "30/1");
    assert_eq!(audio["codec_name"], "aac");
    assert!(
        info["format"]["format_name"]
            .as_str()
            .unwrap()
            .contains("mp4")
    );

    let qc = Command::new(BIN).arg("qc").arg(&output).output().unwrap();
    let stdout = String::from_utf8_lossy(&qc.stdout);
    assert!(
        qc.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&qc.stderr)
    );
    assert!(stdout.contains("PASS"), "{stdout}");
    assert!(stdout.contains("1080x1920"), "{stdout}");
    assert!(stdout.contains("h264"), "{stdout}");
    assert!(stdout.contains("aac"), "{stdout}");
    assert!(stdout.contains("size:"), "{stdout}");

    let wrong_duration = Command::new(BIN)
        .args([
            "qc",
            output.to_str().unwrap(),
            "--expected-duration",
            "9",
            "--tolerance",
            "0.1",
        ])
        .output()
        .unwrap();
    assert!(!wrong_duration.status.success());
    let fail = String::from_utf8_lossy(&wrong_duration.stdout);
    assert!(fail.contains("FAIL"), "{fail}");
    assert!(fail.contains("outside"), "{fail}");
    assert_clean(&tmp);
}

#[test]
fn renders_nested_projects_in_discovery_order() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("nested");
    let content = scratch.path().join("content");
    write_project(&content.join("horror/horror_002"), "horror-2");
    write_project(&content.join("funny/funny_001"), "funny");
    write_project(&content.join("horror/horror_001"), "horror-1");
    fs::create_dir_all(content.join("survival")).unwrap();
    fs::write(content.join("survival/notes.txt"), b"not a project").unwrap();
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();

    let rendered = run_batch(&content, &["--jobs", "1"], &real_path(), &tmp);
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    let saved = report(&content);
    assert_eq!(saved["discovered"], 3);
    let dirs: Vec<_> = saved["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|project| project["project_dir"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        dirs,
        vec!["funny/funny_001", "horror/horror_001", "horror/horror_002",]
    );
    assert!(
        saved["projects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|project| project["status"] == "success")
    );
    assert_clean(&tmp);
}

#[test]
fn continues_after_one_permanent_failure_without_retrying_it() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("mixed");
    let content = scratch.path().join("content");
    write_project(&content.join("good"), "good");
    let bad = content.join("bad");
    fs::create_dir_all(bad.join("scenes")).unwrap();
    fs::write(bad.join("scenes/clip.mp4"), b"this is not a video").unwrap();
    fs::write(
        bad.join("project.json"),
        json!({
            "name": "bad",
            "scenes": [{ "file": "scenes/clip.mp4" }]
        })
        .to_string(),
    )
    .unwrap();
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();

    let rendered = run_batch(&content, &["--retries", "2"], &real_path(), &tmp);
    assert!(!rendered.status.success());
    let saved = report(&content);
    assert_eq!(saved["successful"], json!(["good"]));
    assert_eq!(saved["failed"], json!(["bad"]));
    assert_eq!(project(&saved, "bad")["retry_attempts"], 0);
    assert_eq!(project(&saved, "bad")["attempts"], 1);
    assert!(!project(&saved, "bad")["error"].as_str().unwrap().is_empty());
    assert!(
        !project(&saved, "good")["output"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert!(!bad.join("output/bad-preview.mp4").exists());
    assert_clean(&tmp);
}

#[cfg(unix)]
fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

#[cfg(unix)]
fn tool(name: &str) -> PathBuf {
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
fn limits_active_ffmpeg_processes_to_the_job_count() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("jobs");
    let content = scratch.path().join("content");
    write_project(&content.join("a"), "a");
    write_project(&content.join("b"), "b");
    let state = scratch.path().join("state");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("current"), b"0").unwrap();
    fs::write(state.join("max"), b"0").unwrap();
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let real = tool("ffmpeg").display().to_string().replace('\'', r"'\''");
    let state_text = state.display().to_string().replace('\'', r"'\''");
    write_script(
        &bin_dir.join("ffmpeg"),
        &format!(
            r#"#!/bin/sh
state='{state_text}'
while ! mkdir "$state/lock" 2>/dev/null; do sleep 0.01; done
n=$(($(cat "$state/current") + 1))
echo "$n" > "$state/current"
max=$(cat "$state/max")
if [ "$n" -gt "$max" ]; then echo "$n" > "$state/max"; fi
rmdir "$state/lock"
sleep 0.35
'{real}' "$@"
status=$?
while ! mkdir "$state/lock" 2>/dev/null; do sleep 0.01; done
echo $(($(cat "$state/current") - 1)) > "$state/current"
rmdir "$state/lock"
exit $status
"#
        ),
    );
    let path = format!("{}:{}", bin_dir.display(), real_path());
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let rendered = run_batch(&content, &["--jobs", "2"], &path, &tmp);
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    let max: u32 = fs::read_to_string(state.join("max"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(max, 2, "expected exactly two ffmpeg processes to overlap");
    assert_clean(&tmp);

    let content_one = scratch.path().join("serial");
    write_project(&content_one.join("a"), "a");
    write_project(&content_one.join("b"), "b");
    fs::write(state.join("current"), b"0").unwrap();
    fs::write(state.join("max"), b"0").unwrap();
    let tmp_one = scratch.path().join("tmp-one");
    fs::create_dir_all(&tmp_one).unwrap();
    let serial = run_batch(&content_one, &["--jobs", "1"], &path, &tmp_one);
    assert!(
        serial.status.success(),
        "{}",
        String::from_utf8_lossy(&serial.stderr)
    );
    let max: u32 = fs::read_to_string(state.join("max"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(max, 1, "jobs 1 ran more than one ffmpeg at a time");
    assert_clean(&tmp_one);
}

#[cfg(unix)]
#[test]
fn retries_a_transient_ffmpeg_failure_once() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("retry");
    let content = scratch.path().join("content");
    write_project(&content.join("demo"), "demo");
    let state = scratch.path().join("state");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("count"), b"0").unwrap();
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let real = tool("ffmpeg").display().to_string().replace('\'', r"'\''");
    let count = state
        .join("count")
        .display()
        .to_string()
        .replace('\'', r"'\''");
    write_script(
        &bin_dir.join("ffmpeg"),
        &format!(
            r#"#!/bin/sh
n=$(cat '{count}')
echo $((n + 1)) > '{count}'
if [ "$n" -eq 0 ]; then
  echo "transient encoder failure" >&2
  exit 1
fi
exec '{real}' "$@"
"#
        ),
    );
    let path = format!("{}:{}", bin_dir.display(), real_path());
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let rendered = run_batch(&content, &["--retries", "1"], &path, &tmp);
    assert!(
        rendered.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rendered.stdout),
        String::from_utf8_lossy(&rendered.stderr)
    );
    let saved = report(&content);
    assert_eq!(project(&saved, "demo")["status"], "success");
    assert_eq!(project(&saved, "demo")["attempts"], 2);
    assert_eq!(project(&saved, "demo")["retry_attempts"], 1);
    assert_clean(&tmp);
}

#[cfg(unix)]
#[test]
fn failed_render_cleans_up_and_still_writes_the_report() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("cleanup");
    let content = scratch.path().join("content");
    write_project(&content.join("demo"), "demo");
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_script(
        &bin_dir.join("ffmpeg"),
        "#!/bin/sh\necho \"transient encoder failure\" >&2\nexit 1\n",
    );
    let path = format!("{}:{}", bin_dir.display(), real_path());
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let rendered = run_batch(&content, &["--retries", "0"], &path, &tmp);
    assert!(!rendered.status.success());
    let saved = report(&content);
    assert_eq!(saved["failed"], json!(["demo"]));
    assert!(!content.join("demo/output/demo-preview.mp4").exists());
    assert_clean(&tmp);
}

#[cfg(unix)]
#[test]
fn interrupt_stops_later_projects_and_writes_the_report() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("interrupt");
    let content = scratch.path().join("content");
    write_project(&content.join("first"), "first");
    write_project(&content.join("second"), "second");
    let bin_dir = scratch.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let real = tool("ffmpeg").display().to_string().replace('\'', r"'\''");
    write_script(
        &bin_dir.join("ffmpeg"),
        &format!("#!/bin/sh\nsleep 2\nexec '{real}' \"$@\"\n"),
    );
    let path = format!("{}:{}", bin_dir.display(), real_path());
    let tmp = scratch.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();

    let mut child = Command::new(BIN)
        .args([
            "batch",
            content.to_str().unwrap(),
            "--profile",
            "preview",
            "--jobs",
            "1",
        ])
        .env("PATH", &path)
        .env("TMPDIR", &tmp)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(400));
    let signaled = Command::new("kill")
        .args(["-s", "INT", &format!("-{}", child.id())])
        .status()
        .unwrap();
    assert!(signaled.success(), "failed to signal the batch");
    let status = wait_for(&mut child, Duration::from_secs(20));
    assert_eq!(status.code(), Some(130), "batch did not stop on interrupt");
    let saved = report(&content);
    assert_eq!(saved["interrupted"], true);
    assert_eq!(saved["discovered"], 2);
    assert!(saved["successful"].as_array().unwrap().is_empty());
    assert_eq!(project(&saved, "second")["status"], "skipped");
    assert_eq!(project(&saved, "second")["error"], "cancelled");
    assert!(!content.join("second/output/second-preview.mp4").exists());
    assert_clean(&tmp);
}

#[cfg(unix)]
fn wait_for(child: &mut std::process::Child, limit: Duration) -> std::process::ExitStatus {
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            panic!("batch did not exit after interrupt");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn qc_fails_wrong_resolution_codec_and_missing_audio() {
    if !tools_installed() {
        return;
    }
    let scratch = Scratch::new("qc");
    let small = scratch.path().join("small.mp4");
    let source = "color=c=red:s=640x480:r=24:d=0.3".to_string();
    ffmpeg(&[
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        source,
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "anullsrc=r=48000:cl=stereo".into(),
        "-shortest".into(),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        small.display().to_string(),
    ]);
    let resolution = Command::new(BIN).arg("qc").arg(&small).output().unwrap();
    assert!(!resolution.status.success());
    let text = String::from_utf8_lossy(&resolution.stdout);
    assert!(text.contains("FAIL"), "{text}");
    assert!(text.contains("resolution is 640x480"), "{text}");
    assert!(text.contains("frame rate"), "{text}");
    assert!(fs::metadata(&small).unwrap().len() > 0);

    let mpeg = scratch.path().join("mpeg.mp4");
    let frame = "color=c=blue:s=1080x1920:r=30:d=0.3".to_string();
    ffmpeg(&[
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        frame,
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "anullsrc=r=48000:cl=stereo".into(),
        "-shortest".into(),
        "-c:v".into(),
        "mpeg4".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        mpeg.display().to_string(),
    ]);
    let codec = Command::new(BIN).arg("qc").arg(&mpeg).output().unwrap();
    let codec_text = String::from_utf8_lossy(&codec.stdout);
    assert!(!codec.status.success(), "{codec_text}");
    assert!(codec_text.contains("video codec is mpeg4"), "{codec_text}");

    let silent = scratch.path().join("silent.mp4");
    let picture = "color=c=black:s=1080x1920:r=30:d=0.3".to_string();
    ffmpeg(&[
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        picture,
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-an".into(),
        silent.display().to_string(),
    ]);
    let audio = Command::new(BIN).arg("qc").arg(&silent).output().unwrap();
    let audio_text = String::from_utf8_lossy(&audio.stdout);
    assert!(!audio.status.success(), "{audio_text}");
    assert!(
        audio_text.contains("audio stream is missing"),
        "{audio_text}"
    );
}
