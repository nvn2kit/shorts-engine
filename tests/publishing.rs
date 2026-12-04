//! Manual publishing package, status, and analytics.
//!
//! These tests run the shorts-engine binary and read the files it writes.
//! They do not render video and they do not contact YouTube.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_shorts-engine");

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "shorts-engine-publish-cli-{label}-{}-{}",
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

fn write_project(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    let json = serde_json::json!({
        "name": name,
        "scenes": [{"id": "hook", "file": "scenes/hook.mp4"}]
    });
    fs::write(
        dir.join("project.json"),
        format!("{}\n", serde_json::to_string_pretty(&json).unwrap()),
    )
    .unwrap();
}

fn write_png(path: &Path, width: u32, height: u32) -> Vec<u8> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let pixels = vec![9_u8; width as usize * height as usize * 3];
        writer.write_image_data(&pixels).unwrap();
    }
    fs::write(path, &encoded).unwrap();
    encoded
}

fn arg_path(path: &Path) -> &str {
    path.to_str().expect("test path should be utf-8")
}

#[test]
fn prepare_writes_the_package_and_refuses_to_replace_it() {
    let scratch = Scratch::new("package");
    let project = scratch.path().join("night watch");
    write_project(&project, "night watch");
    let metadata = scratch.path().join("publishing.json");
    fs::write(
        &metadata,
        r#"{
  "title": "From file",
  "description": "From the metadata file.",
  "tags": ["file-tag"],
  "language": "en"
}
"#,
    )
    .unwrap();
    let created = engine(&[
        "publish",
        "prepare",
        arg_path(&project),
        "--metadata",
        arg_path(&metadata),
        "--title",
        "Night watch",
        "--tag",
        "roblox",
    ]);
    let package = project.join("output/publishing");
    assert!(
        package.join("metadata.json").is_file(),
        "{}",
        text(&created)
    );
    assert!(package.join("title.txt").is_file());
    assert!(package.join("description.txt").is_file());
    assert!(package.join("tags.txt").is_file());
    assert!(package.join("publish-checklist.md").is_file());
    assert!(package.join("status.json").is_file());
    assert_eq!(
        fs::read_to_string(package.join("title.txt")).unwrap(),
        "Night watch\n"
    );
    assert_eq!(
        fs::read_to_string(package.join("description.txt")).unwrap(),
        "From the metadata file.\n"
    );
    assert_eq!(
        fs::read_to_string(package.join("tags.txt")).unwrap(),
        "roblox\n"
    );
    let checklist = fs::read_to_string(package.join("publish-checklist.md")).unwrap();
    assert!(checklist.contains("## Automated checks"));
    assert!(checklist.contains("## Manual actions"));
    assert!(checklist.contains("- [manual] Confirm the audience setting"));
    assert!(checklist.contains("- [manual] Upload the video"));
    assert!(checklist.contains("does not upload the video"));
    assert!(checklist.contains("status: draft"));
    assert!(!created.status.success(), "{}", text(&created));

    let before = fs::read(package.join("metadata.json")).unwrap();
    let refused = engine(&[
        "publish",
        "prepare",
        arg_path(&project),
        "--title",
        "Replacement",
    ]);
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("already exists"),
        "{}",
        text(&refused)
    );
    assert_eq!(fs::read(package.join("metadata.json")).unwrap(), before);
    assert_eq!(
        fs::read_to_string(package.join("title.txt")).unwrap(),
        "Night watch\n"
    );
}

#[test]
fn keeps_unicode_metadata_and_a_unicode_thumbnail_name() {
    let scratch = Scratch::new("unicode");
    let project = scratch.path().join("café project");
    write_project(&project, "café night");
    let image = project.join("thumbnails").join("café.png");
    let original = write_png(&image, 1280, 720);
    let manifest = serde_json::json!({
        "assets": [{
            "id": "cover",
            "type": "thumbnail",
            "path": "thumbnails/café.png",
            "size": original.len(),
            "format": "png",
            "imported_at": "2026-12-03T00:00:00.000Z"
        }],
        "characters": []
    });
    fs::write(
        project.join("manifest.json"),
        format!("{}\n", serde_json::to_string_pretty(&manifest).unwrap()),
    )
    .unwrap();
    let manifest_bytes = fs::read(project.join("manifest.json")).unwrap();
    let project_bytes = fs::read(project.join("project.json")).unwrap();
    let created = engine(&[
        "publish",
        "prepare",
        arg_path(&project),
        "--title",
        "こんにちは café",
        "--description",
        "説明 \"quotes\"",
        "--tag",
        "夜",
        "--hashtag",
        "#shorts",
        "--language",
        "ja",
        "--category",
        "horror",
        "--thumbnail",
        "cover",
        "--planned-date",
        "2026-12-10",
        "--notes",
        "手動",
    ]);
    let metadata: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project.join("output/publishing/metadata.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(metadata["title"], "こんにちは café", "{}", text(&created));
    assert_eq!(metadata["description"], "説明 \"quotes\"");
    assert_eq!(metadata["tags"][0], "夜");
    assert_eq!(metadata["hashtags"][0], "#shorts");
    assert_eq!(metadata["thumbnail"], "thumbnails/café.png");
    assert_eq!(metadata["project_name"], "café night");
    assert_eq!(metadata["planned_publish_date"], "2026-12-10");
    assert_eq!(
        fs::read_to_string(project.join("output/publishing/title.txt")).unwrap(),
        "こんにちは café\n"
    );
    let checklist =
        fs::read_to_string(project.join("output/publishing/publish-checklist.md")).unwrap();
    assert!(checklist.contains("- [pass] Thumbnail dimensions: 1280x720"));
    assert!(!checklist.contains("unsuitable"));
    assert_eq!(fs::read(&image).unwrap(), original);
    assert_eq!(
        fs::read(project.join("manifest.json")).unwrap(),
        manifest_bytes
    );
    assert_eq!(
        fs::read(project.join("project.json")).unwrap(),
        project_bytes
    );
}

#[test]
fn leaves_missing_metadata_empty() {
    let scratch = Scratch::new("missing");
    let project = scratch.path().join("empty");
    write_project(&project, "empty copy");
    let created = engine(&["publish", "prepare", arg_path(&project)]);
    assert!(!created.status.success(), "{}", text(&created));
    let checklist =
        fs::read_to_string(project.join("output/publishing/publish-checklist.md")).unwrap();
    assert!(checklist.contains("- [fail] Title is not empty"));
    assert!(checklist.contains("- [fail] Description is not empty"));
    assert_eq!(
        fs::read_to_string(project.join("output/publishing/title.txt")).unwrap(),
        "\n"
    );
    assert_eq!(
        fs::read_to_string(project.join("output/publishing/description.txt")).unwrap(),
        "\n"
    );
    let metadata: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project.join("output/publishing/metadata.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(metadata["title"], "");
    assert_eq!(metadata["description"], "");
    assert!(metadata["tags"].as_array().unwrap().is_empty());
}

#[test]
fn warns_when_a_thumbnail_is_too_small_and_leaves_the_file_unchanged() {
    let scratch = Scratch::new("tiny");
    let project = scratch.path().join("tiny");
    write_project(&project, "tiny");
    let image = project.join("thumbnails").join("tiny.png");
    let original = write_png(&image, 1, 1);
    let created = engine(&[
        "publish",
        "prepare",
        arg_path(&project),
        "--title",
        "Tiny",
        "--description",
        "A description.",
        "--thumbnail",
        "thumbnails/tiny.png",
    ]);
    let checklist =
        fs::read_to_string(project.join("output/publishing/publish-checklist.md")).unwrap();
    assert!(
        checklist.contains("- [pass] Thumbnail exists: thumbnails/tiny.png"),
        "{}",
        text(&created)
    );
    assert!(checklist.contains("- [warn] Thumbnail dimensions:"));
    assert!(checklist.contains("unsuitable"));
    assert!(checklist.contains("1x1"));
    assert_eq!(fs::read(image).unwrap(), original);
    assert!(!project.join("manifest.json").exists());
}

#[test]
fn records_status_transitions_and_a_youtube_url() {
    let scratch = Scratch::new("status");
    let project = scratch.path().join("status");
    write_project(&project, "status");
    let project_bytes = fs::read(project.join("project.json")).unwrap();
    let prepared = engine(&[
        "publish",
        "prepare",
        arg_path(&project),
        "--title",
        "Status",
        "--description",
        "Ready for a manual upload.",
    ]);
    assert!(
        project.join("output/publishing/status.json").is_file(),
        "{}",
        text(&prepared)
    );
    let uploaded = engine(&["publish", "status", arg_path(&project), "--set", "uploaded"]);
    assert!(uploaded.status.success(), "{}", text(&uploaded));
    let uploaded_text = String::from_utf8_lossy(&uploaded.stdout);
    assert!(uploaded_text.contains("status: uploaded"));
    assert!(uploaded_text.contains("youtube_url: (not recorded)"));
    assert!(!uploaded_text.contains("status: published"));
    let saved: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project.join("output/publishing/status.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["status"], "uploaded");
    assert!(saved["uploaded_at"].is_string());
    assert!(saved.get("published_at").is_none());
    assert!(saved.get("youtube_url").is_none());

    let missing = engine(&[
        "publish",
        "status",
        arg_path(&project),
        "--set",
        "published",
    ]);
    assert!(!missing.status.success(), "{}", text(&missing));
    let still: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project.join("output/publishing/status.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(still["status"], "uploaded");

    let published = engine(&[
        "publish",
        "status",
        arg_path(&project),
        "--set",
        "published",
        "--url",
        "https://www.youtube.com/shorts/abc123",
    ]);
    assert!(published.status.success(), "{}", text(&published));
    let saved: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project.join("output/publishing/status.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["status"], "published");
    assert_eq!(
        saved["youtube_url"],
        "https://www.youtube.com/shorts/abc123"
    );
    assert!(saved["published_at"].is_string());
    assert_eq!(saved["uploaded_at"], still["uploaded_at"]);
    assert_eq!(
        fs::read(project.join("project.json")).unwrap(),
        project_bytes
    );

    let forced = engine(&[
        "publish",
        "prepare",
        arg_path(&project),
        "--title",
        "Renamed",
        "--description",
        "Still manual.",
        "--force",
    ]);
    assert!(
        String::from_utf8_lossy(&forced.stdout).contains("Recorded status: published"),
        "{}",
        text(&forced)
    );
    let kept: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project.join("output/publishing/status.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(kept["youtube_url"], saved["youtube_url"]);
    assert_eq!(kept["published_at"], saved["published_at"]);
}

#[test]
fn records_snapshots_and_writes_json_and_csv_reports() {
    let scratch = Scratch::new("analytics");
    let horror = scratch.path().join("horror").join("one");
    let funny = scratch.path().join("funny").join("two");
    write_project(&horror, "one");
    write_project(&funny, "two");
    let horror_prepare = engine(&[
        "publish",
        "prepare",
        arg_path(&horror),
        "--title",
        "One",
        "--description",
        "Horror short.",
        "--category",
        "horror",
    ]);
    assert!(
        horror.join("output/publishing/metadata.json").is_file(),
        "{}",
        text(&horror_prepare)
    );
    engine(&[
        "publish",
        "prepare",
        arg_path(&funny),
        "--title",
        "Two",
        "--description",
        "Funny short.",
    ]);

    let first = engine(&[
        "analytics",
        "record",
        arg_path(&horror),
        "--date",
        "2026-12-01",
        "--views",
        "10",
    ]);
    assert!(first.status.success(), "{}", text(&first));
    let first_path = snapshot_path(&first);
    let first_bytes = fs::read(&first_path).unwrap();
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&first_path).unwrap()).unwrap();
    assert_eq!(parsed["views"], 10);
    assert!(parsed["likes"].is_null());
    assert!(parsed["engaged_views"].is_null());
    assert!(parsed.get("revenue").is_none());

    let invalid = engine(&[
        "analytics",
        "record",
        arg_path(&horror),
        "--date",
        "2026-12-02",
        "--average-percentage-viewed",
        "140",
    ]);
    assert!(!invalid.status.success(), "{}", text(&invalid));
    assert_eq!(fs::read(&first_path).unwrap(), first_bytes);
    assert_eq!(snapshot_count(&horror), 1);

    let second = engine(&[
        "analytics",
        "record",
        arg_path(&horror),
        "--date",
        "2026-12-03",
        "--views",
        "25",
        "--average-view-duration",
        "8.5",
        "--average-percentage-viewed",
        "40",
        "--viewed",
        "70",
        "--swiped-away",
        "30",
        "--subscribers",
        "2",
        "--comments",
        "1",
    ]);
    assert!(second.status.success(), "{}", text(&second));
    let third = engine(&[
        "analytics",
        "record",
        arg_path(&horror),
        "--date",
        "2026-12-03",
        "--views",
        "30",
    ]);
    assert!(third.status.success(), "{}", text(&third));
    assert_ne!(snapshot_path(&second), snapshot_path(&third));
    assert_eq!(fs::read(&first_path).unwrap(), first_bytes);
    assert_eq!(snapshot_count(&horror), 3);

    let funny_record = engine(&[
        "analytics",
        "record",
        arg_path(&funny),
        "--date",
        "2026-12-03",
        "--average-percentage-viewed",
        "80",
        "--likes",
        "3",
    ]);
    assert!(funny_record.status.success(), "{}", text(&funny_record));

    let report = engine(&["analytics", "report", arg_path(scratch.path())]);
    assert!(report.status.success(), "{}", text(&report));
    let stdout = String::from_utf8_lossy(&report.stdout);
    let json_path = stdout_field(&stdout, "json: ");
    let csv_path = stdout_field(&stdout, "csv: ");
    let json = fs::read_to_string(&json_path).unwrap();
    let csv = fs::read_to_string(&csv_path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(parsed.get("revenue").is_none());
    assert!(
        parsed["note"]
            .as_str()
            .unwrap()
            .contains("does not estimate revenue")
    );
    assert!(
        parsed["note"]
            .as_str()
            .unwrap()
            .contains("does not claim statistical significance")
    );
    let horror_row = parsed["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["project_dir"] == "horror/one")
        .unwrap();
    assert!(horror_row["snapshots"][0]["likes"].is_null());
    assert_eq!(horror_row["latest"]["views"], 30);
    assert!(horror_row["changes"].as_array().unwrap().len() >= 2);
    let category = parsed["by_category"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["category"] == "horror")
        .unwrap();
    assert_eq!(category["views"], 30);
    assert_eq!(category["videos_with_views"], 1);
    let uncategorized = parsed["by_category"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["category"].is_null())
        .unwrap();
    assert!(uncategorized["views"].is_null());
    assert_eq!(parsed["top_by_views"][0]["project_dir"], "horror/one");
    assert_eq!(parsed["top_by_views"].as_array().unwrap().len(), 1);
    assert_eq!(parsed["top_by_retention"][0]["project_dir"], "funny/two");
    assert!(csv.contains("horror/one"));
    assert!(csv.contains("funny/two"));
    assert!(csv.lines().any(|line| {
        line.starts_with("snapshot,horror/one,one,horror,2026-12-01,")
            && line.split(',').nth(13) == Some("")
    }));
    assert!(!horror.join("manifest.json").exists());
    assert!(!funny.join("manifest.json").exists());
}

#[test]
fn prepares_a_legacy_project_without_creating_a_manifest() {
    let scratch = Scratch::new("legacy");
    let project = scratch.path().join("legacy");
    write_project(&project, "legacy");
    let before = fs::read(project.join("project.json")).unwrap();
    let created = engine(&[
        "publish",
        "prepare",
        arg_path(&project),
        "--title",
        "Legacy",
        "--description",
        "No manifest.",
    ]);
    assert!(
        project.join("output/publishing/metadata.json").is_file(),
        "{}",
        text(&created)
    );
    let checklist =
        fs::read_to_string(project.join("output/publishing/publish-checklist.md")).unwrap();
    assert!(checklist.contains("- [fail] Thumbnail exists"));
    assert!(!project.join("manifest.json").exists());
    assert_eq!(fs::read(project.join("project.json")).unwrap(), before);

    let recorded = engine(&[
        "analytics",
        "record",
        arg_path(&project),
        "--date",
        "2026-12-03",
        "--views",
        "4",
    ]);
    assert!(recorded.status.success(), "{}", text(&recorded));
    assert!(!project.join("manifest.json").exists());
    assert_eq!(fs::read(project.join("project.json")).unwrap(), before);
}

fn snapshot_path(output: &Output) -> PathBuf {
    let stdout = String::from_utf8_lossy(&output.stdout);
    PathBuf::from(
        stdout_field(&stdout, "recorded 2026-")
            .split(" at ")
            .nth(1)
            .unwrap()
            .trim(),
    )
}

fn snapshot_count(project: &Path) -> usize {
    fs::read_dir(project.join("output/publishing/analytics"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("json"))
        .count()
}

fn stdout_field(stdout: &str, prefix: &str) -> String {
    stdout
        .lines()
        .find(|line| line.starts_with(prefix) || line.contains(prefix))
        .unwrap_or_else(|| panic!("missing {prefix} in {stdout}"))
        .split(prefix)
        .nth(1)
        .unwrap()
        .trim()
        .to_string()
}
