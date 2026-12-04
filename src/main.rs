//! Command-line entry point for the shorts engine.
//!
//! `main` parses arguments and prints results. Loading, validation, probing,
//! and rendering live in the `shorts_engine` library.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use shorts_engine::{
    AssetType, BatchRequest, CharacterRequest, ImportRequest, InitRequest, PrepareRequest, Profile,
    PublishState, QcOptions, RecordRequest, StatusRequest, Template, check_video,
    format_asset_inspection, format_asset_list, format_character, format_import, format_init,
    format_inspection, format_prepare, format_qc, format_record, format_report, format_scene_map,
    format_status, format_summary, format_verify, import_asset, init_project, inspect_assets,
    inspect_project, list_assets, map_scenes, prepare_publishing, publishing_status,
    record_analytics, register_character, render_project, report_analytics, run_batch,
    validate_project, verify_assets,
};

/// Post-production engine for vertical YouTube Shorts.
#[derive(Parser)]
#[command(
    name = "shorts-engine",
    version,
    about = "Post-production engine for vertical YouTube Shorts",
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Print the shorts-engine version.
    Version,
    /// Check project.json and the scene and audio files it references.
    Validate {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
    },
    /// Probe each scene and print resolution, duration, frame rate, and codec.
    Inspect {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
    },
    /// Normalize scenes to 1080x1920 and concatenate them into one MP4.
    Render {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
        /// preview is a fast encode. production uses a higher bitrate.
        #[arg(long, value_enum)]
        profile: ProfileArg,
    },
    /// Render every nested project under a content directory.
    Batch {
        /// Directory whose nested folders contain project.json files.
        #[arg(value_name = "content_dir")]
        content_dir: PathBuf,
        /// preview is a fast encode. production uses a higher bitrate.
        #[arg(long, value_enum)]
        profile: ProfileArg,
        /// How many projects may render at the same time.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=64))]
        jobs: u32,
        /// Extra attempts after a transient render failure.
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=10))]
        retries: u32,
    },
    /// Check a rendered MP4 against the shorts output contract.
    Qc {
        /// MP4 file to inspect.
        #[arg(value_name = "video_file")]
        video_file: PathBuf,
        /// Expected duration in seconds. Omit to require only a positive duration.
        #[arg(long)]
        expected_duration: Option<f64>,
        /// Allowed distance from --expected-duration, in seconds.
        #[arg(long, default_value_t = 0.25)]
        tolerance: f64,
        /// Pass when the file has no audio stream.
        #[arg(long)]
        allow_missing_audio: bool,
    },
    /// Create a project directory, project.json, and an empty asset manifest.
    Init {
        /// Directory to create. An existing project.json is left untouched.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
        /// Name stored in project.json.
        #[arg(long)]
        name: String,
        /// Horror & Mystery, Funny & Troll, or Survival & Challenge.
        #[arg(long, value_enum)]
        template: Option<TemplateArg>,
    },
    /// List, inspect, check, and import manually added assets.
    Assets {
        #[command(subcommand)]
        action: AssetAction,
    },
    /// Register a character reference image.
    Characters {
        #[command(subcommand)]
        action: CharacterAction,
    },
    /// Show scenes in project.json order and the assets mapped to them.
    Scenes {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
    },
    /// Prepare files for a manual YouTube Studio upload.
    Publish {
        #[command(subcommand)]
        action: PublishAction,
    },
    /// Record and report YouTube Studio numbers supplied by hand.
    Analytics {
        #[command(subcommand)]
        action: AnalyticsAction,
    },
}

#[derive(Subcommand)]
enum AssetAction {
    /// List manifest assets and character references.
    List {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
    },
    /// Probe imported video and audio, and report unsupported files.
    Inspect {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
    },
    /// Report missing, unreferenced, duplicate, and unsupported assets.
    Verify {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
    },
    /// Copy a downloaded file into the project and record it in manifest.json.
    Import {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
        /// character_reference, scene_video, voiceover, background_music, sound_effect, subtitle, or thumbnail.
        #[arg(long = "type", value_enum)]
        kind: AssetTypeArg,
        /// File to import. A file already inside the project is registered in place.
        #[arg(long)]
        file: PathBuf,
        /// Catalog id. Defaults to a safe form of the file name.
        #[arg(long)]
        id: Option<String>,
        /// Scene id from project.json. Scene order is not changed.
        #[arg(long)]
        scene: Option<String>,
        /// Character id, if this file belongs to a registered character.
        #[arg(long)]
        character: Option<String>,
        /// Short note stored only in the manifest.
        #[arg(long)]
        description: Option<String>,
    },
}

#[derive(Subcommand)]
enum CharacterAction {
    /// Register a reference image. This does not detect faces.
    Add {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
        /// Character id used by asset records.
        #[arg(long)]
        id: String,
        /// Display name.
        #[arg(long)]
        name: String,
        /// Reference image to copy or register.
        #[arg(long)]
        image: PathBuf,
        /// Short description stored in the manifest.
        #[arg(long)]
        description: Option<String>,
        /// Optional notes. Not used by the renderer.
        #[arg(long)]
        notes: Option<String>,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum PublishAction {
    /// Write metadata, title, description, tags, and a checklist. This does not upload.
    Prepare {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
        /// JSON file with title, description, tags, and the other publishing fields.
        #[arg(long)]
        metadata: Option<PathBuf>,
        /// Video title. Omit it to leave the title empty.
        #[arg(long)]
        title: Option<String>,
        /// Video description. Omit it to leave the description empty.
        #[arg(long)]
        description: Option<String>,
        /// Tag. Repeat for more than one. Replaces tags from --metadata.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Hashtag. Repeat for more than one. Replaces hashtags from --metadata.
        #[arg(long = "hashtag")]
        hashtags: Vec<String>,
        /// Language, such as en or ja.
        #[arg(long)]
        language: Option<String>,
        /// Content category used later by analytics reports.
        #[arg(long)]
        category: Option<String>,
        /// Thumbnail asset id, or a path already inside the project.
        #[arg(long)]
        thumbnail: Option<String>,
        /// Target platform. Defaults to youtube.
        #[arg(long)]
        platform: Option<String>,
        /// Planned publishing date, YYYY-MM-DD.
        #[arg(long = "planned-date")]
        planned_date: Option<String>,
        /// Notes for the person uploading the video.
        #[arg(long)]
        notes: Option<String>,
        /// Rendered MP4 to check. Defaults to the production file, then the preview file.
        #[arg(long)]
        video: Option<PathBuf>,
        /// Replace an existing publishing package. Status and analytics are kept.
        #[arg(long)]
        force: bool,
    },
    /// Show or update the manual publishing status.
    Status {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
        /// draft, ready, uploaded, or published.
        #[arg(long = "set", value_enum)]
        set: Option<StatusArg>,
        /// https link to the video on youtube.com or youtu.be.
        #[arg(long)]
        url: Option<String>,
    },
}

#[derive(Subcommand)]
enum AnalyticsAction {
    /// Append one YouTube Studio measurement. Missing numbers are stored as null.
    Record {
        /// Directory that contains project.json.
        #[arg(value_name = "project_dir")]
        project_dir: PathBuf,
        /// Reporting date, YYYY-MM-DD.
        #[arg(long)]
        date: String,
        #[arg(long)]
        views: Option<u64>,
        #[arg(long)]
        engaged_views: Option<u64>,
        /// Average view duration in seconds.
        #[arg(long)]
        average_view_duration: Option<f64>,
        /// Average percentage viewed, from 0 to 100.
        #[arg(long)]
        average_percentage_viewed: Option<f64>,
        /// Viewed percentage from YouTube's viewed-versus-swiped figure, 0 to 100.
        #[arg(long)]
        viewed: Option<f64>,
        /// Swiped-away percentage, 0 to 100.
        #[arg(long)]
        swiped_away: Option<f64>,
        #[arg(long)]
        subscribers: Option<i64>,
        #[arg(long)]
        likes: Option<u64>,
        #[arg(long)]
        comments: Option<u64>,
        #[arg(long)]
        shares: Option<u64>,
    },
    /// Aggregate recorded metrics under a content directory and write JSON and CSV.
    Report {
        /// Directory whose nested folders contain project.json files.
        #[arg(value_name = "content_dir")]
        content_dir: PathBuf,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum StatusArg {
    Draft,
    Ready,
    Uploaded,
    Published,
}

impl From<StatusArg> for PublishState {
    fn from(value: StatusArg) -> Self {
        match value {
            StatusArg::Draft => Self::Draft,
            StatusArg::Ready => Self::Ready,
            StatusArg::Uploaded => Self::Uploaded,
            StatusArg::Published => Self::Published,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum ProfileArg {
    Preview,
    Production,
}

impl From<ProfileArg> for Profile {
    fn from(value: ProfileArg) -> Self {
        match value {
            ProfileArg::Preview => Self::Preview,
            ProfileArg::Production => Self::Production,
        }
    }
}

fn main() -> ExitCode {
    match execute(Cli::parse()) {
        Ok(code) => code,
        Err(err) => {
            // `{err:#}` prints the full anyhow chain, so the cause is visible.
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Commands::Version => {
            println!("shorts-engine {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Commands::Validate { project_dir } => {
            let config = validate_project(&project_dir)?;
            println!(
                "project '{}' is valid ({} scene{})",
                config.name,
                config.scenes.len(),
                if config.scenes.len() == 1 { "" } else { "s" }
            );
            Ok(ExitCode::SUCCESS)
        }
        Commands::Inspect { project_dir } => {
            let scenes = inspect_project(&project_dir)?;
            print!("{}", format_inspection(&scenes));
            Ok(ExitCode::SUCCESS)
        }
        Commands::Render {
            project_dir,
            profile,
        } => {
            let output = render_project(&project_dir, profile.into())?;
            println!("rendered {}", output.display());
            Ok(ExitCode::SUCCESS)
        }
        Commands::Batch {
            content_dir,
            profile,
            jobs,
            retries,
        } => run_batch_command(&content_dir, profile.into(), jobs, retries),
        Commands::Qc {
            video_file,
            expected_duration,
            tolerance,
            allow_missing_audio,
        } => {
            if let Some(duration) = expected_duration
                && (!duration.is_finite() || duration <= 0.0)
            {
                bail!("expected duration must be a positive number of seconds");
            }
            if !tolerance.is_finite() || tolerance < 0.0 {
                bail!("tolerance must be a positive number of seconds");
            }
            let report = check_video(
                &video_file,
                &QcOptions {
                    expect_audio: !allow_missing_audio,
                    expected_duration_seconds: expected_duration,
                    duration_tolerance_seconds: tolerance,
                },
            )?;
            print!("{}", format_qc(&video_file, &report));
            if report.passed() {
                Ok(ExitCode::SUCCESS)
            } else {
                eprintln!("error: quality check failed");
                Ok(ExitCode::FAILURE)
            }
        }
        Commands::Init {
            project_dir,
            name,
            template,
        } => {
            let report = init_project(&InitRequest {
                project_dir: &project_dir,
                name: &name,
                template: template.map(Template::from).unwrap_or(Template::Default),
            })?;
            print!("{}", format_init(&report));
            Ok(ExitCode::SUCCESS)
        }
        Commands::Assets { action } => run_assets(action),
        Commands::Characters { action } => run_characters(action),
        Commands::Scenes { project_dir } => {
            let map = map_scenes(&project_dir)?;
            print!("{}", format_scene_map(&map));
            if map.has_problems() {
                eprintln!("error: scene check failed");
                Ok(ExitCode::FAILURE)
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        Commands::Publish { action } => run_publish(action),
        Commands::Analytics { action } => run_analytics(action),
    }
}

fn run_assets(action: AssetAction) -> Result<ExitCode> {
    match action {
        AssetAction::List { project_dir } => {
            let list = list_assets(&project_dir)?;
            print!("{}", format_asset_list(&list));
            Ok(ExitCode::SUCCESS)
        }
        AssetAction::Inspect { project_dir } => {
            let inspection = inspect_assets(&project_dir)?;
            print!("{}", format_asset_inspection(&inspection));
            if inspection.has_problems() {
                eprintln!("error: asset inspection failed");
                Ok(ExitCode::FAILURE)
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        AssetAction::Verify { project_dir } => {
            let report = verify_assets(&project_dir)?;
            print!("{}", format_verify(&report));
            if report.has_problems() {
                eprintln!("error: asset check failed");
                Ok(ExitCode::FAILURE)
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        AssetAction::Import {
            project_dir,
            kind,
            file,
            id,
            scene,
            character,
            description,
        } => {
            let imported = import_asset(&ImportRequest {
                project_dir: &project_dir,
                kind: kind.into(),
                source: &file,
                id: id.as_deref(),
                scene_id: scene.as_deref(),
                character_id: character.as_deref(),
                description: description.as_deref(),
            })?;
            print!("{}", format_import(&imported));
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_characters(action: CharacterAction) -> Result<ExitCode> {
    match action {
        CharacterAction::Add {
            project_dir,
            id,
            name,
            image,
            description,
            notes,
        } => {
            let character = register_character(&CharacterRequest {
                project_dir: &project_dir,
                id: &id,
                name: &name,
                image: &image,
                description: description.as_deref(),
                notes: notes.as_deref(),
            })?;
            print!("{}", format_character(&character));
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "snake_case")]
enum AssetTypeArg {
    CharacterReference,
    SceneVideo,
    Voiceover,
    BackgroundMusic,
    SoundEffect,
    Subtitle,
    Thumbnail,
}

impl From<AssetTypeArg> for AssetType {
    fn from(value: AssetTypeArg) -> Self {
        match value {
            AssetTypeArg::CharacterReference => Self::CharacterReference,
            AssetTypeArg::SceneVideo => Self::SceneVideo,
            AssetTypeArg::Voiceover => Self::Voiceover,
            AssetTypeArg::BackgroundMusic => Self::BackgroundMusic,
            AssetTypeArg::SoundEffect => Self::SoundEffect,
            AssetTypeArg::Subtitle => Self::Subtitle,
            AssetTypeArg::Thumbnail => Self::Thumbnail,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum TemplateArg {
    /// Horror & Mystery.
    Horror,
    /// Funny & Troll.
    Funny,
    /// Survival & Challenge.
    Survival,
}

impl From<TemplateArg> for Template {
    fn from(value: TemplateArg) -> Self {
        match value {
            TemplateArg::Horror => Self::Horror,
            TemplateArg::Funny => Self::Funny,
            TemplateArg::Survival => Self::Survival,
        }
    }
}

fn run_batch_command(
    content_dir: &std::path::Path,
    profile: Profile,
    jobs: u32,
    retries: u32,
) -> Result<ExitCode> {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    if let Err(err) = ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::SeqCst) {
            eprintln!("interrupt: waiting for the active render to exit");
        } else {
            eprintln!("interrupt: stopping after the active render");
        }
    }) {
        eprintln!("warning: Ctrl-C handling is unavailable: {err}");
    }
    let report = run_batch(&BatchRequest {
        content_dir,
        profile,
        jobs,
        retries,
        cancel: cancel.as_ref(),
    })
    .context("batch failed before it could write a report")?;
    print!("{}", format_summary(&report));
    if report.interrupted {
        return Ok(ExitCode::from(130));
    }
    if report.has_problems() {
        eprintln!("error: batch completed with failures");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

fn run_publish(action: PublishAction) -> Result<ExitCode> {
    match action {
        PublishAction::Prepare {
            project_dir,
            metadata,
            title,
            description,
            tags,
            hashtags,
            language,
            category,
            thumbnail,
            platform,
            planned_date,
            notes,
            video,
            force,
        } => {
            let report = prepare_publishing(&PrepareRequest {
                project_dir: &project_dir,
                metadata_file: metadata.as_deref(),
                title: title.as_deref(),
                description: description.as_deref(),
                tags: &tags,
                hashtags: &hashtags,
                language: language.as_deref(),
                category: category.as_deref(),
                thumbnail: thumbnail.as_deref(),
                platform: platform.as_deref(),
                planned_publish_date: planned_date.as_deref(),
                notes: notes.as_deref(),
                video: video.as_deref(),
                force,
            })?;
            print!("{}", format_prepare(&report));
            if report.automated_failures == 0 {
                Ok(ExitCode::SUCCESS)
            } else {
                eprintln!("error: publishing checklist has failed automated checks");
                Ok(ExitCode::FAILURE)
            }
        }
        PublishAction::Status {
            project_dir,
            set,
            url,
        } => {
            let record = publishing_status(&StatusRequest {
                project_dir: &project_dir,
                set: set.map(PublishState::from),
                youtube_url: url.as_deref(),
            })?;
            print!("{}", format_status(&record));
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_analytics(action: AnalyticsAction) -> Result<ExitCode> {
    match action {
        AnalyticsAction::Record {
            project_dir,
            date,
            views,
            engaged_views,
            average_view_duration,
            average_percentage_viewed,
            viewed,
            swiped_away,
            subscribers,
            likes,
            comments,
            shares,
        } => {
            let (path, snapshot) = record_analytics(&RecordRequest {
                project_dir: &project_dir,
                date: &date,
                views,
                engaged_views,
                average_view_duration_seconds: average_view_duration,
                average_percentage_viewed,
                viewed_percentage: viewed,
                swiped_away_percentage: swiped_away,
                subscribers_gained: subscribers,
                likes,
                comments,
                shares,
            })?;
            print!("{}", format_record(&path, &snapshot));
            Ok(ExitCode::SUCCESS)
        }
        AnalyticsAction::Report { content_dir } => {
            let report = report_analytics(&content_dir)?;
            print!("{}", format_report(&report));
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_command() {
        let cli = Cli::try_parse_from(["shorts-engine", "version"]).unwrap();
        assert!(matches!(cli.command, Commands::Version));
    }

    #[test]
    fn parses_validate_command() {
        let cli = Cli::try_parse_from(["shorts-engine", "validate", "projects/demo"]).unwrap();
        match cli.command {
            Commands::Validate { project_dir } => {
                assert_eq!(project_dir, PathBuf::from("projects/demo"));
            }
            _ => panic!("expected validate"),
        }
    }

    #[test]
    fn parses_inspect_command() {
        let cli = Cli::try_parse_from(["shorts-engine", "inspect", "projects/demo"]).unwrap();
        match cli.command {
            Commands::Inspect { project_dir } => {
                assert_eq!(project_dir, PathBuf::from("projects/demo"));
            }
            _ => panic!("expected inspect"),
        }
    }

    #[test]
    fn parses_render_command() {
        let cli = Cli::try_parse_from([
            "shorts-engine",
            "render",
            "projects/demo",
            "--profile",
            "production",
        ])
        .unwrap();
        match cli.command {
            Commands::Render {
                project_dir,
                profile,
            } => {
                assert_eq!(project_dir, PathBuf::from("projects/demo"));
                assert_eq!(profile, ProfileArg::Production);
            }
            _ => panic!("expected render"),
        }
    }

    #[test]
    fn render_requires_a_profile() {
        assert!(Cli::try_parse_from(["shorts-engine", "render", "projects/demo"]).is_err());
    }

    #[test]
    fn rejects_missing_command() {
        assert!(Cli::try_parse_from(["shorts-engine"]).is_err());
    }

    #[test]
    fn parses_batch_command_with_defaults_and_overrides() {
        let defaults = Cli::try_parse_from([
            "shorts-engine",
            "batch",
            "content",
            "--profile",
            "production",
        ])
        .unwrap();
        match defaults.command {
            Commands::Batch {
                content_dir,
                profile,
                jobs,
                retries,
            } => {
                assert_eq!(content_dir, PathBuf::from("content"));
                assert_eq!(profile, ProfileArg::Production);
                assert_eq!(jobs, 1);
                assert_eq!(retries, 0);
            }
            _ => panic!("expected batch"),
        }

        let custom = Cli::try_parse_from([
            "shorts-engine",
            "batch",
            "content",
            "--profile",
            "preview",
            "--jobs",
            "2",
            "--retries",
            "1",
        ])
        .unwrap();
        match custom.command {
            Commands::Batch { jobs, retries, .. } => {
                assert_eq!(jobs, 2);
                assert_eq!(retries, 1);
            }
            _ => panic!("expected batch"),
        }
        assert!(
            Cli::try_parse_from([
                "shorts-engine",
                "batch",
                "content",
                "--profile",
                "preview",
                "--jobs",
                "0",
            ])
            .is_err()
        );
    }

    #[test]
    fn parses_qc_command() {
        let cli = Cli::try_parse_from([
            "shorts-engine",
            "qc",
            "out/clip.mp4",
            "--expected-duration",
            "3.5",
            "--tolerance",
            "0.1",
        ])
        .unwrap();
        match cli.command {
            Commands::Qc {
                video_file,
                expected_duration,
                tolerance,
                allow_missing_audio,
            } => {
                assert_eq!(video_file, PathBuf::from("out/clip.mp4"));
                assert_eq!(expected_duration, Some(3.5));
                assert_eq!(tolerance, 0.1);
                assert!(!allow_missing_audio);
            }
            _ => panic!("expected qc"),
        }
    }

    #[test]
    fn parses_init_assets_characters_and_scenes() {
        let cli = Cli::try_parse_from([
            "shorts-engine",
            "init",
            "projects/demo",
            "--name",
            "demo",
            "--template",
            "horror",
        ])
        .unwrap();
        match cli.command {
            Commands::Init {
                project_dir,
                name,
                template,
            } => {
                assert_eq!(project_dir, PathBuf::from("projects/demo"));
                assert_eq!(name, "demo");
                assert_eq!(template, Some(TemplateArg::Horror));
            }
            _ => panic!("expected init"),
        }
        assert!(Cli::try_parse_from(["shorts-engine", "init", "projects/demo"]).is_err());

        let cli = Cli::try_parse_from([
            "shorts-engine",
            "assets",
            "import",
            "projects/demo",
            "--type",
            "scene_video",
            "--file",
            "clip.mp4",
            "--scene",
            "hook",
        ])
        .unwrap();
        match cli.command {
            Commands::Assets {
                action: AssetAction::Import { kind, scene, .. },
            } => {
                assert_eq!(kind, AssetTypeArg::SceneVideo);
                assert_eq!(scene.as_deref(), Some("hook"));
            }
            _ => panic!("expected import"),
        }

        let cli = Cli::try_parse_from([
            "shorts-engine",
            "characters",
            "add",
            "projects/demo",
            "--id",
            "host",
            "--name",
            "Host",
            "--image",
            "ref.png",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Characters {
                action: CharacterAction::Add { .. }
            }
        ));
        assert!(Cli::try_parse_from(["shorts-engine", "scenes", "projects/demo"]).is_ok());
        assert!(Cli::try_parse_from(["shorts-engine", "assets"]).is_err());
    }

    #[test]
    fn parses_publish_and_analytics_commands() {
        let cli = Cli::try_parse_from([
            "shorts-engine",
            "publish",
            "prepare",
            "projects/demo",
            "--title",
            "Night",
            "--tag",
            "roblox",
            "--force",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Publish {
                action: PublishAction::Prepare { force: true, .. }
            }
        ));

        let cli = Cli::try_parse_from([
            "shorts-engine",
            "publish",
            "status",
            "projects/demo",
            "--set",
            "published",
            "--url",
            "https://www.youtube.com/shorts/abc",
        ])
        .unwrap();
        match cli.command {
            Commands::Publish {
                action: PublishAction::Status { set, url, .. },
            } => {
                assert_eq!(set, Some(StatusArg::Published));
                assert_eq!(url.as_deref(), Some("https://www.youtube.com/shorts/abc"));
            }
            _ => panic!("expected publish status"),
        }

        let cli = Cli::try_parse_from([
            "shorts-engine",
            "analytics",
            "record",
            "projects/demo",
            "--date",
            "2026-12-03",
            "--views",
            "10",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Analytics {
                action: AnalyticsAction::Record { .. }
            }
        ));
        assert!(Cli::try_parse_from(["shorts-engine", "analytics", "report", "content"]).is_ok());
    }
}
