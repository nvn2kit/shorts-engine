//! Render every project under a content directory.
//!
//! Discovery and scheduling live here. Each job calls the existing
//! `render_project` and then `check_video`. Jobs do not share a working
//! directory or a renderer.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::qc::{self, QcOptions};
use crate::renderer::{self, Profile};
use crate::time::format_timestamp;
use crate::validator;

const MAX_JOBS: u32 = 64;
const MAX_RETRIES: u32 = 10;
const RETRY_DELAY: Duration = Duration::from_millis(250);

/// Settings for one batch. `cancel` becomes true when the process is interrupted.
pub struct BatchRequest<'a> {
    pub content_dir: &'a Path,
    pub profile: Profile,
    pub jobs: u32,
    pub retries: u32,
    pub cancel: &'a AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Success,
    Failed,
    Invalid,
    Skipped,
    QcFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectRecord {
    pub project_dir: String,
    pub status: ProjectStatus,
    pub output: Option<String>,
    pub duration_ms: u128,
    pub attempts: u32,
    pub retry_attempts: u32,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatchReport {
    pub batch_id: String,
    pub started_at: String,
    pub finished_at: String,
    pub profile: String,
    pub jobs: u32,
    pub retries: u32,
    pub discovered: usize,
    pub successful: Vec<String>,
    pub failed: Vec<String>,
    pub invalid: Vec<String>,
    pub skipped: Vec<String>,
    pub qc_failures: Vec<String>,
    pub interrupted: bool,
    pub projects: Vec<ProjectRecord>,
    #[serde(skip)]
    pub report_path: PathBuf,
}

impl BatchReport {
    pub fn has_problems(&self) -> bool {
        !self.failed.is_empty() || !self.invalid.is_empty() || !self.qc_failures.is_empty()
    }
}

/// Find project directories in sorted path order.
///
/// A project is a directory that contains `project.json`. Directories without
/// that file are ignored. Symbolic links are not followed.
pub fn discover_projects(content_dir: &Path) -> Result<Vec<PathBuf>> {
    if !content_dir.exists() {
        bail!("content directory not found: {}", content_dir.display());
    }
    if !content_dir.is_dir() {
        bail!("content path is not a directory: {}", content_dir.display());
    }
    let mut found = Vec::new();
    walk_projects(content_dir, &mut found)?;
    found.sort();
    Ok(found)
}

/// Validate, render, and check every discovered project.
///
/// One project's failure does not stop the others. The JSON report is written
/// even when some projects fail.
pub fn run_batch(request: &BatchRequest<'_>) -> Result<BatchReport> {
    if request.jobs == 0 || request.jobs > MAX_JOBS {
        bail!("jobs must be from 1 to {MAX_JOBS}");
    }
    if request.retries > MAX_RETRIES {
        bail!("retries must be from 0 to {MAX_RETRIES}");
    }
    let started = SystemTime::now();
    let started_at = format_timestamp(started);
    let projects = discover_projects(request.content_dir)?;
    let discovered = projects.len();
    let mut records = vec![None; discovered];
    if discovered > 0 {
        run_pool(request, &projects, &mut records);
    }
    let records: Vec<ProjectRecord> = records
        .into_iter()
        .enumerate()
        .map(|(index, record)| {
            record.unwrap_or_else(|| cancelled_record(request.content_dir, &projects[index]))
        })
        .collect();

    let mut report = summarize(request, started_at, records);
    report.interrupted = request.cancel.load(Ordering::SeqCst);
    report.finished_at = format_timestamp(SystemTime::now());
    let path = report_path(request.content_dir, &report.batch_id);
    write_report(&path, &report)?;
    report.report_path = path;
    Ok(report)
}

/// Terminal summary. Per-project lines are printed as each job finishes.
pub fn format_summary(report: &BatchReport) -> String {
    format!(
        "\
batch {id}
profile {profile}
jobs {jobs}
retries {retries}
discovered {discovered}
successful {successful}
failed {failed}
invalid {invalid}
skipped {skipped}
qc failures {qc}
report {path}
",
        id = report.batch_id,
        profile = report.profile,
        jobs = report.jobs,
        retries = report.retries,
        discovered = report.discovered,
        successful = report.successful.len(),
        failed = report.failed.len(),
        invalid = report.invalid.len(),
        skipped = report.skipped.len(),
        qc = report.qc_failures.len(),
        path = report.report_path.display(),
    )
}

pub(crate) fn is_transient_render_error(message: &str) -> bool {
    let msg = message.to_ascii_lowercase();
    const PERMANENT: &[&str] = &[
        "validation failed",
        "already exists",
        "not found",
        "not a directory",
        "invalid project",
        "invalid data",
        "no video stream",
        "was not found on path",
        "must not",
        "must be",
        "quality check",
        "cancelled",
    ];
    if PERMANENT.iter().any(|marker| msg.contains(marker)) {
        return false;
    }
    const TRANSIENT: &[&str] = &[
        "ffmpeg failed",
        "ffprobe failed",
        "failed to start ffmpeg",
        "failed to start ffprobe",
        "failed to normalize",
        "failed to concatenate",
        "failed to mix audio",
        "failed to burn subtitles",
        "resource temporarily unavailable",
        "timed out",
    ];
    TRANSIENT.iter().any(|marker| msg.contains(marker))
}

fn walk_projects(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    if dir.join("project.json").is_file() {
        found.push(dir.to_path_buf());
    }
    let mut entries = fs::read_dir(dir)
        .with_context(|| format!("failed to read {}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("failed to read {}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = fs::symlink_metadata(&path)
            .with_context(|| format!("failed to inspect {}", path.display()))?
            .file_type();
        if kind.is_symlink() || !kind.is_dir() {
            continue;
        }
        walk_projects(&path, found)?;
    }
    Ok(())
}

fn run_pool(
    request: &BatchRequest<'_>,
    projects: &[PathBuf],
    records: &mut [Option<ProjectRecord>],
) {
    let next = Mutex::new(0usize);
    let output = Mutex::new(());
    let stored = Mutex::new(records);
    let workers = request.jobs.min(projects.len() as u32);
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    if request.cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    let index = {
                        let mut cursor = lock(&next);
                        if *cursor >= projects.len() {
                            break;
                        }
                        let index = *cursor;
                        *cursor += 1;
                        index
                    };
                    let record = run_one(request, &projects[index]);
                    print_record(&output, &record);
                    lock(&stored)[index] = Some(record);
                }
            });
        }
    });
}

fn run_one(request: &BatchRequest<'_>, project_dir: &Path) -> ProjectRecord {
    let started = Instant::now();
    let label = relative_display(request.content_dir, project_dir);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        render_with_retries(request, project_dir, &label, started)
    }));
    match outcome {
        Ok(record) => record,
        Err(_) => ProjectRecord {
            project_dir: label,
            status: ProjectStatus::Failed,
            output: None,
            duration_ms: started.elapsed().as_millis(),
            attempts: 1,
            retry_attempts: 0,
            error: Some("render panicked".to_string()),
        },
    }
}

fn render_with_retries(
    request: &BatchRequest<'_>,
    project_dir: &Path,
    label: &str,
    started: Instant,
) -> ProjectRecord {
    let config = match validator::validate_project(project_dir) {
        Ok(config) => config,
        Err(err) => {
            return finish(
                label,
                ProjectStatus::Invalid,
                None,
                started,
                1,
                Some(format!("{err:#}")),
            );
        }
    };
    let destination = renderer::output_path(project_dir, &config.name, request.profile);
    if destination.exists() {
        return finish(
            label,
            ProjectStatus::Skipped,
            Some(destination.display().to_string()),
            started,
            1,
            Some(format!("output already exists: {}", destination.display())),
        );
    }

    let mut attempt = 0u32;
    let max_attempts = request.retries + 1;
    loop {
        attempt += 1;
        if request.cancel.load(Ordering::SeqCst) {
            return finish(
                label,
                ProjectStatus::Skipped,
                None,
                started,
                attempt,
                Some("cancelled".to_string()),
            );
        }
        match renderer::render_project(project_dir, request.profile) {
            Ok(output) => {
                let qc = match qc::check_video(&output, &QcOptions::default()) {
                    Ok(report) if report.passed() => {
                        return finish(
                            label,
                            ProjectStatus::Success,
                            Some(output.display().to_string()),
                            started,
                            attempt,
                            None,
                        );
                    }
                    Ok(report) => report.failed_checks.join("; "),
                    Err(err) => format!("{err:#}"),
                };
                return finish(
                    label,
                    ProjectStatus::QcFailed,
                    Some(output.display().to_string()),
                    started,
                    attempt,
                    Some(qc),
                );
            }
            Err(err) => {
                let message = format!("{err:#}");
                let retry = attempt < max_attempts
                    && !request.cancel.load(Ordering::SeqCst)
                    && is_transient_render_error(&message);
                if !retry {
                    return finish(
                        label,
                        ProjectStatus::Failed,
                        None,
                        started,
                        attempt,
                        Some(message),
                    );
                }
                eprintln!("retry {attempt}/{max_attempts} {label}: {message}");
                wait_for_retry(request.cancel);
                if request.cancel.load(Ordering::SeqCst) {
                    return finish(
                        label,
                        ProjectStatus::Failed,
                        None,
                        started,
                        attempt,
                        Some(message),
                    );
                }
            }
        }
    }
}

fn finish(
    label: &str,
    status: ProjectStatus,
    output: Option<String>,
    started: Instant,
    attempts: u32,
    error: Option<String>,
) -> ProjectRecord {
    ProjectRecord {
        project_dir: label.to_string(),
        status,
        output,
        duration_ms: started.elapsed().as_millis(),
        attempts,
        retry_attempts: attempts.saturating_sub(1),
        error,
    }
}

fn cancelled_record(content_dir: &Path, project_dir: &Path) -> ProjectRecord {
    ProjectRecord {
        project_dir: relative_display(content_dir, project_dir),
        status: ProjectStatus::Skipped,
        output: None,
        duration_ms: 0,
        attempts: 0,
        retry_attempts: 0,
        error: Some("cancelled".to_string()),
    }
}

fn wait_for_retry(cancel: &AtomicBool) {
    let step = Duration::from_millis(50);
    let mut remaining = RETRY_DELAY;
    while remaining > Duration::ZERO {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        let slice = step.min(remaining);
        thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
}

fn print_record(output: &Mutex<()>, record: &ProjectRecord) {
    let _guard = lock(output);
    match record.status {
        ProjectStatus::Success => {
            println!(
                "rendered {} -> {}",
                record.project_dir,
                record.output.as_deref().unwrap_or("")
            );
        }
        ProjectStatus::Failed => {
            eprintln!(
                "error: {}: {}",
                record.project_dir,
                record.error.as_deref().unwrap_or("render failed")
            );
            println!("failed {}", record.project_dir);
        }
        ProjectStatus::Invalid => {
            eprintln!(
                "error: {}: {}",
                record.project_dir,
                record.error.as_deref().unwrap_or("invalid project")
            );
            println!("invalid {}", record.project_dir);
        }
        ProjectStatus::Skipped => {
            println!(
                "skipped {} ({})",
                record.project_dir,
                record.error.as_deref().unwrap_or("skipped")
            );
        }
        ProjectStatus::QcFailed => {
            eprintln!(
                "error: {}: quality check failed: {}",
                record.project_dir,
                record.error.as_deref().unwrap_or("qc failed")
            );
            println!("qc-failed {}", record.project_dir);
        }
    }
}

fn summarize(
    request: &BatchRequest<'_>,
    started_at: String,
    projects: Vec<ProjectRecord>,
) -> BatchReport {
    let mut successful = Vec::new();
    let mut failed = Vec::new();
    let mut invalid = Vec::new();
    let mut skipped = Vec::new();
    let mut qc_failures = Vec::new();
    for project in &projects {
        match project.status {
            ProjectStatus::Success => successful.push(project.project_dir.clone()),
            ProjectStatus::Failed => failed.push(project.project_dir.clone()),
            ProjectStatus::Invalid => invalid.push(project.project_dir.clone()),
            ProjectStatus::Skipped => skipped.push(project.project_dir.clone()),
            ProjectStatus::QcFailed => qc_failures.push(project.project_dir.clone()),
        }
    }
    BatchReport {
        batch_id: batch_id(),
        started_at,
        finished_at: String::new(),
        profile: request.profile.as_str().to_string(),
        jobs: request.jobs,
        retries: request.retries,
        discovered: projects.len(),
        successful,
        failed,
        invalid,
        skipped,
        qc_failures,
        interrupted: false,
        projects,
        report_path: PathBuf::new(),
    }
}

fn report_path(content_dir: &Path, batch_id: &str) -> PathBuf {
    content_dir
        .join("output")
        .join(format!("batch-report-{batch_id}.json"))
}

fn write_report(path: &Path, report: &BatchReport) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let json = serde_json::to_vec_pretty(report).context("failed to encode the batch report")?;
    let temporary = path.with_extension("json.partial");
    fs::write(&temporary, &json)
        .with_context(|| format!("failed to write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| {
        let _ = fs::remove_file(&temporary);
        format!("failed to publish {}", path.display())
    })?;
    Ok(())
}

fn batch_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let stamp = format_timestamp(SystemTime::now()).replace(['-', ':', '.'], "");
    format!("batch-{stamp}-{}-{n}", std::process::id())
}

fn relative_display(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use std::time::UNIX_EPOCH;

    use super::*;

    fn scratch(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "shorts-engine-batch-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_project(dir: &Path, name: &str, scene: &str) {
        fs::create_dir_all(dir.join("scenes")).unwrap();
        fs::write(dir.join("scenes").join(scene), b"placeholder").unwrap();
        fs::write(
            dir.join("project.json"),
            format!(r#"{{"name":"{name}","scenes":[{{"file":"scenes/{scene}"}}]}}"#),
        )
        .unwrap();
    }

    fn batch(dir: &Path, retries: u32) -> BatchReport {
        let cancel = AtomicBool::new(false);
        run_batch(&BatchRequest {
            content_dir: dir,
            profile: Profile::Preview,
            jobs: 1,
            retries,
            cancel: &cancel,
        })
        .unwrap()
    }

    #[test]
    fn formats_the_unix_epoch_and_a_known_instant() {
        assert_eq!(format_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let known = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(format_timestamp(known), "2023-11-14T22:13:20.000Z");
    }

    #[test]
    fn classifies_transient_and_permanent_errors() {
        assert!(is_transient_render_error(
            "failed to normalize scene 1: ffmpeg failed with status exit status: 1: transient"
        ));
        assert!(!is_transient_render_error(
            "project validation failed:\n- scene 1 file not found"
        ));
        assert!(!is_transient_render_error("output already exists: out.mp4"));
        assert!(!is_transient_render_error(
            "ffmpeg failed: Invalid data found when processing input"
        ));
        assert!(!is_transient_render_error("ffprobe was not found on PATH"));
    }

    #[test]
    fn discovers_nested_projects_in_sorted_order_and_ignores_the_rest() {
        let root = scratch("discover");
        write_project(&root.join("funny/funny_001"), "funny", "a.mp4");
        write_project(&root.join("horror/horror_002"), "h2", "a.mp4");
        write_project(&root.join("horror/horror_001"), "h1", "a.mp4");
        fs::create_dir_all(root.join("notes")).unwrap();
        fs::write(root.join("notes/readme.txt"), b"ignore").unwrap();
        fs::create_dir_all(root.join("survival")).unwrap();

        let found = discover_projects(&root).unwrap();
        let labels: Vec<_> = found
            .iter()
            .map(|path| relative_display(&root, path))
            .collect();
        assert_eq!(
            labels,
            vec!["funny/funny_001", "horror/horror_001", "horror/horror_002",]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn empty_content_directory_writes_a_report() {
        let root = scratch("empty");
        let report = batch(&root, 0);
        assert_eq!(report.discovered, 0);
        assert!(report.successful.is_empty());
        assert!(report.report_path.is_file());
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.report_path).unwrap()).unwrap();
        assert_eq!(saved["discovered"], 0);
        assert_eq!(saved["profile"], "preview");
        assert_eq!(saved["jobs"], 1);
        assert_eq!(saved["retries"], 0);
        assert!(saved["batch_id"].as_str().unwrap().starts_with("batch-"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_projects_and_missing_assets_are_not_retried() {
        let root = scratch("invalid");
        fs::create_dir_all(root.join("bad")).unwrap();
        fs::write(root.join("bad/project.json"), r#"{"name":" ","scenes":[]}"#).unwrap();
        fs::create_dir_all(root.join("missing")).unwrap();
        fs::write(
            root.join("missing/project.json"),
            r#"{"name":"missing","scenes":[{"file":"scenes/nope.mp4"}]}"#,
        )
        .unwrap();

        let report = batch(&root, 3);
        assert_eq!(report.invalid.len(), 2);
        assert!(report.failed.is_empty());
        assert!(report.projects.iter().all(|project| project.attempts == 1));
        assert!(
            report
                .projects
                .iter()
                .all(|project| project.retry_attempts == 0)
        );
        let messages = report
            .projects
            .iter()
            .map(|project| project.error.clone().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(messages.contains("name must not be empty"), "{messages}");
        assert!(messages.contains("not found"), "{messages}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn existing_output_is_skipped_and_left_unchanged() {
        let root = scratch("skip");
        let project = root.join("keep");
        write_project(&project, "keep", "a.mp4");
        let destination = project.join("output/keep-preview.mp4");
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, b"keep-me").unwrap();

        let report = batch(&root, 2);
        assert_eq!(report.skipped, vec!["keep".to_string()]);
        assert!(report.failed.is_empty());
        assert_eq!(report.projects[0].attempts, 1);
        assert_eq!(report.projects[0].retry_attempts, 0);
        assert_eq!(fs::read(&destination).unwrap(), b"keep-me");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_zero_jobs() {
        let root = scratch("jobs");
        let cancel = AtomicBool::new(false);
        let err = run_batch(&BatchRequest {
            content_dir: &root,
            profile: Profile::Preview,
            jobs: 0,
            retries: 0,
            cancel: &cancel,
        })
        .unwrap_err();
        assert!(err.to_string().contains("jobs"), "{err}");
        let _ = fs::remove_dir_all(root);
    }
}
