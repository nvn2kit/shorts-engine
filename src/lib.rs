//! Library behind the `shorts-engine` binary.
//!
//! `config` loads `project.json`. `validator` checks that the project is
//! usable. `ffmpeg` builds and runs FFmpeg and FFprobe commands. `subtitles`
//! reads SRT cues and draws them. `inspect` and `renderer` decide what a
//! single project should do. `batch` schedules many projects, and `qc`
//! checks a finished file. `scaffold` creates a project directory.
//! `manifest` and `assets` track files the user imported by hand. `publish`
//! writes a local YouTube package and records a status the user sets.
//! `analytics` stores metrics the user copied from YouTube Studio. The binary
//! parses arguments and prints results.

mod analytics;
mod assets;
mod batch;
mod config;
mod ffmpeg;
mod imageinfo;
mod inspect;
mod manifest;
mod publish;
mod qc;
mod renderer;
mod scaffold;
mod sha256;
mod subtitles;
mod time;
mod validator;

pub use analytics::{
    AnalyticsReport, AnalyticsSnapshot, CategorySummary, MetricChange, ProjectAnalytics,
    RankedVideo, RecordRequest, format_record, format_report, record_analytics, report_analytics,
};
pub use assets::{
    AssetInspection, AssetList, CharacterRequest, ImportRequest, ImportedAsset,
    RegisteredCharacter, SceneMap, VerifyReport, format_asset_inspection, format_asset_list,
    format_character, format_import, format_scene_map, format_verify, import_asset, inspect_assets,
    list_assets, map_scenes, register_character, verify_assets,
};
pub use batch::{
    BatchReport, BatchRequest, ProjectRecord, discover_projects, format_summary, run_batch,
};
pub use ffmpeg::{FrameRate, MediaInfo};
pub use inspect::{SceneInspection, format_inspection, inspect_project};
pub use manifest::{AssetManifest, AssetRecord, AssetType, CharacterRecord, parse_manifest};
pub use publish::{
    PrepareReport, PrepareRequest, PublishState, PublishStatusRecord, PublishingMetadata,
    StatusRequest, format_prepare, format_status, prepare_publishing, publishing_dir,
    publishing_status,
};
pub use qc::{QcOptions, QcStatus, QualityReport, check_video, format_qc};
pub use renderer::{Profile, render_project};
pub use scaffold::{InitReport, InitRequest, Template, format_init, init_project};
pub use validator::validate_project;
