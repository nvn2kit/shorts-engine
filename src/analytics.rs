//! Manually recorded YouTube Studio metrics and local reports.
//!
//! Snapshots are appended. A missing number stays missing. This module does
//! not call YouTube, estimate revenue, or decide that a difference is
//! statistically significant.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::batch::discover_projects;
use crate::config::load_project_file;
use crate::publish::{publishing_dir, write_atomic};
use crate::time::{format_timestamp, is_calendar_date};

const NOTE: &str = "Missing metrics are null. They were not filled with zero. This report does not estimate revenue and does not claim statistical significance.";

/// One measurement typed in from YouTube Studio. Absent fields were not supplied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalyticsSnapshot {
    pub date: String,
    pub recorded_at: String,
    #[serde(default)]
    pub views: Option<u64>,
    #[serde(default)]
    pub engaged_views: Option<u64>,
    #[serde(default)]
    pub average_view_duration_seconds: Option<f64>,
    #[serde(default)]
    pub average_percentage_viewed: Option<f64>,
    #[serde(default)]
    pub viewed_percentage: Option<f64>,
    #[serde(default)]
    pub swiped_away_percentage: Option<f64>,
    #[serde(default)]
    pub subscribers_gained: Option<i64>,
    #[serde(default)]
    pub likes: Option<u64>,
    #[serde(default)]
    pub comments: Option<u64>,
    #[serde(default)]
    pub shares: Option<u64>,
}

/// Numbers supplied for one reporting date. Unset fields are stored as null.
pub struct RecordRequest<'a> {
    pub project_dir: &'a Path,
    pub date: &'a str,
    pub views: Option<u64>,
    pub engaged_views: Option<u64>,
    pub average_view_duration_seconds: Option<f64>,
    pub average_percentage_viewed: Option<f64>,
    pub viewed_percentage: Option<f64>,
    pub swiped_away_percentage: Option<f64>,
    pub subscribers_gained: Option<i64>,
    pub likes: Option<u64>,
    pub comments: Option<u64>,
    pub shares: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MetricChange {
    pub from_date: String,
    pub to_date: String,
    pub views: Option<i64>,
    pub engaged_views: Option<i64>,
    pub average_view_duration_seconds: Option<f64>,
    pub average_percentage_viewed: Option<f64>,
    pub viewed_percentage: Option<f64>,
    pub swiped_away_percentage: Option<f64>,
    pub subscribers_gained: Option<i64>,
    pub likes: Option<i64>,
    pub comments: Option<i64>,
    pub shares: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectAnalytics {
    pub project_dir: String,
    pub project_name: Option<String>,
    pub category: Option<String>,
    pub snapshots: Vec<AnalyticsSnapshot>,
    pub latest: Option<AnalyticsSnapshot>,
    pub changes: Vec<MetricChange>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CategorySummary {
    pub category: Option<String>,
    pub videos: usize,
    pub videos_with_views: usize,
    pub views: Option<u64>,
    pub videos_with_retention: usize,
    pub average_percentage_viewed: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RankedVideo {
    pub project_dir: String,
    pub project_name: Option<String>,
    pub category: Option<String>,
    pub views: Option<u64>,
    pub average_percentage_viewed: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalyticsReport {
    pub generated_at: String,
    pub note: String,
    pub projects: Vec<ProjectAnalytics>,
    pub by_category: Vec<CategorySummary>,
    pub top_by_views: Vec<RankedVideo>,
    pub top_by_retention: Vec<RankedVideo>,
    #[serde(skip)]
    pub json_path: PathBuf,
    #[serde(skip)]
    pub csv_path: PathBuf,
}

#[derive(Deserialize)]
struct CategoryFile {
    #[serde(default)]
    category: Option<String>,
}

pub fn analytics_dir(project_dir: &Path) -> PathBuf {
    publishing_dir(project_dir).join("analytics")
}

/// Append one snapshot. An existing snapshot for the same date is left as it was.
pub fn record_analytics(request: &RecordRequest<'_>) -> Result<(PathBuf, AnalyticsSnapshot)> {
    if !request.project_dir.join("project.json").is_file() {
        bail!(
            "project.json not found in {}",
            request.project_dir.display()
        );
    }
    if !is_calendar_date(request.date) {
        bail!("date must be YYYY-MM-DD");
    }
    validate_metrics(request)?;
    let snapshot = AnalyticsSnapshot {
        date: request.date.to_string(),
        recorded_at: format_timestamp(SystemTime::now()),
        views: request.views,
        engaged_views: request.engaged_views,
        average_view_duration_seconds: request.average_view_duration_seconds,
        average_percentage_viewed: request.average_percentage_viewed,
        viewed_percentage: request.viewed_percentage,
        swiped_away_percentage: request.swiped_away_percentage,
        subscribers_gained: request.subscribers_gained,
        likes: request.likes,
        comments: request.comments,
        shares: request.shares,
    };
    let directory = analytics_dir(request.project_dir);
    fs::create_dir_all(&directory)
        .with_context(|| format!("failed to create {}", directory.display()))?;
    let path = write_new_snapshot(&directory, &snapshot)?;
    Ok((path, snapshot))
}

pub fn format_record(path: &Path, snapshot: &AnalyticsSnapshot) -> String {
    format!("recorded {} at {}\n", snapshot.date, path.display())
}

/// Aggregate every nested project. Missing metrics are left null.
pub fn report_analytics(content_dir: &Path) -> Result<AnalyticsReport> {
    let projects = discover_projects(content_dir)?;
    let mut rows = Vec::new();
    for project_dir in projects {
        rows.push(load_project(content_dir, &project_dir));
    }
    let by_category = summarize_categories(&rows);
    let top_by_views = rank_views(&rows);
    let top_by_retention = rank_retention(&rows);
    let report = AnalyticsReport {
        generated_at: format_timestamp(SystemTime::now()),
        note: NOTE.to_string(),
        projects: rows,
        by_category,
        top_by_views,
        top_by_retention,
        json_path: PathBuf::new(),
        csv_path: PathBuf::new(),
    };
    let output = content_dir.join("output");
    fs::create_dir_all(&output)
        .with_context(|| format!("failed to create {}", output.display()))?;
    let stem = unique_stem(&output, &report_stem())?;
    let json_path = output.join(format!("{stem}.json"));
    let csv_path = output.join(format!("{stem}.csv"));
    let mut bytes =
        serde_json::to_vec_pretty(&report).context("failed to encode the analytics report")?;
    bytes.push(b'\n');
    write_atomic(&json_path, &bytes)?;
    write_atomic(&csv_path, csv_text(&report).as_bytes())?;
    Ok(AnalyticsReport {
        json_path,
        csv_path,
        ..report
    })
}

pub fn format_report(report: &AnalyticsReport) -> String {
    let mut text = String::new();
    text.push_str(&format!("projects: {}\n", report.projects.len()));
    text.push_str(&format!("json: {}\n", report.json_path.display()));
    text.push_str(&format!("csv: {}\n", report.csv_path.display()));
    text.push_str("top by views:\n");
    if report.top_by_views.is_empty() {
        text.push_str("  (none)\n");
    }
    for item in &report.top_by_views {
        if let Some(views) = item.views {
            text.push_str(&format!("  {} {views} views\n", item.project_dir));
        }
    }
    text.push_str("top by retention:\n");
    if report.top_by_retention.is_empty() {
        text.push_str("  (none)\n");
    }
    for item in &report.top_by_retention {
        if let Some(retention) = item.average_percentage_viewed {
            text.push_str(&format!(
                "  {} {retention} percent average viewed\n",
                item.project_dir
            ));
        }
    }
    text.push_str("by category:\n");
    for category in &report.by_category {
        let name = category.category.as_deref().unwrap_or("(no category)");
        let views = match category.views {
            Some(views) => format!(
                "{views} views from {} {}",
                category.videos_with_views,
                if category.videos_with_views == 1 {
                    "video"
                } else {
                    "videos"
                }
            ),
            None => "no view counts were recorded".to_string(),
        };
        text.push_str(&format!(
            "  {name}: {} {}, {views}\n",
            category.videos,
            if category.videos == 1 {
                "video"
            } else {
                "videos"
            }
        ));
    }
    text.push_str(report.note.as_str());
    text.push('\n');
    text
}

fn validate_metrics(request: &RecordRequest<'_>) -> Result<()> {
    let supplied = request.views.is_some()
        || request.engaged_views.is_some()
        || request.average_view_duration_seconds.is_some()
        || request.average_percentage_viewed.is_some()
        || request.viewed_percentage.is_some()
        || request.swiped_away_percentage.is_some()
        || request.subscribers_gained.is_some()
        || request.likes.is_some()
        || request.comments.is_some()
        || request.shares.is_some();
    if !supplied {
        bail!("at least one metric is required");
    }
    check_percent(
        "average percentage viewed",
        request.average_percentage_viewed,
    )?;
    check_percent("viewed percentage", request.viewed_percentage)?;
    check_percent("swiped away percentage", request.swiped_away_percentage)?;
    if let Some(duration) = request.average_view_duration_seconds
        && (!duration.is_finite() || duration < 0.0)
    {
        bail!("average view duration must be a non-negative number of seconds");
    }
    if let (Some(viewed), Some(swiped)) =
        (request.viewed_percentage, request.swiped_away_percentage)
        && (viewed + swiped - 100.0).abs() > 1.0
    {
        bail!("viewed and swiped-away percentages must add up to 100");
    }
    if let (Some(views), Some(engaged)) = (request.views, request.engaged_views)
        && engaged > views
    {
        bail!("engaged views cannot be greater than views");
    }
    Ok(())
}

fn check_percent(label: &str, value: Option<f64>) -> Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    if !value.is_finite() || !(0.0..=100.0).contains(&value) {
        bail!("{label} must be a percentage from 0 to 100");
    }
    Ok(())
}

fn write_new_snapshot(directory: &Path, snapshot: &AnalyticsSnapshot) -> Result<PathBuf> {
    let compact: String = snapshot
        .recorded_at
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    let base = format!("{}-{compact}", snapshot.date);
    for suffix in 0..1000 {
        let name = if suffix == 0 {
            format!("{base}.json")
        } else {
            format!("{base}-{suffix}.json")
        };
        let path = directory.join(name);
        if path.exists() {
            continue;
        }
        let mut bytes =
            serde_json::to_vec_pretty(snapshot).context("failed to encode analytics snapshot")?;
        bytes.push(b'\n');
        match create_new(&path, &bytes) {
            Ok(()) => return Ok(path),
            Err(_) if path.exists() => continue,
            Err(err) => return Err(err),
        }
    }
    bail!("could not choose a new analytics snapshot file name")
}

fn create_new(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("failed to create {}", path.display()))?;
    file.write_all(bytes)
        .with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

fn load_project(content_dir: &Path, project_dir: &Path) -> ProjectAnalytics {
    let mut errors = Vec::new();
    let project_name = match load_project_file(&project_dir.join("project.json")) {
        Ok(config) => Some(config.name),
        Err(err) => {
            errors.push(format!("{err:#}"));
            None
        }
    };
    let category = match read_category(project_dir) {
        Ok(category) => category,
        Err(err) => {
            errors.push(format!("{err:#}"));
            None
        }
    };
    let (mut snapshots, snapshot_errors) = read_snapshots(project_dir);
    errors.extend(snapshot_errors);
    snapshots.sort_by(|left, right| {
        left.date
            .cmp(&right.date)
            .then_with(|| left.recorded_at.cmp(&right.recorded_at))
    });
    let changes = changes_between(&snapshots);
    let latest = snapshots.last().cloned();
    ProjectAnalytics {
        project_dir: display_relative(content_dir, project_dir),
        project_name,
        category,
        snapshots,
        latest,
        changes,
        errors,
    }
}

fn read_category(project_dir: &Path) -> Result<Option<String>> {
    let path = publishing_dir(project_dir).join("metadata.json");
    if !path.is_file() {
        return Ok(None);
    }
    let text =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let file: CategoryFile = serde_json::from_str(&text)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(file.category.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }))
}

fn read_snapshots(project_dir: &Path) -> (Vec<AnalyticsSnapshot>, Vec<String>) {
    let directory = analytics_dir(project_dir);
    if !directory.is_dir() {
        return (Vec::new(), Vec::new());
    }
    let mut entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(err) => {
            return (
                Vec::new(),
                vec![format!("failed to read {}: {err}", directory.display())],
            );
        }
    }
    .filter_map(|entry| entry.ok())
    .map(|entry| entry.path())
    .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
    .collect::<Vec<_>>();
    entries.sort();
    let mut snapshots = Vec::new();
    let mut errors = Vec::new();
    for path in entries {
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<AnalyticsSnapshot>(&text) {
                Ok(snapshot) => snapshots.push(snapshot),
                Err(err) => errors.push(format!("failed to parse {}: {err}", path.display())),
            },
            Err(err) => errors.push(format!("failed to read {}: {err}", path.display())),
        }
    }
    (snapshots, errors)
}

fn changes_between(snapshots: &[AnalyticsSnapshot]) -> Vec<MetricChange> {
    snapshots
        .windows(2)
        .map(|pair| MetricChange {
            from_date: pair[0].date.clone(),
            to_date: pair[1].date.clone(),
            views: delta_u64(pair[0].views, pair[1].views),
            engaged_views: delta_u64(pair[0].engaged_views, pair[1].engaged_views),
            average_view_duration_seconds: delta_f64(
                pair[0].average_view_duration_seconds,
                pair[1].average_view_duration_seconds,
            ),
            average_percentage_viewed: delta_f64(
                pair[0].average_percentage_viewed,
                pair[1].average_percentage_viewed,
            ),
            viewed_percentage: delta_f64(pair[0].viewed_percentage, pair[1].viewed_percentage),
            swiped_away_percentage: delta_f64(
                pair[0].swiped_away_percentage,
                pair[1].swiped_away_percentage,
            ),
            subscribers_gained: delta_i64(pair[0].subscribers_gained, pair[1].subscribers_gained),
            likes: delta_u64(pair[0].likes, pair[1].likes),
            comments: delta_u64(pair[0].comments, pair[1].comments),
            shares: delta_u64(pair[0].shares, pair[1].shares),
        })
        .collect()
}

fn delta_u64(before: Option<u64>, after: Option<u64>) -> Option<i64> {
    let before = i64::try_from(before?).ok()?;
    let after = i64::try_from(after?).ok()?;
    after.checked_sub(before)
}

fn delta_i64(before: Option<i64>, after: Option<i64>) -> Option<i64> {
    after?.checked_sub(before?)
}

fn delta_f64(before: Option<f64>, after: Option<f64>) -> Option<f64> {
    let delta = after? - before?;
    if delta.is_finite() { Some(delta) } else { None }
}

fn summarize_categories(projects: &[ProjectAnalytics]) -> Vec<CategorySummary> {
    let mut groups: Vec<CategorySummary> = Vec::new();
    for project in projects {
        let latest = project.latest.as_ref();
        let summary = groups
            .iter_mut()
            .find(|summary| summary.category == project.category);
        let summary = if let Some(summary) = summary {
            summary
        } else {
            groups.push(CategorySummary {
                category: project.category.clone(),
                videos: 0,
                videos_with_views: 0,
                views: None,
                videos_with_retention: 0,
                average_percentage_viewed: None,
            });
            groups.last_mut().expect("category group was just inserted")
        };
        summary.videos += 1;
        if let Some(views) = latest.and_then(|snapshot| snapshot.views) {
            summary.videos_with_views += 1;
            summary.views = Some(summary.views.unwrap_or(0) + views);
        }
        if let Some(retention) = latest.and_then(|snapshot| snapshot.average_percentage_viewed) {
            let count = summary.videos_with_retention;
            let previous = summary.average_percentage_viewed.unwrap_or(0.0) * count as f64;
            summary.videos_with_retention = count + 1;
            summary.average_percentage_viewed =
                Some((previous + retention) / summary.videos_with_retention as f64);
        }
    }
    groups.sort_by(|left, right| match (&left.category, &right.category) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(left), Some(right)) => left.cmp(right),
    });
    groups
}

fn rank_views(projects: &[ProjectAnalytics]) -> Vec<RankedVideo> {
    let mut ranked = projects
        .iter()
        .filter_map(|project| {
            let views = project.latest.as_ref()?.views?;
            Some(ranked_video(project, Some(views)))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| {
        right
            .views
            .cmp(&left.views)
            .then_with(|| left.project_dir.cmp(&right.project_dir))
    });
    ranked
}

fn rank_retention(projects: &[ProjectAnalytics]) -> Vec<RankedVideo> {
    let mut ranked = projects
        .iter()
        .filter_map(|project| {
            let retention = project.latest.as_ref()?.average_percentage_viewed?;
            Some(RankedVideo {
                views: project.latest.as_ref().and_then(|snapshot| snapshot.views),
                average_percentage_viewed: Some(retention),
                ..ranked_video(project, None)
            })
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| {
        right
            .average_percentage_viewed
            .partial_cmp(&left.average_percentage_viewed)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.project_dir.cmp(&right.project_dir))
    });
    ranked
}

fn ranked_video(project: &ProjectAnalytics, views: Option<u64>) -> RankedVideo {
    RankedVideo {
        project_dir: project.project_dir.clone(),
        project_name: project.project_name.clone(),
        category: project.category.clone(),
        views,
        average_percentage_viewed: project
            .latest
            .as_ref()
            .and_then(|snapshot| snapshot.average_percentage_viewed),
    }
}

fn csv_text(report: &AnalyticsReport) -> String {
    let mut text = String::from(
        "record,project_dir,project_name,category,date,recorded_at,views,engaged_views,average_view_duration_seconds,average_percentage_viewed,viewed_percentage,swiped_away_percentage,subscribers_gained,likes,comments,shares,view_change,videos,videos_with_views,videos_with_retention\n",
    );
    for project in &report.projects {
        if project.snapshots.is_empty() {
            text.push_str(&csv_row(&[
                "project",
                &project.project_dir,
                project.project_name.as_deref().unwrap_or(""),
                project.category.as_deref().unwrap_or(""),
            ]));
            continue;
        }
        for (index, snapshot) in project.snapshots.iter().enumerate() {
            let view_change = if index == 0 {
                None
            } else {
                delta_u64(project.snapshots[index - 1].views, snapshot.views)
            };
            text.push_str(&csv_row(&[
                "snapshot",
                &project.project_dir,
                project.project_name.as_deref().unwrap_or(""),
                project.category.as_deref().unwrap_or(""),
                &snapshot.date,
                &snapshot.recorded_at,
                &opt_u64(snapshot.views),
                &opt_u64(snapshot.engaged_views),
                &opt_f64(snapshot.average_view_duration_seconds),
                &opt_f64(snapshot.average_percentage_viewed),
                &opt_f64(snapshot.viewed_percentage),
                &opt_f64(snapshot.swiped_away_percentage),
                &opt_i64(snapshot.subscribers_gained),
                &opt_u64(snapshot.likes),
                &opt_u64(snapshot.comments),
                &opt_u64(snapshot.shares),
                &opt_i64(view_change),
                "",
                "",
                "",
            ]));
        }
    }
    for category in &report.by_category {
        text.push_str(&csv_row(&[
            "category",
            "",
            "",
            category.category.as_deref().unwrap_or(""),
            "",
            "",
            &opt_u64(category.views),
            "",
            "",
            &opt_f64(category.average_percentage_viewed),
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            &category.videos.to_string(),
            &category.videos_with_views.to_string(),
            &category.videos_with_retention.to_string(),
        ]));
    }
    for item in &report.top_by_views {
        text.push_str(&csv_row(&[
            "top_views",
            &item.project_dir,
            item.project_name.as_deref().unwrap_or(""),
            item.category.as_deref().unwrap_or(""),
            "",
            "",
            &opt_u64(item.views),
            "",
            "",
            &opt_f64(item.average_percentage_viewed),
        ]));
    }
    for item in &report.top_by_retention {
        text.push_str(&csv_row(&[
            "top_retention",
            &item.project_dir,
            item.project_name.as_deref().unwrap_or(""),
            item.category.as_deref().unwrap_or(""),
            "",
            "",
            &opt_u64(item.views),
            "",
            "",
            &opt_f64(item.average_percentage_viewed),
        ]));
    }
    text
}

fn csv_row(cells: &[&str]) -> String {
    let mut padded = cells.to_vec();
    padded.resize(20, "");
    let mut line = padded
        .into_iter()
        .map(csv_cell)
        .collect::<Vec<_>>()
        .join(",");
    line.push('\n');
    line
}

fn csv_cell(value: &str) -> String {
    if value.contains(['"', ',', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn opt_u64(value: Option<u64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn opt_i64(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn opt_f64(value: Option<f64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn display_relative(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    if relative.as_os_str().is_empty() {
        return ".".to_string();
    }
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn report_stem() -> String {
    let stamp: String = format_timestamp(SystemTime::now())
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    format!("analytics-report-{stamp}-{}", std::process::id())
}

fn unique_stem(directory: &Path, stem: &str) -> Result<String> {
    for suffix in 0..1000 {
        let candidate = if suffix == 0 {
            stem.to_string()
        } else {
            format!("{stem}-{suffix}")
        };
        if !directory.join(format!("{candidate}.json")).exists()
            && !directory.join(format!("{candidate}.csv")).exists()
        {
            return Ok(candidate);
        }
    }
    bail!("could not choose an analytics report file name")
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
                "shorts-engine-analytics-{label}-{}-{}",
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

    fn assert_no_invented_fields(value: &serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                assert!(!map.contains_key("revenue"));
                assert!(!map.contains_key("significance"));
                for child in map.values() {
                    assert_no_invented_fields(child);
                }
            }
            serde_json::Value::Array(items) => {
                for child in items {
                    assert_no_invented_fields(child);
                }
            }
            _ => {}
        }
    }

    fn record(dir: &Path, date: &str, views: Option<u64>, likes: Option<u64>) -> Result<PathBuf> {
        record_analytics(&RecordRequest {
            project_dir: dir,
            date,
            views,
            engaged_views: None,
            average_view_duration_seconds: None,
            average_percentage_viewed: None,
            viewed_percentage: None,
            swiped_away_percentage: None,
            subscribers_gained: None,
            likes,
            comments: None,
            shares: None,
        })
        .map(|(path, _)| path)
    }

    #[test]
    fn rejects_invalid_percentages_without_writing_a_snapshot() {
        let temp = TempDir::new("percent");
        write_project(&temp.0, "percent");
        let err = record_analytics(&RecordRequest {
            project_dir: &temp.0,
            date: "2026-12-03",
            views: Some(10),
            engaged_views: None,
            average_view_duration_seconds: None,
            average_percentage_viewed: Some(140.0),
            viewed_percentage: None,
            swiped_away_percentage: None,
            subscribers_gained: None,
            likes: None,
            comments: None,
            shares: None,
        });
        assert!(err.is_err());
        assert!(!analytics_dir(&temp.0).exists());
        let err = record_analytics(&RecordRequest {
            project_dir: &temp.0,
            date: "2026-12-04",
            views: Some(1),
            engaged_views: None,
            average_view_duration_seconds: None,
            average_percentage_viewed: None,
            viewed_percentage: Some(60.0),
            swiped_away_percentage: Some(30.0),
            subscribers_gained: None,
            likes: None,
            comments: None,
            shares: None,
        });
        assert!(err.is_err());
        assert!(record(&temp.0, "2026-02-29", Some(1), None).is_err());
        assert!(!analytics_dir(&temp.0).exists());
    }

    #[test]
    fn keeps_historical_snapshots_and_leaves_missing_fields_null() {
        let temp = TempDir::new("history");
        write_project(&temp.0, "history");
        let first = record(&temp.0, "2026-12-01", Some(10), None).unwrap();
        let first_bytes = fs::read(&first).unwrap();
        let second = record(&temp.0, "2026-12-03", Some(25), Some(4)).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), first_bytes);
        let parsed: AnalyticsSnapshot =
            serde_json::from_str(&fs::read_to_string(&first).unwrap()).unwrap();
        assert_eq!(parsed.views, Some(10));
        assert!(parsed.likes.is_none());
        assert!(parsed.engaged_views.is_none());
        let same_day = record(&temp.0, "2026-12-03", Some(30), None).unwrap();
        assert_ne!(same_day, second);
        assert_eq!(fs::read_dir(analytics_dir(&temp.0)).unwrap().count(), 3);
        assert!(!temp.0.join("manifest.json").exists());
    }

    #[test]
    fn aggregates_without_inventing_zero_or_revenue() {
        let temp = TempDir::new("report");
        let horror = temp.0.join("horror").join("one");
        let funny = temp.0.join("funny").join("two");
        write_project(&horror, "one");
        write_project(&funny, "two");
        fs::create_dir_all(publishing_dir(&horror)).unwrap();
        fs::write(
            publishing_dir(&horror).join("metadata.json"),
            "{\n  \"category\": \"horror\"\n}\n",
        )
        .unwrap();
        record(&horror, "2026-12-01", Some(10), None).unwrap();
        record_analytics(&RecordRequest {
            project_dir: &horror,
            date: "2026-12-03",
            views: Some(25),
            engaged_views: None,
            average_view_duration_seconds: Some(8.5),
            average_percentage_viewed: Some(40.0),
            viewed_percentage: Some(70.0),
            swiped_away_percentage: Some(30.0),
            subscribers_gained: Some(2),
            likes: None,
            comments: Some(1),
            shares: None,
        })
        .unwrap();
        record_analytics(&RecordRequest {
            project_dir: &funny,
            date: "2026-12-03",
            views: None,
            engaged_views: None,
            average_view_duration_seconds: None,
            average_percentage_viewed: Some(80.0),
            viewed_percentage: None,
            swiped_away_percentage: None,
            subscribers_gained: None,
            likes: Some(3),
            comments: None,
            shares: None,
        })
        .unwrap();
        let report = report_analytics(&temp.0).unwrap();
        let json = fs::read_to_string(&report.json_path).unwrap();
        let csv = fs::read_to_string(&report.csv_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_no_invented_fields(&parsed);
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
        assert_eq!(horror_row["changes"][0]["views"], 15);
        assert!(horror_row["changes"][0]["likes"].is_null());
        let horror_category = parsed["by_category"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["category"] == "horror")
            .unwrap();
        assert_eq!(horror_category["videos"], 1);
        assert_eq!(horror_category["views"], 25);
        let uncategorized = parsed["by_category"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["category"].is_null())
            .unwrap();
        assert!(uncategorized["views"].is_null());
        assert_eq!(uncategorized["videos"], 1);
        assert_eq!(parsed["top_by_views"][0]["project_dir"], "horror/one");
        assert_eq!(parsed["top_by_views"][0]["views"], 25);
        assert_eq!(parsed["top_by_views"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["top_by_retention"][0]["project_dir"], "funny/two");
        assert!(csv.contains("horror/one"));
        assert!(csv.contains("25"));
        assert!(csv.contains("snapshot,horror/one,one,horror,2026-12-01"));
        assert!(
            csv.contains("snapshot,horror/one,one,horror,2026-12-01,")
                && csv
                    .lines()
                    .any(|line| line.starts_with("snapshot,horror/one")
                        && line.split(',').nth(13) == Some(""))
        );
    }
}
