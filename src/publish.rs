//! Local publishing package for a manual YouTube Studio upload.
//!
//! This module writes text files and reads images. It does not upload, schedule,
//! or generate a title, description, thumbnail, or audience setting.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::config::load_project_file;
use crate::imageinfo;
use crate::manifest::{self, AssetType, is_safe_relative, normalize_relative};
use crate::qc::{self, QcOptions};
use crate::renderer::{self, Profile};
use crate::time::{format_timestamp, is_calendar_date};

const PACKAGE_FILES: [&str; 5] = [
    "metadata.json",
    "title.txt",
    "description.txt",
    "tags.txt",
    "publish-checklist.md",
];

/// Where the publishing files for one project are stored.
pub fn publishing_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("output").join("publishing")
}

fn status_path(project_dir: &Path) -> PathBuf {
    publishing_dir(project_dir).join("status.json")
}

/// State recorded only after an explicit status command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublishState {
    Draft,
    Ready,
    Uploaded,
    Published,
}

impl PublishState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Ready => "ready",
            Self::Uploaded => "uploaded",
            Self::Published => "published",
        }
    }
}

/// Metadata written to `metadata.json`. Empty strings were not supplied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishingMetadata {
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub hashtags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_publish_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub project_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishStatusRecord {
    pub status: PublishState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youtube_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MetadataInput {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    hashtags: Vec<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    planned_publish_date: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

/// Files and text used to build one publishing package.
pub struct PrepareRequest<'a> {
    pub project_dir: &'a Path,
    pub metadata_file: Option<&'a Path>,
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub tags: &'a [String],
    pub hashtags: &'a [String],
    pub language: Option<&'a str>,
    pub category: Option<&'a str>,
    pub thumbnail: Option<&'a str>,
    pub platform: Option<&'a str>,
    pub planned_publish_date: Option<&'a str>,
    pub notes: Option<&'a str>,
    pub video: Option<&'a Path>,
    pub force: bool,
}

pub struct PrepareReport {
    pub directory: PathBuf,
    pub checklist: String,
    pub automated_failures: usize,
    pub warnings: usize,
}

/// Read or update the manual publishing status.
pub struct StatusRequest<'a> {
    pub project_dir: &'a Path,
    pub set: Option<PublishState>,
    pub youtube_url: Option<&'a str>,
}

struct ResolvedThumbnail {
    path: Option<String>,
    exists: bool,
    detail: String,
    state: &'static str,
}

/// Write the publishing package. Existing package files stay in place unless
/// `force` is set. Status and analytics files are not reset.
pub fn prepare_publishing(request: &PrepareRequest<'_>) -> Result<PrepareReport> {
    let project_name = project_name(request.project_dir)?;
    let input = read_metadata_input(request.metadata_file)?;
    let metadata = assemble_metadata(request, &input, &project_name)?;
    let directory = publishing_dir(request.project_dir);
    if package_exists(&directory) && !request.force {
        bail!(
            "publishing package already exists: {} (pass --force to replace the generated files)",
            directory.display()
        );
    }

    let thumbnail = resolve_thumbnail(request.project_dir, metadata.thumbnail.clone())?;
    let metadata = PublishingMetadata {
        thumbnail: thumbnail.path.clone(),
        ..metadata
    };
    let video = resolve_video(request.project_dir, &project_name, request.video);
    let video_rel = video
        .as_ref()
        .map(|path| project_relative(request.project_dir, path));
    let metadata = PublishingMetadata {
        video: video_rel.clone(),
        ..metadata
    };
    let status = load_status(&status_path(request.project_dir))?
        .unwrap_or_else(|| draft_status(format_timestamp(SystemTime::now())));
    let checklist = build_checklist(&metadata, &thumbnail, video.as_deref(), &status);
    let failures = checklist.matches("\n- [fail] ").count();
    let warnings = checklist.matches("\n- [warn] ").count();

    if package_exists(&directory) && !request.force {
        bail!(
            "publishing package already exists: {} (pass --force to replace the generated files)",
            directory.display()
        );
    }
    write_package(&directory, &metadata, &checklist)?;
    if !status_path(request.project_dir).is_file() {
        write_atomic(&status_path(request.project_dir), &json_bytes(&status)?)?;
    }
    Ok(PrepareReport {
        directory,
        checklist,
        automated_failures: failures,
        warnings,
    })
}

pub fn format_prepare(report: &PrepareReport) -> String {
    format!(
        "{checklist}\npackage: {directory}\nautomated failures: {failures}\nwarnings: {warnings}\n",
        checklist = report.checklist,
        directory = report.directory.display(),
        failures = report.automated_failures,
        warnings = report.warnings,
    )
}

/// Print the recorded status, or store a status the user set explicitly.
pub fn publishing_status(request: &StatusRequest<'_>) -> Result<PublishStatusRecord> {
    let _project_name = project_name(request.project_dir)?;
    let path = status_path(request.project_dir);
    if request.set.is_none() && request.youtube_url.is_none() {
        return load_status(&path)?
            .ok_or_else(|| anyhow!("publishing status has not been recorded"));
    }

    let mut record = load_status(&path)?.unwrap_or_else(|| PublishStatusRecord {
        status: PublishState::Draft,
        youtube_url: None,
        uploaded_at: None,
        published_at: None,
        updated_at: String::new(),
    });
    if let Some(url) = request.youtube_url {
        record.youtube_url = Some(validate_youtube_url(url)?);
    }
    let now = format_timestamp(SystemTime::now());
    if let Some(state) = request.set {
        if state == PublishState::Published && record.youtube_url.is_none() {
            bail!("a YouTube URL is required when setting status to published");
        }
        record.status = state;
        if state == PublishState::Uploaded && record.uploaded_at.is_none() {
            record.uploaded_at = Some(now.clone());
        }
        if state == PublishState::Published && record.published_at.is_none() {
            record.published_at = Some(now.clone());
        }
    }
    record.updated_at = now;
    write_atomic(&path, &json_bytes(&record)?)?;
    Ok(record)
}

pub fn format_status(record: &PublishStatusRecord) -> String {
    format!(
        "status: {status}\nyoutube_url: {url}\nuploaded_at: {uploaded}\npublished_at: {published}\nupdated_at: {updated}\n",
        status = record.status.as_str(),
        url = record.youtube_url.as_deref().unwrap_or("(not recorded)"),
        uploaded = record.uploaded_at.as_deref().unwrap_or("(not recorded)"),
        published = record.published_at.as_deref().unwrap_or("(not recorded)"),
        updated = record.updated_at,
    )
}

fn project_name(project_dir: &Path) -> Result<String> {
    let path = project_dir.join("project.json");
    if !path.is_file() {
        bail!("project.json not found in {}", project_dir.display());
    }
    let config = load_project_file(&path)?;
    Ok(config.name)
}

fn read_metadata_input(path: Option<&Path>) -> Result<MetadataInput> {
    let Some(path) = path else {
        return Ok(MetadataInput::default());
    };
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))
}

fn assemble_metadata(
    request: &PrepareRequest<'_>,
    input: &MetadataInput,
    project_name: &str,
) -> Result<PublishingMetadata> {
    let title = supplied_text(request.title, input.title.as_deref());
    let description = supplied_text(request.description, input.description.as_deref());
    validate_line("title", &title, 100)?;
    validate_prose("description", &description, 5000)?;
    let tags = if request.tags.is_empty() {
        clean_list("tag", &input.tags)?
    } else {
        clean_list("tag", request.tags)?
    };
    let hashtags = if request.hashtags.is_empty() {
        clean_list("hashtag", &input.hashtags)?
    } else {
        clean_list("hashtag", request.hashtags)?
    };
    if tags.len() > 50 {
        bail!("at most 50 tags can be stored");
    }
    if hashtags.len() > 30 {
        bail!("at most 30 hashtags can be stored");
    }
    let language = optional_line(
        "language",
        supplied_text(request.language, input.language.as_deref()),
        35,
    )?;
    let category = optional_line(
        "category",
        supplied_text(request.category, input.category.as_deref()),
        80,
    )?;
    let platform = {
        let value = supplied_text(request.platform, input.platform.as_deref());
        let value = if value.is_empty() {
            "youtube".to_string()
        } else {
            value
        };
        validate_line("platform", &value, 40)?;
        value
    };
    let planned_publish_date = optional_line(
        "planned publish date",
        supplied_text(
            request.planned_publish_date,
            input.planned_publish_date.as_deref(),
        ),
        10,
    )?;
    if let Some(date) = &planned_publish_date
        && !is_calendar_date(date)
    {
        bail!("planned publish date must be YYYY-MM-DD");
    }
    let notes = {
        let value = supplied_text(request.notes, input.notes.as_deref());
        validate_prose("notes", &value, 5000)?;
        if value.is_empty() { None } else { Some(value) }
    };
    let thumbnail = {
        let value = supplied_text(request.thumbnail, input.thumbnail.as_deref());
        if value.is_empty() { None } else { Some(value) }
    };
    Ok(PublishingMetadata {
        title,
        description,
        tags,
        hashtags,
        language,
        category,
        thumbnail,
        platform,
        planned_publish_date,
        notes,
        project_name: project_name.to_string(),
        video: None,
    })
}

fn supplied_text(cli: Option<&str>, file: Option<&str>) -> String {
    cli.map(str::trim)
        .or_else(|| file.map(str::trim))
        .unwrap_or("")
        .to_string()
}

fn optional_line(label: &str, value: String, max: usize) -> Result<Option<String>> {
    if value.is_empty() {
        return Ok(None);
    }
    validate_line(label, &value, max)?;
    Ok(Some(value))
}

fn validate_line(label: &str, value: &str, max: usize) -> Result<()> {
    if value.chars().any(char::is_control) {
        bail!("{label} contains a control character");
    }
    if value.chars().count() > max {
        bail!("{label} is longer than {max} characters");
    }
    Ok(())
}

fn validate_prose(label: &str, value: &str, max: usize) -> Result<()> {
    if value.chars().any(is_disallowed_prose) {
        bail!("{label} contains a control character");
    }
    if value.chars().count() > max {
        bail!("{label} is longer than {max} characters");
    }
    Ok(())
}

fn is_disallowed_prose(ch: char) -> bool {
    ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t'
}

fn clean_list(label: &str, values: &[String]) -> Result<Vec<String>> {
    values
        .iter()
        .map(|value| {
            let value = value.trim();
            if value.is_empty() {
                bail!("{label} is empty");
            }
            validate_line(label, value, 100)?;
            Ok(value.to_string())
        })
        .collect()
}

fn resolve_thumbnail(project_dir: &Path, requested: Option<String>) -> Result<ResolvedThumbnail> {
    let manifest_path = manifest::manifest_path(project_dir);
    let manifest = if manifest_path.is_file() {
        Some(manifest::load_manifest_file(&manifest_path)?)
    } else {
        None
    };
    let selection = match (&requested, &manifest) {
        (Some(value), Some(manifest)) => {
            if let Some(asset) = manifest.assets.iter().find(|asset| asset.id == *value) {
                if asset.kind != AssetType::Thumbnail {
                    bail!(
                        "asset '{value}' is a {}, not a thumbnail",
                        asset.kind.as_str()
                    );
                }
                Some(asset.path.clone())
            } else {
                Some(lexical_relative(value)?)
            }
        }
        (Some(value), None) => Some(lexical_relative(value)?),
        (None, Some(manifest)) => {
            let thumbs: Vec<_> = manifest
                .assets
                .iter()
                .filter(|asset| asset.kind == AssetType::Thumbnail)
                .collect();
            match thumbs.as_slice() {
                [] => None,
                [one] => Some(one.path.clone()),
                many => {
                    return Ok(ResolvedThumbnail {
                        path: None,
                        exists: false,
                        detail: format!(
                            "not checked because no thumbnail was selected (manifest lists {})",
                            many.len()
                        ),
                        state: "fail",
                    });
                }
            }
        }
        (None, None) => None,
    };
    let Some(relative) = selection else {
        return Ok(ResolvedThumbnail {
            path: None,
            exists: false,
            detail: "not checked because no thumbnail was selected".to_string(),
            state: "fail",
        });
    };
    if !is_safe_relative(&normalize_relative(&relative)) {
        bail!("thumbnail path escapes the project: {relative}");
    }
    let stored = normalize_relative(&relative);
    let full = project_dir.join(Path::new(&stored));
    if !full.is_file() {
        return Ok(ResolvedThumbnail {
            path: Some(stored),
            exists: false,
            detail: "not checked because the thumbnail file is missing".to_string(),
            state: "fail",
        });
    }
    ensure_inside_project(project_dir, &full)?;
    let file_size = fs::metadata(&full)
        .with_context(|| format!("failed to read {}", full.display()))?
        .len();
    let size = match imageinfo::read_image_size(&full) {
        Ok(size) => size,
        Err(err) => {
            return Ok(ResolvedThumbnail {
                path: Some(stored),
                exists: true,
                detail: format!("could not read the image ({err:#})"),
                state: "fail",
            });
        }
    };
    if let Some(warning) = imageinfo::youtube_thumbnail_warning(size, file_size) {
        return Ok(ResolvedThumbnail {
            path: Some(stored),
            exists: true,
            detail: warning,
            state: "warn",
        });
    }
    Ok(ResolvedThumbnail {
        path: Some(stored),
        exists: true,
        detail: format!("{}x{}", size.width, size.height),
        state: "pass",
    })
}

fn lexical_relative(value: &str) -> Result<String> {
    let normalized = normalize_relative(value.trim());
    let path = Path::new(&normalized);
    if path.is_absolute() {
        bail!("thumbnail must already be inside the project: {value}");
    }
    if !is_safe_relative(&normalized) {
        bail!("thumbnail path escapes the project: {value}");
    }
    Ok(normalized)
}

fn ensure_inside_project(project_dir: &Path, file: &Path) -> Result<()> {
    let root = project_dir
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", project_dir.display()))?;
    let full = file
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", file.display()))?;
    if full.starts_with(&root) {
        Ok(())
    } else {
        bail!("thumbnail is outside the project: {}", file.display())
    }
}

fn resolve_video(
    project_dir: &Path,
    project_name: &str,
    explicit: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(if path.is_absolute() {
            path.to_path_buf()
        } else {
            project_dir.join(path)
        });
    }
    let production = renderer::output_path(project_dir, project_name, Profile::Production);
    if production.is_file() {
        return Some(production);
    }
    let preview = renderer::output_path(project_dir, project_name, Profile::Preview);
    if preview.is_file() {
        return Some(preview);
    }
    None
}

fn build_checklist(
    metadata: &PublishingMetadata,
    thumbnail: &ResolvedThumbnail,
    video: Option<&Path>,
    status: &PublishStatusRecord,
) -> String {
    let mut lines = vec![
        "# Publishing checklist".to_string(),
        String::new(),
        "Automated checks were run by shorts-engine. Manual actions are done in YouTube Studio. This command does not upload the video."
            .to_string(),
        String::new(),
        "## Automated checks".to_string(),
        String::new(),
    ];
    match video {
        Some(path) if path.is_file() => {
            push_check(
                &mut lines,
                "pass",
                &format!("Final video exists: {}", project_relative_or_display(path)),
            );
            match qc::check_video(path, &QcOptions::default()) {
                Ok(report) => {
                    if report.passed() {
                        push_check(&mut lines, "pass", "QC passed");
                    } else {
                        push_check(
                            &mut lines,
                            "fail",
                            &format!("QC passed: {}", report.failed_checks.join("; ")),
                        );
                    }
                    push_resolution(&mut lines, &report);
                    if report.audio.is_some() {
                        push_check(&mut lines, "pass", "Audio stream exists");
                    } else {
                        push_check(
                            &mut lines,
                            "fail",
                            "Audio stream exists: audio stream is missing",
                        );
                    }
                }
                Err(err) => {
                    push_check(&mut lines, "fail", &format!("QC passed: {err:#}"));
                    push_check(
                        &mut lines,
                        "fail",
                        "Resolution is 1080x1920 and the frame rate is 30 fps: not checked",
                    );
                    push_check(&mut lines, "fail", "Audio stream exists: not checked");
                }
            }
        }
        Some(path) => {
            push_check(
                &mut lines,
                "fail",
                &format!(
                    "Final video exists: file not found: {}",
                    project_relative_or_display(path)
                ),
            );
            push_missing_video(&mut lines);
        }
        None => {
            push_check(
                &mut lines,
                "fail",
                "Final video exists: no rendered file was found",
            );
            push_missing_video(&mut lines);
        }
    }
    push_check(&mut lines, "pass", "Metadata is available");
    if thumbnail.exists {
        let path = thumbnail.path.as_deref().unwrap_or("thumbnail");
        push_check(&mut lines, "pass", &format!("Thumbnail exists: {path}"));
    } else if let Some(path) = &thumbnail.path {
        push_check(
            &mut lines,
            "fail",
            &format!("Thumbnail exists: file not found: {path}"),
        );
    } else {
        push_check(
            &mut lines,
            "fail",
            &format!("Thumbnail exists: {}", thumbnail.detail),
        );
    }
    push_check(
        &mut lines,
        thumbnail.state,
        &format!("Thumbnail dimensions: {}", thumbnail.detail),
    );
    if metadata.title.is_empty() {
        push_check(&mut lines, "fail", "Title is not empty");
    } else {
        push_check(&mut lines, "pass", "Title is not empty");
    }
    if metadata.description.is_empty() {
        push_check(&mut lines, "fail", "Description is not empty");
    } else {
        push_check(&mut lines, "pass", "Description is not empty");
    }
    lines.push(String::new());
    lines.push("## Manual actions".to_string());
    lines.push(String::new());
    push_check(
        &mut lines,
        "manual",
        "Confirm the audience setting in YouTube Studio. This command does not set it.",
    );
    push_check(
        &mut lines,
        "manual",
        &format!(
            "Upload the video in YouTube Studio. Recorded status: {}. This command does not upload the video.",
            status.status.as_str()
        ),
    );
    lines.push(String::new());
    lines.push("## Recorded status".to_string());
    lines.push(String::new());
    lines.push(format!("status: {}", status.status.as_str()));
    lines.push(format!(
        "youtube_url: {}",
        status.youtube_url.as_deref().unwrap_or("(not recorded)")
    ));
    lines.push(format!(
        "uploaded_at: {}",
        status.uploaded_at.as_deref().unwrap_or("(not recorded)")
    ));
    lines.push(format!(
        "published_at: {}",
        status.published_at.as_deref().unwrap_or("(not recorded)")
    ));
    lines.push(String::new());
    lines.join("\n")
}

fn push_missing_video(lines: &mut Vec<String>) {
    push_check(
        lines,
        "fail",
        "QC passed: not checked because the rendered file is missing",
    );
    push_check(
        lines,
        "fail",
        "Resolution is 1080x1920 and the frame rate is 30 fps: not checked because the rendered file is missing",
    );
    push_check(
        lines,
        "fail",
        "Audio stream exists: not checked because the rendered file is missing",
    );
}

fn push_resolution(lines: &mut Vec<String>, report: &qc::QualityReport) {
    let Some(video) = &report.video else {
        push_check(
            lines,
            "fail",
            "Resolution is 1080x1920 and the frame rate is 30 fps: video stream is missing",
        );
        return;
    };
    let width = video.width;
    let height = video.height;
    let fps = video.frame_rate;
    let ok = width == Some(1080)
        && height == Some(1920)
        && fps.is_some_and(|fps| (fps - 30.0).abs() <= 0.05);
    let detail = format!(
        "{}x{} at {} fps",
        width.map_or("unknown".to_string(), |value| value.to_string()),
        height.map_or("unknown".to_string(), |value| value.to_string()),
        fps.map_or("unknown".to_string(), |value| format!("{value}"))
    );
    push_check(
        lines,
        if ok { "pass" } else { "fail" },
        &format!("Resolution is 1080x1920 and the frame rate is 30 fps: {detail}"),
    );
}

fn push_check(lines: &mut Vec<String>, state: &str, text: &str) {
    lines.push(format!("- [{state}] {text}"));
}

fn write_package(directory: &Path, metadata: &PublishingMetadata, checklist: &str) -> Result<()> {
    fs::create_dir_all(directory)
        .with_context(|| format!("failed to create {}", directory.display()))?;
    write_atomic(&directory.join("metadata.json"), &json_bytes(metadata)?)?;
    write_atomic(
        &directory.join("title.txt"),
        format!("{}\n", metadata.title).as_bytes(),
    )?;
    write_atomic(
        &directory.join("description.txt"),
        format!("{}\n", metadata.description).as_bytes(),
    )?;
    write_atomic(&directory.join("tags.txt"), tags_text(metadata).as_bytes())?;
    write_atomic(
        &directory.join("publish-checklist.md"),
        checklist.as_bytes(),
    )?;
    Ok(())
}

fn tags_text(metadata: &PublishingMetadata) -> String {
    let mut text = String::new();
    for tag in &metadata.tags {
        text.push_str(tag);
        text.push('\n');
    }
    if !metadata.hashtags.is_empty() {
        if !metadata.tags.is_empty() {
            text.push('\n');
        }
        for tag in &metadata.hashtags {
            text.push_str(tag);
            text.push('\n');
        }
    }
    text
}

fn package_exists(directory: &Path) -> bool {
    PACKAGE_FILES
        .iter()
        .any(|name| directory.join(name).exists())
}

fn draft_status(now: String) -> PublishStatusRecord {
    PublishStatusRecord {
        status: PublishState::Draft,
        youtube_url: None,
        uploaded_at: None,
        published_at: None,
        updated_at: now,
    }
}

fn load_status(path: &Path) -> Result<Option<PublishStatusRecord>> {
    if !path.is_file() {
        return Ok(None);
    }
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let record = serde_json::from_str(&text)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(Some(record))
}

fn validate_youtube_url(url: &str) -> Result<String> {
    let url = url.trim();
    let prefixes = [
        "https://www.youtube.com/",
        "https://youtube.com/",
        "https://youtu.be/",
    ];
    let accepted = prefixes
        .iter()
        .any(|prefix| url.starts_with(prefix) && url.len() > prefix.len());
    if !accepted || url.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        bail!("YouTube URL must be an https link to a video on youtube.com or youtu.be");
    }
    Ok(url.to_string())
}

fn json_bytes(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value).context("failed to encode JSON")?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let temporary = sibling(path, ".partial");
    if let Err(err) = fs::write(&temporary, bytes) {
        return Err(err).with_context(|| format!("failed to write {}", temporary.display()));
    }
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(_) if path.exists() => {
            let backup = sibling(path, ".bak");
            if let Err(err) = fs::rename(path, &backup) {
                let _ = fs::remove_file(&temporary);
                return Err(err).with_context(|| format!("failed to replace {}", path.display()));
            }
            if let Err(err) = fs::rename(&temporary, path) {
                let _ = fs::rename(&backup, path);
                let _ = fs::remove_file(&temporary);
                return Err(err).with_context(|| format!("failed to replace {}", path.display()));
            }
            let _ = fs::remove_file(&backup);
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&temporary);
            Err(err).with_context(|| format!("failed to write {}", path.display()))
        }
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn project_relative(project_dir: &Path, path: &Path) -> String {
    match path.strip_prefix(project_dir) {
        Ok(relative) if !relative.as_os_str().is_empty() => slash_path(relative),
        _ => slash_path(path),
    }
}

fn project_relative_or_display(path: &Path) -> String {
    slash_path(path)
}

fn slash_path(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "shorts-engine-publish-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_project(dir: &Path, name: &str) {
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
            let pixels = vec![12_u8; width as usize * height as usize * 3];
            writer.write_image_data(&pixels).unwrap();
        }
        fs::write(path, &encoded).unwrap();
        encoded
    }

    fn prepare<'a>(dir: &'a Path, title: Option<&'a str>, force: bool) -> Result<PrepareReport> {
        prepare_publishing(&PrepareRequest {
            project_dir: dir,
            metadata_file: None,
            title,
            description: Some("A description."),
            tags: &[],
            hashtags: &[],
            language: None,
            category: None,
            thumbnail: None,
            platform: None,
            planned_publish_date: None,
            notes: None,
            video: None,
            force,
        })
    }

    #[test]
    fn creates_a_package_and_refuses_to_replace_it() {
        let temp = TempDir::new("package");
        write_project(&temp.0, "night watch");
        let report = prepare(&temp.0, Some("Night watch"), false).unwrap();
        assert!(report.checklist.contains("- [pass] Metadata is available"));
        assert!(
            report
                .checklist
                .contains("- [manual] Confirm the audience setting")
        );
        assert!(report.checklist.contains("does not upload the video"));
        let metadata = fs::read(temp.0.join("output/publishing/metadata.json")).unwrap();
        let title = fs::read(temp.0.join("output/publishing/title.txt")).unwrap();
        let again = prepare(&temp.0, Some("Replacement"), false);
        assert!(again.is_err(), "the second prepare should be refused");
        assert_eq!(
            fs::read(temp.0.join("output/publishing/metadata.json")).unwrap(),
            metadata
        );
        assert_eq!(
            fs::read(temp.0.join("output/publishing/title.txt")).unwrap(),
            title
        );
        assert_eq!(title, b"Night watch\n");
    }

    #[test]
    fn keeps_unicode_metadata_and_a_unicode_thumbnail_name() {
        let temp = TempDir::new("unicode");
        write_project(&temp.0, "café night");
        let image = temp.0.join("thumbnails").join("café.png");
        let original = write_png(&image, 1280, 720);
        fs::write(
            temp.0.join("manifest.json"),
            r#"{
  "assets": [{
    "id": "cover",
    "type": "thumbnail",
    "path": "thumbnails/café.png",
    "size": 1,
    "format": "png",
    "imported_at": "2026-12-03T00:00:00.000Z"
  }],
  "characters": []
}
"#,
        )
        .unwrap();
        let tags = vec!["夜".to_string()];
        let report = prepare_publishing(&PrepareRequest {
            project_dir: &temp.0,
            metadata_file: None,
            title: Some("こんにちは café"),
            description: Some("説明 \"quotes\""),
            tags: &tags,
            hashtags: &["#shorts".to_string()],
            language: Some("ja"),
            category: Some("horror"),
            thumbnail: Some("cover"),
            platform: None,
            planned_publish_date: Some("2026-12-10"),
            notes: Some("手動"),
            video: None,
            force: false,
        })
        .unwrap();
        assert!(
            report
                .checklist
                .contains("- [pass] Thumbnail dimensions: 1280x720")
        );
        assert!(!report.checklist.contains("unsuitable"));
        let title = fs::read_to_string(temp.0.join("output/publishing/title.txt")).unwrap();
        assert_eq!(title, "こんにちは café\n");
        let metadata: PublishingMetadata = serde_json::from_str(
            &fs::read_to_string(temp.0.join("output/publishing/metadata.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata.thumbnail.as_deref(), Some("thumbnails/café.png"));
        assert_eq!(metadata.project_name, "café night");
        assert_eq!(metadata.tags, vec!["夜".to_string()]);
        assert_eq!(fs::read(&image).unwrap(), original);
    }

    #[test]
    fn reports_missing_metadata_without_inventing_copy() {
        let temp = TempDir::new("missing-meta");
        write_project(&temp.0, "empty copy");
        let report = prepare_publishing(&PrepareRequest {
            project_dir: &temp.0,
            metadata_file: None,
            title: None,
            description: None,
            tags: &[],
            hashtags: &[],
            language: None,
            category: None,
            thumbnail: None,
            platform: None,
            planned_publish_date: None,
            notes: None,
            video: None,
            force: false,
        })
        .unwrap();
        assert!(report.checklist.contains("- [fail] Title is not empty"));
        assert!(
            report
                .checklist
                .contains("- [fail] Description is not empty")
        );
        assert_eq!(
            fs::read_to_string(temp.0.join("output/publishing/title.txt")).unwrap(),
            "\n"
        );
        assert_eq!(
            fs::read_to_string(temp.0.join("output/publishing/description.txt")).unwrap(),
            "\n"
        );
        let metadata: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(temp.0.join("output/publishing/metadata.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata["title"], "");
        assert_eq!(metadata["description"], "");
        assert!(
            metadata
                .get("hashtags")
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn warns_about_thumbnail_dimensions_without_changing_the_file() {
        let temp = TempDir::new("thumb");
        write_project(&temp.0, "thumb");
        let image = temp.0.join("thumbnails").join("tiny.png");
        let original = write_png(&image, 1, 1);
        let report = prepare_publishing(&PrepareRequest {
            project_dir: &temp.0,
            metadata_file: None,
            title: Some("Thumb"),
            description: Some("Description"),
            tags: &[],
            hashtags: &[],
            language: None,
            category: None,
            thumbnail: Some("thumbnails/tiny.png"),
            platform: None,
            planned_publish_date: None,
            notes: None,
            video: None,
            force: false,
        })
        .unwrap();
        assert!(report.checklist.contains("- [warn] Thumbnail dimensions:"));
        assert!(report.checklist.contains("unsuitable"));
        assert!(report.checklist.contains("1x1"));
        assert_eq!(fs::read(image).unwrap(), original);
        assert!(!temp.0.join("manifest.json").exists());
    }

    #[test]
    fn stores_status_and_a_manual_youtube_url() {
        let temp = TempDir::new("status");
        write_project(&temp.0, "status");
        let project_bytes = fs::read(temp.0.join("project.json")).unwrap();
        prepare(&temp.0, Some("Status"), false).unwrap();
        let uploaded = publishing_status(&StatusRequest {
            project_dir: &temp.0,
            set: Some(PublishState::Uploaded),
            youtube_url: None,
        })
        .unwrap();
        assert_eq!(uploaded.status, PublishState::Uploaded);
        assert!(uploaded.uploaded_at.is_some());
        assert!(uploaded.published_at.is_none());
        assert!(uploaded.youtube_url.is_none());
        let again = publishing_status(&StatusRequest {
            project_dir: &temp.0,
            set: Some(PublishState::Uploaded),
            youtube_url: None,
        })
        .unwrap();
        assert_eq!(again.uploaded_at, uploaded.uploaded_at);
        let missing_url = publishing_status(&StatusRequest {
            project_dir: &temp.0,
            set: Some(PublishState::Published),
            youtube_url: None,
        });
        assert!(missing_url.is_err());
        let published = publishing_status(&StatusRequest {
            project_dir: &temp.0,
            set: Some(PublishState::Published),
            youtube_url: Some("https://www.youtube.com/shorts/abc123"),
        })
        .unwrap();
        assert_eq!(published.status, PublishState::Published);
        assert_eq!(
            published.youtube_url.as_deref(),
            Some("https://www.youtube.com/shorts/abc123")
        );
        assert!(published.published_at.is_some());
        assert_eq!(published.uploaded_at, uploaded.uploaded_at);
        let saved: PublishStatusRecord = serde_json::from_str(
            &fs::read_to_string(temp.0.join("output/publishing/status.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved, published);
        assert_eq!(
            fs::read(temp.0.join("project.json")).unwrap(),
            project_bytes
        );
        let forced = prepare(&temp.0, Some("Renamed"), true).unwrap();
        assert!(forced.checklist.contains("Recorded status: published"));
        let still: PublishStatusRecord = serde_json::from_str(
            &fs::read_to_string(temp.0.join("output/publishing/status.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(still.youtube_url, published.youtube_url);
        assert_eq!(still.published_at, published.published_at);
    }

    #[test]
    fn prepares_a_legacy_project_without_creating_a_manifest() {
        let temp = TempDir::new("legacy");
        write_project(&temp.0, "legacy");
        let before = fs::read(temp.0.join("project.json")).unwrap();
        let report = prepare(&temp.0, Some("Legacy"), false).unwrap();
        assert!(report.checklist.contains("- [fail] Thumbnail exists"));
        assert!(!temp.0.join("manifest.json").exists());
        assert_eq!(fs::read(temp.0.join("project.json")).unwrap(), before);
    }
}
